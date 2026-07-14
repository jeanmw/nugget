//! Text-to-speech for the practice counterpart, behind a `TtsBackend`
//! trait so the vendor can change without touching the engine.
//!
//! The shipped backend is Deepgram Aura-2 over one persistent WebSocket
//! per session (spike S2: the same short-lived grant token that
//! authenticates /v1/listen authenticates /v1/speak; first-audio ~80ms
//! after Flush). Sentences stream in as `Speak`+`Flush` pairs and the
//! synthesized PCM lands in the session's `PlaybackRing` under the
//! sentence's segment id — which is what lets the engine inject each
//! sentence's transcript at the moment its audio starts playing.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, http::Request, Message};

use super::playback::{PlaybackRing, TTS_SAMPLE_RATE};

pub trait TtsBackend: Send + Sync {
    /// Queue one sentence for synthesis; its audio lands in the ring
    /// under segment `id`.
    fn speak(&self, id: u64, text: &str);

    /// Cancel synthesis and discard audio still in flight upstream.
    /// (The caller separately clears the playback ring.)
    fn clear(&self);
}

enum TtsCmd {
    Speak { id: u64, text: String },
    Clear,
}

/// Deepgram Aura-2 over a persistent `/v1/speak` WebSocket.
pub struct AuraTts {
    cmd_tx: mpsc::UnboundedSender<TtsCmd>,
}

/// Shared between the command pump and the frame reader: which segment
/// ids are awaiting audio (FIFO — the WS is ordered), and whether frames
/// currently arriving belong to speech that was cancelled by a Clear.
struct LinkState {
    pending: Mutex<VecDeque<u64>>,
    /// Set at Clear-send, unset when the server confirms with a
    /// "Cleared" message. Everything received in between is stale audio
    /// for cancelled speech — dropping it prevents a cancelled
    /// sentence's tail from playing (and from being injected).
    dropping: AtomicBool,
}

impl TtsBackend for AuraTts {
    fn speak(&self, id: u64, text: &str) {
        let _ = self.cmd_tx.send(TtsCmd::Speak {
            id,
            text: text.to_string(),
        });
    }

    fn clear(&self) {
        let _ = self.cmd_tx.send(TtsCmd::Clear);
    }
}

impl AuraTts {
    pub async fn connect(token: &str, voice: &str, ring: Arc<PlaybackRing>) -> Result<Self> {
        let url = format!(
            "wss://api.deepgram.com/v1/speak?model={voice}&encoding=linear16&sample_rate={TTS_SAMPLE_RATE}"
        );
        let request = Request::builder()
            .uri(&url)
            .header("Authorization", format!("Bearer {token}"))
            .header(
                "Sec-WebSocket-Key",
                tungstenite::handshake::client::generate_key(),
            )
            .header("Sec-WebSocket-Version", "13")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Host", "api.deepgram.com")
            .body(())
            .context("build speak WS request")?;
        let (ws, _) = tokio_tungstenite::connect_async(request)
            .await
            .context("connect speak WS")?;
        let (mut sink, mut source) = ws.split();

        let state = Arc::new(LinkState {
            pending: Mutex::new(VecDeque::new()),
            dropping: AtomicBool::new(false),
        });

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<TtsCmd>();

        // Command pump: engine → WS.
        let pump_state = Arc::clone(&state);
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    TtsCmd::Speak { id, text } => {
                        pump_state
                            .pending
                            .lock()
                            .expect("tts pending poisoned")
                            .push_back(id);
                        let msg = serde_json::json!({"type": "Speak", "text": text}).to_string();
                        if sink.send(Message::Text(msg)).await.is_err() {
                            break;
                        }
                        if sink
                            .send(Message::Text(r#"{"type":"Flush"}"#.into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    TtsCmd::Clear => {
                        pump_state
                            .pending
                            .lock()
                            .expect("tts pending poisoned")
                            .clear();
                        pump_state.dropping.store(true, Ordering::Relaxed);
                        if sink
                            .send(Message::Text(r#"{"type":"Clear"}"#.into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
            tracing::debug!("aura tts command pump finished");
        });

        // Frame reader: WS → playback ring, attributed to the front
        // pending segment; "Flushed" advances the FIFO.
        let reader_state = Arc::clone(&state);
        tokio::spawn(async move {
            while let Some(Ok(msg)) = source.next().await {
                match msg {
                    Message::Binary(bytes) => {
                        if reader_state.dropping.load(Ordering::Relaxed) {
                            continue; // stale audio for cancelled speech
                        }
                        let id = reader_state
                            .pending
                            .lock()
                            .expect("tts pending poisoned")
                            .front()
                            .copied();
                        let Some(id) = id else {
                            tracing::debug!("aura tts frame with no pending segment — dropped");
                            continue;
                        };
                        let samples: Vec<f32> = bytes
                            .chunks_exact(2)
                            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / i16::MAX as f32)
                            .collect();
                        ring.push(id, &samples);
                    }
                    Message::Text(text) => {
                        let kind = serde_json::from_str::<serde_json::Value>(&text)
                            .ok()
                            .and_then(|v| v["type"].as_str().map(str::to_string))
                            .unwrap_or_default();
                        match kind.as_str() {
                            "Flushed" => {
                                if !reader_state.dropping.load(Ordering::Relaxed) {
                                    reader_state
                                        .pending
                                        .lock()
                                        .expect("tts pending poisoned")
                                        .pop_front();
                                }
                            }
                            "Cleared" => {
                                reader_state.dropping.store(false, Ordering::Relaxed);
                            }
                            "Warning" => tracing::warn!(msg = %text, "aura tts warning"),
                            _ => tracing::debug!(msg = %text, "aura tts message"),
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            tracing::debug!("aura tts reader finished");
        });

        Ok(Self { cmd_tx })
    }
}

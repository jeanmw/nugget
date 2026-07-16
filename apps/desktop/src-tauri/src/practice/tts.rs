//! Text-to-speech for the practice counterpart, behind a `TtsBackend`
//! trait so the vendor can change without touching the engine.
//!
//! The shipped backend is Deepgram Aura-2 over a `/v1/speak` WebSocket
//! (spike S2: the same short-lived grant token that authenticates
//! /v1/listen authenticates /v1/speak; first-audio ~80ms after Flush).
//! Sentences stream in as `Speak`+`Flush` pairs and the synthesized PCM
//! lands in the session's `PlaybackRing` under the sentence's segment
//! id — which is what lets the engine inject each sentence's transcript
//! at the moment its audio starts playing.
//!
//! The link is SELF-HEALING: test 5 went permanently mute mid-session —
//! the symptom of the socket dying (idle timeout / network blip) while
//! the old pump and reader exited silently, leaving every later speak()
//! posting into a dead channel. A manager task now owns the connection
//! lifecycle: a failed send reconnects with a freshly minted grant
//! token (the original expires in ~60s) and retries the sentence once.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures::stream::SplitSink;
use futures::{SinkExt, StreamExt};
use secrecy::SecretString;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::playback::{PlaybackRing, TTS_SAMPLE_RATE};
use super::PracticeEventLog;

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

/// Deepgram Aura-2 over a self-healing `/v1/speak` WebSocket.
pub struct AuraTts {
    cmd_tx: mpsc::UnboundedSender<TtsCmd>,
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

/// The speak URL carries `mip_opt_out=true` like every listen URL — the
/// synthesized text is conversation content (LLM replies shaped by the
/// user's transcript). Probed against the live endpoint 2026-07-14: the
/// param is accepted on /v1/speak (101 + audio flows).
fn build_speak_url(voice: &str) -> String {
    format!(
        "wss://api.deepgram.com/v1/speak?model={voice}&encoding=linear16\
         &sample_rate={TTS_SAMPLE_RATE}&mip_opt_out=true"
    )
}

/// How long a Clear may keep dropping frames while waiting for the
/// server's "Cleared" ack. The ack is real (probed live, busy AND idle
/// Clears both ack in <100ms), but if it ever goes missing this bounds
/// the damage to one glitch instead of a permanently mute counterpart.
const DROPPING_WATCHDOG: Duration = Duration::from_millis(2_500);

/// Shared between one connection's writer half and its frame reader:
/// which segment ids are awaiting audio (FIFO — the WS is ordered), and
/// since when frames belong to Clear-cancelled speech.
struct LinkState {
    pending: Mutex<VecDeque<u64>>,
    /// Some(clear-sent-at) while discarding stale audio; cleared by the
    /// server's "Cleared" ack or the watchdog.
    dropping: Mutex<Option<Instant>>,
}

type WsSink = SplitSink<WebSocketStream<MaybeTlsStream<TcpStream>>, Message>;

/// One live connection: the writer half plus the state its reader task
/// shares. Dropping the struct leaves the reader to die with the socket.
struct SpeakConn {
    sink: WsSink,
    state: Arc<LinkState>,
}

impl SpeakConn {
    async fn open(
        token: &SecretString,
        voice: &str,
        ring: Arc<PlaybackRing>,
        log: Option<PracticeEventLog>,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<Self> {
        let url = build_speak_url(voice);
        // Shared builder = the dg-retention: none header rides along,
        // same as every listen stream (both privacy controls required on
        // every Deepgram stream — see CLAUDE.md).
        let request = crate::transcribe::deepgram::ws_request(&url, token)?;
        let (ws, _) = tokio_tungstenite::connect_async(request)
            .await
            .context("connect speak WS")?;
        let (sink, mut source) = ws.split();

        let state = Arc::new(LinkState {
            pending: Mutex::new(VecDeque::new()),
            dropping: Mutex::new(None),
        });

        // Frame reader: WS → playback ring, attributed to the front
        // pending segment; "Flushed" advances the FIFO. Selects on
        // session-cancel so it stops promptly at session end — dropping
        // only the writer half (the manager) leaves a HEALTHY socket
        // open, so the reader would otherwise wait on it until Deepgram's
        // ~20-min idle timeout, leaking a WS + task + log handle per
        // session (dogfood log: tts_socket_closed 20 min after stop).
        let reader_state = Arc::clone(&state);
        tokio::spawn(async move {
            loop {
                let msg = tokio::select! {
                    _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() { break; }
                        continue;
                    }
                    m = source.next() => m,
                };
                let Some(Ok(msg)) = msg else { break };
                match msg {
                    Message::Binary(bytes) => {
                        {
                            let mut dropping =
                                reader_state.dropping.lock().expect("tts dropping poisoned");
                            match *dropping {
                                Some(since) if since.elapsed() < DROPPING_WATCHDOG => {
                                    continue; // stale audio for cancelled speech
                                }
                                Some(_) => {
                                    tracing::warn!(
                                        "aura tts: Cleared ack never arrived — watchdog re-opened audio"
                                    );
                                    if let Some(l) = &log {
                                        l.write("tts_watchdog", "dropping released without Cleared");
                                    }
                                    *dropping = None;
                                }
                                None => {}
                            }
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
                                let dropping = reader_state
                                    .dropping
                                    .lock()
                                    .expect("tts dropping poisoned")
                                    .is_some();
                                if !dropping {
                                    reader_state
                                        .pending
                                        .lock()
                                        .expect("tts pending poisoned")
                                        .pop_front();
                                }
                            }
                            "Cleared" => {
                                *reader_state.dropping.lock().expect("tts dropping poisoned") =
                                    None;
                            }
                            "Warning" => tracing::warn!(msg = %text, "aura tts warning"),
                            _ => tracing::debug!(msg = %text, "aura tts message"),
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            tracing::info!("aura tts reader finished");
            if let Some(l) = &log {
                l.write("tts_socket_closed", "");
            }
        });

        Ok(Self { sink, state })
    }

    async fn speak(&mut self, id: u64, text: &str) -> Result<()> {
        self.state
            .pending
            .lock()
            .expect("tts pending poisoned")
            .push_back(id);
        let msg = serde_json::json!({"type": "Speak", "text": text}).to_string();
        self.sink
            .send(Message::Text(msg))
            .await
            .context("speak send")?;
        self.sink
            .send(Message::Text(r#"{"type":"Flush"}"#.into()))
            .await
            .context("flush send")?;
        Ok(())
    }

    async fn clear(&mut self) -> Result<()> {
        // Nothing pending upstream and not already dropping → the server
        // has delivered everything it was asked for; there is nothing to
        // cancel, and the engine clears the local ring itself.
        {
            let pending = self.state.pending.lock().expect("tts pending poisoned");
            let dropping = self.state.dropping.lock().expect("tts dropping poisoned");
            if pending.is_empty() && dropping.is_none() {
                return Ok(());
            }
        }
        self.state
            .pending
            .lock()
            .expect("tts pending poisoned")
            .clear();
        *self.state.dropping.lock().expect("tts dropping poisoned") = Some(Instant::now());
        self.sink
            .send(Message::Text(r#"{"type":"Clear"}"#.into()))
            .await
            .context("clear send")?;
        Ok(())
    }
}

impl AuraTts {
    /// Open the first connection (failing fast so a broken TTS path
    /// aborts session start), then hand the link to a manager task that
    /// reconnects on demand for the rest of the session.
    pub async fn connect(
        install_id: String,
        voice: String,
        ring: Arc<PlaybackRing>,
        initial_token: &SecretString,
        log: Option<PracticeEventLog>,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<Self> {
        let conn = SpeakConn::open(
            initial_token,
            &voice,
            Arc::clone(&ring),
            log.clone(),
            cancel_rx.clone(),
        )
        .await
        .context("initial speak connection")?;

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<TtsCmd>();
        let reconnect_cancel = cancel_rx.clone();

        tokio::spawn(async move {
            let mut conn = Some(conn);
            loop {
                let cmd = tokio::select! {
                    _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() { break; }
                        continue;
                    }
                    c = cmd_rx.recv() => match c {
                        Some(c) => c,
                        None => break,
                    },
                };
                match cmd {
                    TtsCmd::Speak { id, text } => {
                        let sent = match conn.as_mut() {
                            Some(c) => c.speak(id, &text).await.is_ok(),
                            None => false,
                        };
                        if sent {
                            continue;
                        }
                        // The socket died under us (idle timeout /
                        // network blip). Reconnect with a fresh grant
                        // token — the session's original expired long
                        // ago — and retry this sentence once.
                        conn = None;
                        tracing::warn!("aura tts send failed — reconnecting");
                        if let Some(l) = &log {
                            l.write("tts_reconnect", "send failed; minting fresh token");
                        }
                        match crate::backend::fetch_deepgram_token(&install_id).await {
                            Ok(token) => {
                                match SpeakConn::open(
                                    &SecretString::from(token),
                                    &voice,
                                    Arc::clone(&ring),
                                    log.clone(),
                                    reconnect_cancel.clone(),
                                )
                                .await
                                {
                                    Ok(mut fresh) => {
                                        if let Err(e) = fresh.speak(id, &text).await {
                                            tracing::warn!(
                                                "aura tts retry after reconnect failed: {e:#}"
                                            );
                                        }
                                        conn = Some(fresh);
                                    }
                                    Err(e) => {
                                        tracing::warn!("aura tts reconnect failed: {e:#}");
                                        if let Some(l) = &log {
                                            l.write("tts_reconnect_failed", &format!("{e:#}"));
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                tracing::warn!("aura tts token re-mint failed: {e:#}");
                                if let Some(l) = &log {
                                    l.write("tts_reconnect_failed", &format!("token: {e:#}"));
                                }
                            }
                        }
                    }
                    TtsCmd::Clear => {
                        if let Some(c) = conn.as_mut() {
                            if let Err(e) = c.clear().await {
                                // A failed Clear means the socket is dead;
                                // the next Speak will reconnect. Nothing
                                // stale can play — the engine already
                                // cleared the local ring.
                                tracing::debug!("aura tts clear send failed: {e:#}");
                                conn = None;
                            }
                        }
                    }
                }
            }
            // Close the writer half with a proper WS Close so Deepgram
            // tears the socket down immediately instead of on idle timeout.
            if let Some(mut c) = conn.take() {
                let _ = c.sink.close().await;
            }
            tracing::debug!("aura tts manager finished");
        });

        Ok(Self { cmd_tx })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compliance guard, sibling of the listen-URL tests in
    /// transcribe::deepgram: the speak stream must opt out of Deepgram
    /// model training too (retention rides the shared ws_request header).
    #[test]
    fn speak_url_opts_out_of_model_improvement_program() {
        let url = build_speak_url("aura-2-thalia-en");
        assert!(url.contains("mip_opt_out=true"), "missing MIP opt-out: {url}");
        assert!(url.contains("model=aura-2-thalia-en"));
        assert!(url.contains("sample_rate=16000"));
    }
}

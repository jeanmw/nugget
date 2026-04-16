use anyhow::{Context, Result};
use futures::stream::BoxStream;
use futures::{SinkExt, StreamExt};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, http::Request, Message};

use super::{SpeakerId, Utterance};

const DEEPGRAM_WS_BASE: &str = "wss://api.deepgram.com/v1/listen";

/// Chunk size in bytes sent per WebSocket frame (~100ms at 16 kHz mono 16-bit).
const CHUNK_FRAMES: usize = 1_600; // 100ms at 16 kHz

// ── Deepgram JSON response types ──────────────────────────────────────

#[derive(Debug, Deserialize)]
struct DgResponse {
    #[serde(rename = "type")]
    response_type: Option<String>,
    channel: Option<DgChannel>,
    is_final: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct DgChannel {
    alternatives: Vec<DgAlternative>,
}

#[derive(Debug, Deserialize)]
struct DgAlternative {
    transcript: String,
    words: Option<Vec<DgWord>>,
}

#[derive(Debug, Deserialize)]
struct DgWord {
    word: String,
    start: f64,
    end: f64,
    speaker: Option<u32>,
}

// ── Public API ────────────────────────────────────────────────────────

pub struct DeepgramStream {
    /// Send PCM i16 frames here; they'll be forwarded over the WebSocket.
    pub audio_tx: mpsc::Sender<Vec<i16>>,
    /// Receive parsed utterances from Deepgram.
    utterance_rx: Option<mpsc::UnboundedReceiver<Utterance>>,
}

impl DeepgramStream {
    /// Open a streaming connection to Deepgram Nova-3 with diarization.
    pub async fn connect(api_key: &SecretString, model: &str) -> Result<Self> {
        let url = format!(
            "{}?model={}&diarize=true&interim_results=true&punctuate=true\
             &encoding=linear16&sample_rate=16000&channels=1",
            DEEPGRAM_WS_BASE, model
        );

        let request = Request::builder()
            .uri(&url)
            .header("Authorization", format!("Token {}", api_key.expose_secret()))
            .header("dg-retention", "none")
            .header("Sec-WebSocket-Key", tungstenite::handshake::client::generate_key())
            .header("Sec-WebSocket-Version", "13")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Host", "api.deepgram.com")
            .body(())
            .context("failed to build Deepgram WebSocket request")?;

        let (ws_stream, _response) = tokio_tungstenite::connect_async(request)
            .await
            .context("failed to connect to Deepgram WebSocket")?;

        let (mut ws_sink, mut ws_source) = ws_stream.split();

        // Channel for sending audio from the orchestrator
        let (audio_tx, mut audio_rx) = mpsc::channel::<Vec<i16>>(128);

        // Channel for parsed utterances going to the session view
        let (utterance_tx, utterance_rx) = mpsc::unbounded_channel::<Utterance>();

        // Sender task: forward audio chunks as binary WebSocket frames
        tokio::spawn(async move {
            while let Some(pcm_i16) = audio_rx.recv().await {
                let bytes: Vec<u8> = pcm_i16
                    .iter()
                    .flat_map(|s| s.to_le_bytes())
                    .collect();

                if ws_sink.send(Message::Binary(bytes)).await.is_err() {
                    tracing::warn!("deepgram ws send failed, closing sender");
                    break;
                }
            }

            // Signal end-of-stream to Deepgram
            let _ = ws_sink.send(Message::Binary(vec![])).await;
            let _ = ws_sink.close().await;
            tracing::debug!("deepgram audio sender finished");
        });

        // Receiver task: parse Deepgram JSON into Utterance events
        tokio::spawn(async move {
            while let Some(msg) = ws_source.next().await {
                let msg = match msg {
                    Ok(m) => m,
                    Err(e) => {
                        tracing::warn!("deepgram ws recv error: {e}");
                        break;
                    }
                };

                let text = match msg {
                    Message::Text(t) => t,
                    Message::Close(_) => break,
                    _ => continue,
                };

                let resp: DgResponse = match serde_json::from_str(&text) {
                    Ok(r) => r,
                    Err(_) => continue,
                };

                if resp.response_type.as_deref() != Some("Results") {
                    continue;
                }

                let channel = match resp.channel {
                    Some(c) => c,
                    None => continue,
                };

                let alt = match channel.alternatives.into_iter().next() {
                    Some(a) if !a.transcript.is_empty() => a,
                    _ => continue,
                };

                let is_final = resp.is_final.unwrap_or(false);

                // Derive speaker from the majority speaker tag in the word list
                let (speaker, t_start, t_end) = if let Some(ref words) = alt.words {
                    let speaker = majority_speaker(words);
                    let start = words.first().map(|w| w.start).unwrap_or(0.0);
                    let end = words.last().map(|w| w.end).unwrap_or(0.0);
                    (speaker, start, end)
                } else {
                    (SpeakerId::Unknown, 0.0, 0.0)
                };

                let utterance = Utterance {
                    speaker,
                    text: alt.transcript,
                    t_start,
                    t_end,
                    is_final,
                };

                if utterance_tx.send(utterance).is_err() {
                    break;
                }
            }
            tracing::debug!("deepgram utterance receiver finished");
        });

        Ok(Self {
            audio_tx,
            utterance_rx: Some(utterance_rx),
        })
    }

    /// Take the utterance receiver. Can only be called once.
    pub fn take_utterance_rx(&mut self) -> Option<mpsc::UnboundedReceiver<Utterance>> {
        self.utterance_rx.take()
    }
}

/// Convert f32 PCM samples to i16 for Deepgram's linear16 encoding.
pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| {
            let clamped = s.clamp(-1.0, 1.0);
            (clamped * i16::MAX as f32) as i16
        })
        .collect()
}

/// Return the chunk size in f32 samples (~100ms at 16 kHz).
pub fn chunk_size() -> usize {
    CHUNK_FRAMES
}

/// Determine the majority speaker from a word list.
/// Maps speaker 0 → Founder, speaker 1 → Prospect.
fn majority_speaker(words: &[DgWord]) -> SpeakerId {
    let mut counts = [0u32; 2];
    for w in words {
        match w.speaker {
            Some(0) => counts[0] += 1,
            Some(1) => counts[1] += 1,
            _ => {}
        }
    }

    if counts[0] == 0 && counts[1] == 0 {
        SpeakerId::Unknown
    } else if counts[0] >= counts[1] {
        SpeakerId::Founder
    } else {
        SpeakerId::Prospect
    }
}

// Re-export the old trait-based struct for backward compat with the trait def.
// The session pipeline uses DeepgramStream directly.
pub struct DeepgramTranscriber {
    _api_key: SecretString,
    _model: String,
}

impl DeepgramTranscriber {
    pub fn new(api_key: SecretString, model: impl Into<String>) -> Self {
        Self {
            _api_key: api_key,
            _model: model.into(),
        }
    }
}

#[async_trait::async_trait]
impl super::Transcriber for DeepgramTranscriber {
    async fn connect(&mut self) -> Result<()> {
        unimplemented!("use DeepgramStream::connect() for the real pipeline")
    }

    async fn send_audio(&self, _chunk: crate::audio::AudioChunk) -> Result<()> {
        unimplemented!("use DeepgramStream for the real pipeline")
    }

    fn utterance_stream(&mut self) -> BoxStream<'static, Utterance> {
        Box::pin(futures::stream::empty())
    }

    async fn close(self) -> Result<()> {
        Ok(())
    }
}

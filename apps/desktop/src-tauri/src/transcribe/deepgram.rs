use anyhow::{Context, Result};
use futures::stream::BoxStream;
use futures::{SinkExt, StreamExt};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use std::collections::VecDeque;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, http::Request, Message};

use super::{SpeakerId, Utterance};

const DEEPGRAM_WS_BASE: &str = "wss://api.deepgram.com/v1/listen";

/// Chunk size in f32 mono samples per ~100ms frame at 16 kHz.
const CHUNK_FRAMES: usize = 1_600;

/// How the PCM bytes we send to Deepgram are laid out. Determines both the URL
/// query params and how per-utterance speaker attribution is derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelLayout {
    /// Single mono stream. Deepgram diarizes by voice; we keep the legacy
    /// first-speaker-is-founder mapping as a best-effort.
    Mono,
    /// Interleaved L/R stereo. L = microphone (founder), R = system output
    /// (prospect). Deepgram returns per-channel results that map directly
    /// to speaker with no voice clustering.
    Stereo,
}

impl ChannelLayout {
    fn channel_count(self) -> u16 {
        match self {
            ChannelLayout::Mono => 1,
            ChannelLayout::Stereo => 2,
        }
    }
}

struct DebugWavDump {
    file: std::fs::File,
    data_len: u32,
}

impl DebugWavDump {
    fn create(path: PathBuf, channels: u16) -> Result<Self> {
        let mut file =
            std::fs::File::create(&path).with_context(|| format!("create {}", path.display()))?;
        write_wav_header(&mut file, channels, 0)?;
        Ok(Self { file, data_len: 0 })
    }

    fn write_i16(&mut self, samples: &[i16]) -> Result<()> {
        let bytes_len = samples.len().saturating_mul(2);
        if self.data_len as usize + bytes_len > u32::MAX as usize {
            return Ok(());
        }
        for sample in samples {
            self.file.write_all(&sample.to_le_bytes())?;
        }
        self.data_len += bytes_len as u32;
        Ok(())
    }

    fn finish(mut self, channels: u16) -> Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        write_wav_header(&mut self.file, channels, self.data_len)?;
        self.file.flush()?;
        Ok(())
    }
}

fn write_wav_header(mut w: impl Write, channels: u16, data_len: u32) -> Result<()> {
    let sample_rate = 16_000u32;
    let bits_per_sample = 16u16;
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * block_align as u32;
    w.write_all(b"RIFF")?;
    w.write_all(&(36u32.saturating_add(data_len)).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&bits_per_sample.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_len.to_le_bytes())?;
    Ok(())
}

fn init_debug_dumps(layout: ChannelLayout) -> (Option<DebugWavDump>, Option<std::fs::File>) {
    let Ok(dir) = std::env::var("NUGGET_TRANSCRIBE_DEBUG_DIR") else {
        return (None, None);
    };
    let dir = PathBuf::from(dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        tracing::warn!(error = %e, path = %dir.display(), "failed to create transcript debug dir");
        return (None, None);
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    let layout_label = match layout {
        ChannelLayout::Mono => "mono",
        ChannelLayout::Stereo => "stereo",
    };
    let prefix = format!("deepgram-{now_ms}-{layout_label}");
    let wav_path = dir.join(format!("{prefix}.wav"));
    let jsonl_path = dir.join(format!("{prefix}.jsonl"));

    let wav = match DebugWavDump::create(wav_path.clone(), layout.channel_count()) {
        Ok(w) => {
            tracing::info!(path = %wav_path.display(), "writing Deepgram PCM debug WAV");
            Some(w)
        }
        Err(e) => {
            tracing::warn!(error = %e, path = %wav_path.display(), "failed to open Deepgram PCM debug WAV");
            None
        }
    };

    let jsonl = match std::fs::File::create(&jsonl_path) {
        Ok(f) => {
            tracing::info!(path = %jsonl_path.display(), "writing Deepgram raw event debug JSONL");
            Some(f)
        }
        Err(e) => {
            tracing::warn!(error = %e, path = %jsonl_path.display(), "failed to open Deepgram raw event debug JSONL");
            None
        }
    };

    (wav, jsonl)
}

// ── Deepgram JSON response types ──────────────────────────────────────

#[derive(Debug, Deserialize)]
struct DgResponse {
    #[serde(rename = "type")]
    response_type: Option<String>,
    /// `[channel_index, total_channels]` — only present in multichannel mode.
    channel_index: Option<Vec<u32>>,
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
    #[allow(dead_code)]
    word: String,
    start: f64,
    end: f64,
    speaker: Option<u32>,
}

// ── Public API ────────────────────────────────────────────────────────

pub struct DeepgramStream {
    /// Send PCM i16 frames here; they'll be forwarded over the WebSocket.
    /// In `Stereo` layout the samples must already be L/R interleaved.
    pub audio_tx: mpsc::Sender<Vec<i16>>,
    /// Receive parsed utterances from Deepgram.
    utterance_rx: Option<mpsc::UnboundedReceiver<Utterance>>,
}

impl DeepgramStream {
    /// Open a streaming connection to Deepgram with the given channel layout.
    pub async fn connect(
        api_key: &SecretString,
        model: &str,
        layout: ChannelLayout,
    ) -> Result<Self> {
        let url = match layout {
            ChannelLayout::Mono => format!(
                "{}?model={}&diarize=true&interim_results=true&punctuate=true\
                 &encoding=linear16&sample_rate=16000&channels=1",
                DEEPGRAM_WS_BASE, model
            ),
            ChannelLayout::Stereo => format!(
                "{}?model={}&multichannel=true&interim_results=true&punctuate=true\
                 &encoding=linear16&sample_rate=16000&channels=2",
                DEEPGRAM_WS_BASE, model
            ),
        };

        let request = Request::builder()
            .uri(&url)
            .header(
                "Authorization",
                format!("Token {}", api_key.expose_secret()),
            )
            .header("dg-retention", "none")
            .header(
                "Sec-WebSocket-Key",
                tungstenite::handshake::client::generate_key(),
            )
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
        let (mut debug_wav, mut debug_jsonl) = init_debug_dumps(layout);
        let debug_channels = layout.channel_count();

        // Sender task: forward audio chunks as binary WebSocket frames
        tokio::spawn(async move {
            let mut frames_sent: u64 = 0;
            let mut bytes_sent: usize = 0;
            let mut last_send = std::time::Instant::now();
            let mut last_log = std::time::Instant::now();

            while let Some(pcm_i16) = audio_rx.recv().await {
                let send_now = std::time::Instant::now();
                let gap_ms = send_now.duration_since(last_send).as_millis();
                if gap_ms > 500 {
                    tracing::warn!(
                        event = "audio.win.deepgram.send",
                        gap_ms,
                        "Deepgram WS send gap exceeded 500ms"
                    );
                }
                last_send = send_now;

                let bytes: Vec<u8> = pcm_i16.iter().flat_map(|s| s.to_le_bytes()).collect();
                if let Some(wav) = debug_wav.as_mut() {
                    if let Err(e) = wav.write_i16(&pcm_i16) {
                        tracing::warn!("failed to write Deepgram PCM debug WAV: {e}");
                        debug_wav = None;
                    }
                }

                frames_sent += pcm_i16.len() as u64;
                bytes_sent += bytes.len();

                if send_now.duration_since(last_log).as_secs_f32() >= 1.0 {
                    tracing::debug!(
                        event = "audio.win.deepgram.send",
                        frames = frames_sent,
                        bytes = bytes_sent,
                        "Deepgram send aggregate (1s)"
                    );
                    frames_sent = 0;
                    bytes_sent = 0;
                    last_log = send_now;
                }

                if ws_sink.send(Message::Binary(bytes)).await.is_err() {
                    tracing::warn!("deepgram ws send failed, closing sender");
                    break;
                }
            }

            // Signal end-of-stream to Deepgram. Deepgram finalizes buffered
            // audio on CloseStream; an empty binary frame followed by an
            // immediate websocket close can leave started/interim audio without
            // a final transcript.
            if let Err(e) = ws_sink
                .send(Message::Text(r#"{"type":"CloseStream"}"#.into()))
                .await
            {
                tracing::warn!("deepgram CloseStream send failed: {e}");
            }
            if let Some(wav) = debug_wav {
                if let Err(e) = wav.finish(debug_channels) {
                    tracing::warn!("failed to finalize Deepgram PCM debug WAV: {e}");
                }
            }
            tracing::debug!("deepgram audio sender finished");
        });

        // Receiver task: parse Deepgram JSON into Utterance events
        tokio::spawn(async move {
            let mut utterances_recv: u64 = 0;
            let mut last_recv_log = std::time::Instant::now();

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
                if let Some(file) = debug_jsonl.as_mut() {
                    if writeln!(file, "{text}").is_err() {
                        debug_jsonl = None;
                    }
                }

                let resp: DgResponse = match serde_json::from_str(&text) {
                    Ok(r) => r,
                    Err(_) => continue,
                };

                if resp.response_type.as_deref() != Some("Results") {
                    continue;
                }

                let channel_index = resp.channel_index.as_ref().and_then(|v| v.first().copied());

                let channel = match resp.channel {
                    Some(c) => c,
                    None => continue,
                };

                let alt = match channel.alternatives.into_iter().next() {
                    Some(a) if !a.transcript.is_empty() => a,
                    _ => continue,
                };

                let is_final = resp.is_final.unwrap_or(false);

                let (t_start, t_end) = if let Some(ref words) = alt.words {
                    let start = words.first().map(|w| w.start).unwrap_or(0.0);
                    let end = words.last().map(|w| w.end).unwrap_or(0.0);
                    (start, end)
                } else {
                    (0.0, 0.0)
                };

                // Speaker attribution: stereo uses the channel index directly
                // (no voice clustering); mono falls back to Deepgram's word-level
                // speaker tags from diarize=true.
                let speaker = match layout {
                    ChannelLayout::Stereo => match channel_index {
                        Some(0) => SpeakerId::Founder,
                        Some(1) => SpeakerId::Prospect,
                        _ => SpeakerId::Unknown,
                    },
                    ChannelLayout::Mono => alt
                        .words
                        .as_deref()
                        .map(majority_speaker)
                        .unwrap_or(SpeakerId::Unknown),
                };

                let utterance = Utterance {
                    speaker,
                    text: alt.transcript,
                    t_start,
                    t_end,
                    is_final,
                };

                utterances_recv += 1;
                let recv_now = std::time::Instant::now();
                if recv_now.duration_since(last_recv_log).as_secs_f32() >= 1.0 {
                    tracing::debug!(
                        event = "audio.win.deepgram.recv",
                        utterances = utterances_recv,
                        "Deepgram recv aggregate (1s)"
                    );
                    utterances_recv = 0;
                    last_recv_log = recv_now;
                }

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
/// Works on either mono or L/R-interleaved stereo slices — the codec is
/// sample-order agnostic.
pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| {
            let clamped = s.clamp(-1.0, 1.0);
            (clamped * i16::MAX as f32) as i16
        })
        .collect()
}

/// Return the chunk size in f32 samples (~100ms at 16 kHz, single channel).
pub fn chunk_size() -> usize {
    CHUNK_FRAMES
}

/// Drain up to `target` samples from the front of `buf`; if fewer are
/// available, right-pad the returned frame with silence so the output is
/// always exactly `target` long. Used by the stereo forwarder to emit a
/// fixed-cadence frame even when one side is temporarily quiet.
pub fn pop_frame(buf: &mut VecDeque<f32>, target: usize) -> Vec<f32> {
    let take = buf.len().min(target);
    let mut out: Vec<f32> = buf.drain(..take).collect();
    out.resize(target, 0.0);
    out
}

/// Interleave two equal-length mono frames into L/R stereo. Missing samples
/// on either side (if the slices are uneven) are filled with silence so the
/// result is always `max(left.len(), right.len()) * 2` long.
pub fn interleave_lr(left: &[f32], right: &[f32]) -> Vec<f32> {
    let n = left.len().max(right.len());
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        out.push(*left.get(i).unwrap_or(&0.0));
        out.push(*right.get(i).unwrap_or(&0.0));
    }
    out
}

/// Deepgram mono+diarize: take the word list for an utterance and pick the
/// dominant speaker tag. Speaker 0 maps to Founder, 1 to Prospect — this is
/// a best-effort guess (it's arbitrary which voice Deepgram numbers first);
/// prefer stereo layout whenever both mic and system audio are available.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleave_lr_basic() {
        let l = [0.1_f32, 0.2, 0.3];
        let r = [0.4_f32, 0.5, 0.6];
        assert_eq!(interleave_lr(&l, &r), vec![0.1, 0.4, 0.2, 0.5, 0.3, 0.6]);
    }

    #[test]
    fn interleave_lr_pads_shorter_side_with_silence() {
        let l = [0.1_f32, 0.2, 0.3];
        let r = [0.4_f32];
        assert_eq!(interleave_lr(&l, &r), vec![0.1, 0.4, 0.2, 0.0, 0.3, 0.0]);
    }

    #[test]
    fn interleave_lr_handles_empty_inputs() {
        let empty: [f32; 0] = [];
        assert_eq!(interleave_lr(&empty, &empty), Vec::<f32>::new());
    }

    #[test]
    fn pop_frame_drains_available_and_pads() {
        let mut buf = VecDeque::from(vec![0.1_f32, 0.2]);
        let f = pop_frame(&mut buf, 4);
        assert_eq!(f, vec![0.1, 0.2, 0.0, 0.0]);
        assert!(buf.is_empty());
    }

    #[test]
    fn pop_frame_takes_exact_target_leaving_remainder() {
        let mut buf = VecDeque::from(vec![0.1_f32, 0.2, 0.3, 0.4, 0.5]);
        let f = pop_frame(&mut buf, 3);
        assert_eq!(f, vec![0.1, 0.2, 0.3]);
        assert_eq!(buf.into_iter().collect::<Vec<_>>(), vec![0.4, 0.5]);
    }

    #[test]
    fn pop_frame_returns_all_silence_when_buffer_empty() {
        let mut buf: VecDeque<f32> = VecDeque::new();
        assert_eq!(pop_frame(&mut buf, 3), vec![0.0, 0.0, 0.0]);
    }

    #[test]
    fn f32_to_i16_clamps_out_of_range() {
        let out = f32_to_i16(&[-2.0, -1.0, 0.0, 1.0, 2.0]);
        assert_eq!(out, vec![i16::MIN + 1, i16::MIN + 1, 0, i16::MAX, i16::MAX]);
    }
}

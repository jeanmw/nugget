use anyhow::{Context, Result};
use futures::stream::BoxStream;
use futures::{SinkExt, StreamExt};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use std::collections::VecDeque;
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

// ── Deepgram JSON response types ──────────────────────────────────────

#[derive(Debug, Deserialize)]
struct DgResponse {
    #[serde(rename = "type")]
    response_type: Option<String>,
    /// `[channel_index, total_channels]` — only present in multichannel mode.
    channel_index: Option<Vec<u32>>,
    channel: Option<DgChannel>,
    is_final: Option<bool>,
    /// Present on Results when `endpointing` is enabled: Deepgram's own
    /// end-of-speech verdict for this final. Practice-mode only today.
    speech_final: Option<bool>,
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
    /// Present when `punctuate=true`; preferred over `word` when stitching
    /// split-run text so per-speaker utterances keep their punctuation.
    punctuated_word: Option<String>,
    start: f64,
    end: f64,
    speaker: Option<u32>,
}

// ── Public API ────────────────────────────────────────────────────────

/// Build the Deepgram streaming URL for a model + channel layout.
///
/// `mip_opt_out=true` excludes our audio from Deepgram's Model Improvement
/// Program (i.e. training on request content). It is a *separate* control from
/// the `dg-retention: none` header, which only governs post-processing storage
/// — retention=none alone does not opt out of training. Both are required for
/// the no-training / zero-retention posture; don't drop either.
fn build_listen_url(model: &str, layout: ChannelLayout) -> String {
    match layout {
        ChannelLayout::Mono => format!(
            "{}?model={}&diarize=true&interim_results=true&punctuate=true\
             &encoding=linear16&sample_rate=16000&channels=1&mip_opt_out=true",
            DEEPGRAM_WS_BASE, model
        ),
        ChannelLayout::Stereo => format!(
            "{}?model={}&multichannel=true&interim_results=true&punctuate=true\
             &encoding=linear16&sample_rate=16000&channels=2&mip_opt_out=true",
            DEEPGRAM_WS_BASE, model
        ),
    }
}

/// Options for the practice-mode listen stream (mic-only roleplay).
#[derive(Debug, Clone, Copy)]
pub struct DgOptions {
    /// Deepgram endpointing window (ms) — how much silence promotes a
    /// final to `speech_final`.
    pub endpointing_ms: u32,
    /// How much silence after the last word fires `UtteranceEnd`.
    pub utterance_end_ms: u32,
}

impl Default for DgOptions {
    fn default() -> Self {
        // Field-validated in the Pass-0 spike (S4, six dogfood runs):
        // endpointing 300 arms early; the real end-of-turn decision lives
        // in the TurnGate's quiet windows (see practice::turn), not here.
        Self {
            endpointing_ms: 300,
            utterance_end_ms: 1000,
        }
    }
}

/// Practice needs raw turn signals, not diarized utterances. `diarize`
/// is deliberately ABSENT from this URL: on a mic-only practice stream
/// the only second "voice" is our own TTS echo, and diarization would
/// tag it as a real speaker — fabricating counterpart turns that
/// duplicate the injected transcript. The practice engine hard-tags
/// every mic utterance as Founder instead.
fn build_practice_listen_url(model: &str, opts: DgOptions) -> String {
    format!(
        "{}?model={}&interim_results=true&punctuate=true&vad_events=true\
         &encoding=linear16&sample_rate=16000&channels=1\
         &endpointing={}&utterance_end_ms={}&mip_opt_out=true",
        DEEPGRAM_WS_BASE, model, opts.endpointing_ms, opts.utterance_end_ms
    )
}

/// Raw turn-relevant events for the practice turn engine. Everything the
/// engine's commit logic consumes arrives through this one enum so the
/// TurnGate can be driven (and unit-tested) off a recorded event stream.
#[derive(Debug, Clone)]
pub enum DgTurnEvent {
    /// VAD fired. NEVER a barge/commit signal — speaker echo of our own
    /// TTS trips it constantly (spike S3a) — but useful in logs.
    SpeechStarted,
    /// Deepgram's authoritative "they actually stopped" signal; fires
    /// even when `speech_final` gets skipped (spike run 5).
    UtteranceEnd,
    /// A non-empty transcript. Empty keep-alive Results are filtered out
    /// HERE, structurally: run 5's dead-air bug was empty results
    /// resetting the engine's grace timer, so they never reach it.
    Transcript {
        text: String,
        is_final: bool,
        speech_final: bool,
        t_start: f64,
        t_end: f64,
    },
}

/// Parse one Deepgram text message into a practice turn event.
///
/// The type tag is probed UNTYPED first: UtteranceEnd and SpeechStarted
/// carry `"channel": [0, 1]` — an array — which fails `DgResponse`'s
/// typed `channel` field (the Results object shape). Deserializing the
/// full struct up front silently discarded every UtteranceEnd, so turns
/// whose finals never got `speech_final` never armed the commit gate —
/// dead air (Pass-1 test 6; spike run 5's bug reintroduced through a
/// serde shape).
fn turn_event_from_message(text: &str) -> Option<DgTurnEvent> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    match v["type"].as_str() {
        Some("SpeechStarted") => Some(DgTurnEvent::SpeechStarted),
        Some("UtteranceEnd") => Some(DgTurnEvent::UtteranceEnd),
        Some("Results") => {
            let resp: DgResponse = serde_json::from_str(text).ok()?;
            let is_final = resp.is_final.unwrap_or(false);
            let speech_final = resp.speech_final.unwrap_or(false);
            let alt = resp.channel?.alternatives.into_iter().next()?;
            if alt.transcript.is_empty() {
                // Empty keep-alives never reach the engine (run 5's
                // dead-air bug) — but an EMPTY final with speech_final
                // is Deepgram's endpointing end-of-speech marker, worth
                // the same arm signal as UtteranceEnd.
                return (is_final && speech_final).then_some(DgTurnEvent::UtteranceEnd);
            }
            let (t_start, t_end) = match alt.words.as_deref() {
                Some(words) if !words.is_empty() => (
                    words.first().map(|w| w.start).unwrap_or(0.0),
                    words.last().map(|w| w.end).unwrap_or(0.0),
                ),
                _ => (0.0, 0.0),
            };
            Some(DgTurnEvent::Transcript {
                text: alt.transcript,
                is_final,
                speech_final,
                t_start,
                t_end,
            })
        }
        _ => None,
    }
}

pub struct DeepgramStream {
    /// Send PCM i16 frames here; they'll be forwarded over the WebSocket.
    /// In `Stereo` layout the samples must already be L/R interleaved.
    pub audio_tx: mpsc::Sender<Vec<i16>>,
    /// Receive parsed utterances from Deepgram.
    utterance_rx: Option<mpsc::UnboundedReceiver<Utterance>>,
}

/// Build the authenticated WS upgrade request for any Deepgram stream —
/// including the practice TTS `/v1/speak` socket. The `dg-retention:
/// none` header (post-processing storage opt-out) is set HERE so every
/// Deepgram connection carries it — it is the second half of the
/// privacy posture next to `mip_opt_out=true` in the URLs.
pub(crate) fn ws_request(url: &str, token: &SecretString) -> Result<Request<()>> {
    Request::builder()
        .uri(url)
        .header("Authorization", format!("Bearer {}", token.expose_secret()))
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
        .context("failed to build Deepgram WebSocket request")
}

impl DeepgramStream {
    /// Open a streaming connection to Deepgram with the given channel layout.
    pub async fn connect(token: &SecretString, model: &str, layout: ChannelLayout) -> Result<Self> {
        let url = build_listen_url(model, layout);

        let request = ws_request(&url, token)?;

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

                let mut receiver_gone = false;
                for utterance in utterances_from_message(&text, layout) {
                    utterances_recv += 1;
                    if utterance_tx.send(utterance).is_err() {
                        receiver_gone = true;
                        break;
                    }
                }
                if receiver_gone {
                    break;
                }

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

/// Mic-only listen stream for practice sessions: raw turn events out,
/// PCM in. Unlike `DeepgramStream` there is no utterance parsing here —
/// the practice turn engine owns end-of-turn semantics and synthesizes
/// the session's `Utterance`s itself (mic hard-tagged Founder,
/// counterpart injected at playback start).
pub struct PracticeDgStream {
    pub audio_tx: mpsc::Sender<Vec<i16>>,
    pub event_rx: mpsc::UnboundedReceiver<DgTurnEvent>,
}

impl PracticeDgStream {
    pub async fn connect(token: &SecretString, model: &str, opts: DgOptions) -> Result<Self> {
        let url = build_practice_listen_url(model, opts);
        let request = ws_request(&url, token)?;
        let (ws_stream, _response) = tokio_tungstenite::connect_async(request)
            .await
            .context("failed to connect to Deepgram practice WebSocket")?;
        let (mut ws_sink, mut ws_source) = ws_stream.split();

        let (audio_tx, mut audio_rx) = mpsc::channel::<Vec<i16>>(128);
        let (event_tx, event_rx) = mpsc::unbounded_channel::<DgTurnEvent>();

        tokio::spawn(async move {
            while let Some(pcm_i16) = audio_rx.recv().await {
                let bytes: Vec<u8> = pcm_i16.iter().flat_map(|s| s.to_le_bytes()).collect();
                if ws_sink.send(Message::Binary(bytes)).await.is_err() {
                    tracing::warn!("practice deepgram ws send failed, closing sender");
                    break;
                }
            }
            if let Err(e) = ws_sink
                .send(Message::Text(r#"{"type":"CloseStream"}"#.into()))
                .await
            {
                tracing::warn!("practice deepgram CloseStream send failed: {e}");
            }
        });

        tokio::spawn(async move {
            while let Some(msg) = ws_source.next().await {
                let msg = match msg {
                    Ok(m) => m,
                    Err(e) => {
                        tracing::warn!("practice deepgram ws recv error: {e}");
                        break;
                    }
                };
                let text = match msg {
                    Message::Text(t) => t,
                    Message::Close(_) => break,
                    _ => continue,
                };
                if let Some(event) = turn_event_from_message(&text) {
                    if event_tx.send(event).is_err() {
                        break;
                    }
                }
            }
            tracing::debug!("practice deepgram event receiver finished");
        });

        Ok(Self { audio_tx, event_rx })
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

/// Parse one Deepgram WebSocket text message into zero or more utterances.
/// Stereo maps the channel index directly to a speaker (no voice
/// clustering). Mono finals whose word-level diarization tags span multiple
/// speakers are split into contiguous same-speaker runs — without the split,
/// a long final collapses a whole back-and-forth exchange into one block
/// attributed to whoever spoke most. Interims and untagged finals keep the
/// legacy whole-result shape.
fn utterances_from_message(text: &str, layout: ChannelLayout) -> Vec<Utterance> {
    let resp: DgResponse = match serde_json::from_str(text) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };

    if resp.response_type.as_deref() != Some("Results") {
        return Vec::new();
    }

    let channel_index = resp.channel_index.as_ref().and_then(|v| v.first().copied());

    let channel = match resp.channel {
        Some(c) => c,
        None => return Vec::new(),
    };

    let alt = match channel.alternatives.into_iter().next() {
        Some(a) if !a.transcript.is_empty() => a,
        _ => return Vec::new(),
    };

    let is_final = resp.is_final.unwrap_or(false);

    if layout == ChannelLayout::Mono && is_final {
        if let Some(split) = alt.words.as_deref().and_then(split_mono_final) {
            return split;
        }
    }

    let (t_start, t_end) = if let Some(ref words) = alt.words {
        let start = words.first().map(|w| w.start).unwrap_or(0.0);
        let end = words.last().map(|w| w.end).unwrap_or(0.0);
        (start, end)
    } else {
        (0.0, 0.0)
    };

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

    vec![Utterance {
        speaker,
        text: alt.transcript,
        t_start,
        t_end,
        is_final,
        // Deepgram stereo attributes by channel, not per-remote diarization —
        // the remote side is a single Prospect. Per-remote labels are the
        // Speechmatics channel_and_speaker path only.
        remote_label: None,
    }]
}

/// Split a fully-tagged multi-speaker mono final into one utterance per
/// contiguous same-speaker word run. Returns None when the final shouldn't
/// be split — any untagged word or a single distinct speaker — so the
/// caller keeps the legacy whole-final shape rather than fabricating run
/// boundaries from incomplete tags.
fn split_mono_final(words: &[DgWord]) -> Option<Vec<Utterance>> {
    let tags: Vec<u32> = words
        .iter()
        .map(|w| w.speaker)
        .collect::<Option<Vec<u32>>>()?;
    if tags.is_empty() || tags.iter().all(|t| *t == tags[0]) {
        return None;
    }

    let mut out = Vec::new();
    let mut run_start = 0;
    for i in 1..=words.len() {
        if i < words.len() && tags[i] == tags[run_start] {
            continue;
        }
        let run = &words[run_start..i];
        out.push(Utterance {
            speaker: speaker_from_tag(tags[run_start]),
            text: run
                .iter()
                .map(|w| w.punctuated_word.as_deref().unwrap_or(&w.word))
                .collect::<Vec<_>>()
                .join(" "),
            t_start: run[0].start,
            t_end: run[run.len() - 1].end,
            is_final: true,
            remote_label: None,
        });
        run_start = i;
    }
    Some(out)
}

fn speaker_from_tag(tag: u32) -> SpeakerId {
    match tag {
        0 => SpeakerId::Founder,
        1 => SpeakerId::Prospect,
        _ => SpeakerId::Unknown,
    }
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
    fn listen_url_opts_out_of_model_improvement_program() {
        // Compliance guard: both layouts must carry mip_opt_out=true so our
        // audio is excluded from Deepgram model training. dg-retention: none
        // (a header) is a separate control and does not cover training.
        for layout in [ChannelLayout::Mono, ChannelLayout::Stereo] {
            let url = build_listen_url("nova-3", layout);
            assert!(
                url.contains("mip_opt_out=true"),
                "missing MIP opt-out for {layout:?}: {url}"
            );
        }
        // The practice stream is a third Deepgram URL — same posture.
        let practice = build_practice_listen_url("nova-3", DgOptions::default());
        assert!(
            practice.contains("mip_opt_out=true"),
            "missing MIP opt-out for practice: {practice}"
        );
    }

    #[test]
    fn listen_url_sets_expected_channel_params() {
        let mono = build_listen_url("nova-3", ChannelLayout::Mono);
        assert!(mono.contains("channels=1") && mono.contains("diarize=true"));
        let stereo = build_listen_url("nova-3", ChannelLayout::Stereo);
        assert!(stereo.contains("channels=2") && stereo.contains("multichannel=true"));
    }

    #[test]
    fn practice_url_has_turn_signals_and_no_diarize() {
        let url = build_practice_listen_url(
            "nova-3",
            DgOptions {
                endpointing_ms: 300,
                utterance_end_ms: 1000,
            },
        );
        // Turn signals the practice engine depends on.
        assert!(url.contains("vad_events=true"));
        assert!(url.contains("endpointing=300"));
        assert!(url.contains("utterance_end_ms=1000"));
        assert!(url.contains("interim_results=true"));
        assert!(url.contains("channels=1"));
        // diarize must be ABSENT: on a mic-only stream the only second
        // voice is our own TTS echo, and diarization would fabricate
        // counterpart turns from it.
        assert!(!url.contains("diarize"), "practice URL must not diarize: {url}");
    }

    // ── Practice turn-event parsing ──────────────────────────────────────

    /// REAL wire shapes: UtteranceEnd/SpeechStarted carry `channel` as an
    /// ARRAY, unlike Results' object — a typed-first parse dropped every
    /// UtteranceEnd and the commit gate never armed on finals without
    /// speech_final (test 6's opening dead air).
    #[test]
    fn turn_event_parses_vad_and_utterance_end() {
        assert!(matches!(
            turn_event_from_message(
                r#"{"type":"SpeechStarted","channel":[0,1],"timestamp":4.19}"#
            ),
            Some(DgTurnEvent::SpeechStarted)
        ));
        assert!(matches!(
            turn_event_from_message(
                r#"{"type":"UtteranceEnd","channel":[0,1],"last_word_end":13.19}"#
            ),
            Some(DgTurnEvent::UtteranceEnd)
        ));
        assert!(turn_event_from_message(r#"{"type":"Metadata"}"#).is_none());
    }

    /// Deepgram's endpointing marker — an EMPTY final with
    /// speech_final=true — is an end-of-speech signal, not a keep-alive.
    #[test]
    fn empty_speech_final_arms_like_utterance_end() {
        let json = serde_json::json!({
            "type": "Results",
            "is_final": true,
            "speech_final": true,
            "channel": { "alternatives": [{ "transcript": "", "words": [] }]}
        })
        .to_string();
        assert!(matches!(
            turn_event_from_message(&json),
            Some(DgTurnEvent::UtteranceEnd)
        ));
    }

    #[test]
    fn turn_event_carries_speech_final_and_timestamps() {
        let json = serde_json::json!({
            "type": "Results",
            "is_final": true,
            "speech_final": true,
            "channel": { "alternatives": [{
                "transcript": "Does that work?",
                "words": [
                    {"word": "does", "start": 1.0, "end": 1.2},
                    {"word": "that", "start": 1.2, "end": 1.4},
                    {"word": "work", "start": 1.4, "end": 1.8}
                ]
            }]}
        })
        .to_string();
        match turn_event_from_message(&json) {
            Some(DgTurnEvent::Transcript {
                text,
                is_final,
                speech_final,
                t_start,
                t_end,
            }) => {
                assert_eq!(text, "Does that work?");
                assert!(is_final && speech_final);
                assert_eq!(t_start, 1.0);
                assert_eq!(t_end, 1.8);
            }
            other => panic!("expected transcript event, got {other:?}"),
        }
    }

    /// Run 5's dead-air bug: Deepgram's ~1/s empty keep-alive Results
    /// reset the old grace timer so turns never committed. They are
    /// filtered at the parse layer so the engine structurally can't see
    /// them.
    #[test]
    fn turn_event_drops_empty_keepalive_results() {
        let json = serde_json::json!({
            "type": "Results",
            "is_final": false,
            "channel": { "alternatives": [{ "transcript": "", "words": [] }]}
        })
        .to_string();
        assert!(turn_event_from_message(&json).is_none());
    }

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

    // ── Result-message parsing / mono diarization splitting ─────────────

    fn results_json(
        is_final: bool,
        channel_index: serde_json::Value,
        transcript: &str,
        words: serde_json::Value,
    ) -> String {
        serde_json::json!({
            "type": "Results",
            "channel_index": channel_index,
            "is_final": is_final,
            "channel": {
                "alternatives": [{ "transcript": transcript, "words": words }]
            }
        })
        .to_string()
    }

    #[test]
    fn mono_final_with_multiple_speakers_splits_into_runs() {
        let words = serde_json::json!([
            {"word": "hey", "punctuated_word": "Hey,", "start": 0.0, "end": 0.4, "speaker": 0},
            {"word": "dana", "punctuated_word": "Dana.", "start": 0.4, "end": 0.8, "speaker": 0},
            {"word": "hi", "punctuated_word": "Hi.", "start": 1.0, "end": 1.3, "speaker": 1},
            {"word": "thanks", "punctuated_word": "Thanks.", "start": 1.3, "end": 1.8, "speaker": 1},
            {"word": "so", "punctuated_word": "So", "start": 2.0, "end": 2.2, "speaker": 0},
        ]);
        let json = results_json(
            true,
            serde_json::json!(null),
            "Hey, Dana. Hi. Thanks. So",
            words,
        );
        let out = utterances_from_message(&json, ChannelLayout::Mono);
        assert_eq!(out.len(), 3);

        assert_eq!(out[0].speaker, SpeakerId::Founder);
        assert_eq!(out[0].text, "Hey, Dana.");
        assert_eq!(out[0].t_start, 0.0);
        assert_eq!(out[0].t_end, 0.8);
        assert!(out[0].is_final);

        assert_eq!(out[1].speaker, SpeakerId::Prospect);
        assert_eq!(out[1].text, "Hi. Thanks.");
        assert_eq!(out[1].t_start, 1.0);
        assert_eq!(out[1].t_end, 1.8);
        assert!(out[1].is_final);

        assert_eq!(out[2].speaker, SpeakerId::Founder);
        assert_eq!(out[2].text, "So");
        assert_eq!(out[2].t_start, 2.0);
        assert_eq!(out[2].t_end, 2.2);
        assert!(out[2].is_final);
    }

    #[test]
    fn mono_final_without_speaker_tags_stays_single() {
        let words = serde_json::json!([
            {"word": "hello", "start": 0.0, "end": 0.5},
            {"word": "there", "start": 0.5, "end": 1.0},
        ]);
        let json = results_json(true, serde_json::json!(null), "Hello there", words);
        let out = utterances_from_message(&json, ChannelLayout::Mono);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].speaker, SpeakerId::Unknown);
        assert_eq!(out[0].text, "Hello there");
        assert_eq!(out[0].t_start, 0.0);
        assert_eq!(out[0].t_end, 1.0);
    }

    #[test]
    fn mono_final_with_single_speaker_stays_single() {
        let words = serde_json::json!([
            {"word": "hello", "punctuated_word": "Hello", "start": 0.0, "end": 0.5, "speaker": 0},
            {"word": "there", "punctuated_word": "there.", "start": 0.5, "end": 1.0, "speaker": 0},
        ]);
        let json = results_json(true, serde_json::json!(null), "Hello there.", words);
        let out = utterances_from_message(&json, ChannelLayout::Mono);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].speaker, SpeakerId::Founder);
        assert_eq!(out[0].text, "Hello there.");
    }

    #[test]
    fn mono_interim_with_multiple_speakers_stays_single() {
        // Interims are transient placeholders the UI replaces in place;
        // only finals are split.
        let words = serde_json::json!([
            {"word": "yes", "punctuated_word": "Yes.", "start": 0.0, "end": 0.4, "speaker": 0},
            {"word": "no", "punctuated_word": "No.", "start": 0.5, "end": 0.9, "speaker": 1},
            {"word": "maybe", "punctuated_word": "Maybe.", "start": 1.0, "end": 1.4, "speaker": 1},
        ]);
        let json = results_json(false, serde_json::json!(null), "Yes. No. Maybe.", words);
        let out = utterances_from_message(&json, ChannelLayout::Mono);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].speaker, SpeakerId::Prospect);
        assert_eq!(out[0].text, "Yes. No. Maybe.");
        assert!(!out[0].is_final);
    }

    #[test]
    fn stereo_maps_channel_index_to_speaker_without_splitting() {
        let words = serde_json::json!([
            {"word": "yes", "punctuated_word": "Yes.", "start": 0.0, "end": 0.4, "speaker": 0},
            {"word": "no", "punctuated_word": "No.", "start": 0.5, "end": 0.9, "speaker": 1},
        ]);
        let json = results_json(true, serde_json::json!([1, 2]), "Yes. No.", words);
        let out = utterances_from_message(&json, ChannelLayout::Stereo);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].speaker, SpeakerId::Prospect);
        assert_eq!(out[0].text, "Yes. No.");
    }

    #[test]
    fn non_results_and_empty_messages_yield_nothing() {
        assert!(utterances_from_message(r#"{"type":"Metadata"}"#, ChannelLayout::Mono).is_empty());
        assert!(utterances_from_message("not json", ChannelLayout::Mono).is_empty());
        let empty = results_json(true, serde_json::json!(null), "", serde_json::json!([]));
        assert!(utterances_from_message(&empty, ChannelLayout::Mono).is_empty());
    }

    #[test]
    fn mono_final_with_partial_speaker_tags_stays_single() {
        // A final where Deepgram dropped a tag on one word keeps the legacy
        // whole-final shape rather than fabricating run boundaries.
        let words = serde_json::json!([
            {"word": "one", "punctuated_word": "One", "start": 0.0, "end": 0.3, "speaker": 0},
            {"word": "two", "punctuated_word": "two", "start": 0.3, "end": 0.6},
            {"word": "three", "punctuated_word": "three.", "start": 0.6, "end": 0.9, "speaker": 1},
        ]);
        let json = results_json(true, serde_json::json!(null), "One two three.", words);
        let out = utterances_from_message(&json, ChannelLayout::Mono);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "One two three.");
    }
}

//! Speechmatics real-time transcription over WebSocket.
//!
//! Mono mixed audio + `diarization: "speaker"` — the migration path replacing
//! stereo channel attribution (docs/superpowers/specs/
//! 2026-07-14-diarization-speechmatics-design.md; provider evidence in
//! docs/DIARIZATION_RESEARCH.md). Anonymous diarizer labels (S1, S2, …) are
//! mapped to Founder/Prospect by `seat::SeatPinner` in the mapper task —
//! this module only speaks the wire protocol.
//!
//! Protocol (validated by the spike client in apps/desktop/spike/):
//! `StartRecognition` → wait `RecognitionStarted` → binary AddAudio frames →
//! `AddTranscript` finals with per-word `speaker` labels → `EndOfStream
//! {last_seq_no}` → `EndOfTranscript`. Partials are disabled; every emitted
//! utterance is final.

use anyhow::{bail, Context, Result};
use futures::{SinkExt, StreamExt};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, handshake::client::Request, Message};

use super::seat::{EvidenceRing, PinMode, SeatPinner};
use super::Utterance;

const DEFAULT_RT_URL: &str = "wss://eu2.rt.speechmatics.com/v2";

/// Finals-latency ceiling. The spike's max_delay sweep (1.0/2.0/4.0) showed
/// identical labels at every setting, so we run at the floor that leaves a
/// little headroom; measured finals arrive ~0.3s after this.
const MAX_DELAY_SECS: f64 = 1.0;

/// A diarized final span, pre-seat-mapping.
#[derive(Debug, Clone)]
pub struct RawUtterance {
    /// Diarizer label ("S1", "S2", … or "UU" for unknown).
    pub label: String,
    pub text: String,
    pub t_start: f64,
    pub t_end: f64,
}

/// Shared state between the audio forwarder (pushes mic/system RMS
/// evidence) and the seat mapper (consumes it to pin YOU). One mutex, held
/// for microseconds on either side.
pub struct SeatContext {
    inner: Mutex<SeatContextInner>,
}

struct SeatContextInner {
    evidence: EvidenceRing,
    pinner: SeatPinner,
}

impl SeatContext {
    pub fn new(mode: PinMode) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(SeatContextInner {
                evidence: EvidenceRing::default(),
                pinner: SeatPinner::new(mode),
            }),
        })
    }

    /// Called by the audio forwarder once per 100ms frame.
    pub fn push_evidence(&self, t: f64, mic_rms: f32, sys_rms: f32) {
        let mut inner = self.inner.lock().expect("seat context poisoned");
        inner.evidence.push(super::seat::EvidenceSample {
            t,
            mic_rms,
            sys_rms,
        });
    }

    fn assign(&self, raw: &RawUtterance) -> super::SpeakerId {
        let mut inner = self.inner.lock().expect("seat context poisoned");
        // Split borrow: evidence is read-only during assignment.
        let SeatContextInner { evidence, pinner } = &mut *inner;
        pinner.assign(&raw.label, raw.t_start, raw.t_end, evidence)
    }

    /// Telemetry accessors (numbers only, per the no-content rule).
    pub fn seat_pinned(&self) -> bool {
        self.inner.lock().expect("seat context poisoned").pinner.is_pinned()
    }
    pub fn seat_pin_seconds(&self) -> Option<f64> {
        self.inner.lock().expect("seat context poisoned").pinner.pinned_at_secs()
    }
    pub fn labels_seen(&self) -> usize {
        self.inner.lock().expect("seat context poisoned").pinner.labels_seen()
    }
}

pub struct SpeechmaticsStream {
    /// Send mono 16 kHz PCM i16 frames here (~100ms cadence). Dropping the
    /// sender ends the stream: EndOfStream is sent and the server flushes
    /// its final transcripts.
    pub audio_tx: mpsc::Sender<Vec<i16>>,
    raw_rx: Option<mpsc::UnboundedReceiver<RawUtterance>>,
}

impl SpeechmaticsStream {
    /// Connect with a short-lived JWT from `backend::fetch_speechmatics_token`.
    pub async fn connect(jwt: &SecretString) -> Result<Self> {
        let url = std::env::var("SPEECHMATICS_RT_URL")
            .ok()
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| DEFAULT_RT_URL.to_string());
        let host = url
            .split("://")
            .nth(1)
            .and_then(|rest| rest.split('/').next())
            .context("cannot parse host from Speechmatics URL")?
            .to_string();

        let request = Request::builder()
            .uri(&url)
            .header("Authorization", format!("Bearer {}", jwt.expose_secret()))
            .header(
                "Sec-WebSocket-Key",
                tungstenite::handshake::client::generate_key(),
            )
            .header("Sec-WebSocket-Version", "13")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Host", host)
            .body(())
            .context("failed to build Speechmatics WebSocket request")?;

        let (ws_stream, _response) = tokio_tungstenite::connect_async(request)
            .await
            .context("failed to connect to Speechmatics WebSocket")?;
        let (mut ws_sink, mut ws_source) = ws_stream.split();

        let start_msg = json!({
            "message": "StartRecognition",
            "audio_format": {
                "type": "raw",
                "encoding": "pcm_s16le",
                "sample_rate": 16_000,
            },
            "transcription_config": {
                "language": "en",
                "operating_point": "enhanced",
                "diarization": "speaker",
                "enable_partials": false,
                "max_delay": MAX_DELAY_SECS,
            },
        });
        ws_sink
            .send(Message::Text(start_msg.to_string()))
            .await
            .context("failed to send StartRecognition")?;

        // The server rejects audio sent before RecognitionStarted.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while let Some(msg) = ws_source.next().await {
                let Ok(Message::Text(txt)) = msg else { continue };
                let v: Value = match serde_json::from_str(&txt) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                match v["message"].as_str() {
                    Some("RecognitionStarted") => return Ok(()),
                    Some("Error") => bail!("Speechmatics rejected StartRecognition: {txt}"),
                    _ => {}
                }
            }
            bail!("connection closed before RecognitionStarted")
        })
        .await
        .context("timed out waiting for RecognitionStarted")??;

        let (audio_tx, mut audio_rx) = mpsc::channel::<Vec<i16>>(128);
        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<RawUtterance>();

        // Sender task: forward audio as binary frames, count them, and close
        // the session properly when the channel drops.
        tokio::spawn(async move {
            let mut seq: u64 = 0;
            let mut last_send = std::time::Instant::now();
            while let Some(pcm_i16) = audio_rx.recv().await {
                let now = std::time::Instant::now();
                let gap_ms = now.duration_since(last_send).as_millis();
                if gap_ms > 500 {
                    tracing::warn!(
                        event = "audio.speechmatics.send",
                        gap_ms,
                        "Speechmatics WS send gap exceeded 500ms"
                    );
                }
                last_send = now;
                let bytes: Vec<u8> = pcm_i16.iter().flat_map(|s| s.to_le_bytes()).collect();
                seq += 1;
                if ws_sink.send(Message::Binary(bytes)).await.is_err() {
                    tracing::warn!("speechmatics ws send failed, closing sender");
                    return;
                }
            }
            let eos = json!({"message": "EndOfStream", "last_seq_no": seq});
            if let Err(e) = ws_sink.send(Message::Text(eos.to_string())).await {
                tracing::warn!("speechmatics EndOfStream send failed: {e}");
            }
            tracing::debug!("speechmatics audio sender finished");
        });

        // Reader task: AddTranscript finals → per-speaker-run RawUtterances.
        tokio::spawn(async move {
            while let Some(msg) = ws_source.next().await {
                let msg = match msg {
                    Ok(m) => m,
                    Err(e) => {
                        tracing::warn!("speechmatics ws recv error: {e}");
                        break;
                    }
                };
                let text = match msg {
                    Message::Text(t) => t,
                    Message::Close(_) => break,
                    _ => continue,
                };
                let v: Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                match v["message"].as_str() {
                    Some("AddTranscript") => {
                        let mut receiver_gone = false;
                        for raw in raw_utterances_from_results(&v["results"]) {
                            if raw_tx.send(raw).is_err() {
                                receiver_gone = true;
                                break;
                            }
                        }
                        if receiver_gone {
                            break;
                        }
                    }
                    Some("EndOfTranscript") => break,
                    Some("Error") => {
                        tracing::error!("speechmatics error message: {text}");
                        break;
                    }
                    Some("Warning") => {
                        tracing::warn!("speechmatics warning: {text}");
                    }
                    _ => {}
                }
            }
            tracing::debug!("speechmatics reader finished");
        });

        Ok(Self {
            audio_tx,
            raw_rx: Some(raw_rx),
        })
    }

    /// Take the raw utterance receiver. Can only be called once; normally
    /// consumed by [`spawn_seat_mapper`].
    pub fn take_raw_rx(&mut self) -> Option<mpsc::UnboundedReceiver<RawUtterance>> {
        self.raw_rx.take()
    }
}

/// Merge window: a same-speaker fragment arriving within this many stream-
/// seconds of the pending utterance's end extends it instead of starting a
/// new one. Speechmatics emits AddTranscript messages every ~max_delay, so
/// without aggregation a monologue becomes word-confetti (163 one-word
/// utterances on a 2-min dogfood session).
const MERGE_GAP_S: f64 = 1.2;
/// Cap a merged utterance's span so a long monologue still reaches the UI
/// and coach in readable chunks rather than one giant paragraph at the end.
const MERGE_MAX_SPAN_S: f64 = 6.0;
/// Wall-clock flush: if no new fragment arrives for this long, emit the
/// pending utterance rather than sitting on it through a silence.
const FLUSH_IDLE_MS: u64 = 1_300;

fn should_merge(pending: &RawUtterance, next: &RawUtterance) -> bool {
    pending.label == next.label
        && next.t_start - pending.t_end <= MERGE_GAP_S
        && next.t_end - pending.t_start <= MERGE_MAX_SPAN_S
}

/// Bridge raw diarizer labels to the app's `Utterance` stream: consecutive
/// same-speaker fragments are merged into readable utterances, and each
/// merged utterance is seat-assigned at FLUSH time — so the pin state
/// reflects the full span (no mid-sentence Prospect→Founder splits). Phase 2
/// will additionally carry the raw label through as `remote_label`.
pub fn spawn_seat_mapper(
    mut raw_rx: mpsc::UnboundedReceiver<RawUtterance>,
    ctx: Arc<SeatContext>,
) -> mpsc::UnboundedReceiver<Utterance> {
    let (tx, rx) = mpsc::unbounded_channel::<Utterance>();
    tokio::spawn(async move {
        let mut pending: Option<RawUtterance> = None;
        let flush = |pending: &mut Option<RawUtterance>,
                     tx: &mpsc::UnboundedSender<Utterance>,
                     ctx: &SeatContext|
         -> bool {
            let Some(raw) = pending.take() else {
                return true;
            };
            let speaker = ctx.assign(&raw);
            tx.send(Utterance {
                speaker,
                text: raw.text,
                t_start: raw.t_start,
                t_end: raw.t_end,
                is_final: true,
            })
            .is_ok()
        };
        loop {
            let next = if pending.is_some() {
                match tokio::time::timeout(
                    std::time::Duration::from_millis(FLUSH_IDLE_MS),
                    raw_rx.recv(),
                )
                .await
                {
                    Ok(v) => v,
                    Err(_idle) => {
                        if !flush(&mut pending, &tx, &ctx) {
                            break;
                        }
                        continue;
                    }
                }
            } else {
                raw_rx.recv().await
            };
            match next {
                Some(raw) => match pending.as_mut() {
                    Some(p) if should_merge(p, &raw) => {
                        p.text.push(' ');
                        p.text.push_str(&raw.text);
                        p.t_end = p.t_end.max(raw.t_end);
                    }
                    _ => {
                        if !flush(&mut pending, &tx, &ctx) {
                            break;
                        }
                        pending = Some(raw);
                    }
                },
                None => {
                    let _ = flush(&mut pending, &tx, &ctx);
                    break;
                }
            }
        }
        tracing::debug!("speechmatics seat mapper finished");
    });
    rx
}

/// Group one AddTranscript's word/punctuation results into contiguous
/// same-speaker runs. Punctuation attaches to the current run without a
/// leading space and never opens one.
fn raw_utterances_from_results(results: &Value) -> Vec<RawUtterance> {
    let mut out: Vec<RawUtterance> = Vec::new();
    for r in results.as_array().into_iter().flatten() {
        let alt = &r["alternatives"][0];
        let Some(content) = alt["content"].as_str() else {
            continue;
        };
        let t_start = r["start_time"].as_f64().unwrap_or(0.0);
        let t_end = r["end_time"].as_f64().unwrap_or(t_start);
        let is_punct = r["type"].as_str() == Some("punctuation");
        let label = alt["speaker"].as_str().unwrap_or("UU");

        let extend_current = match out.last() {
            Some(last) => is_punct || last.label == label,
            None => false,
        };
        if extend_current {
            let last = out.last_mut().expect("checked above");
            if is_punct {
                last.text.push_str(content);
            } else {
                last.text.push(' ');
                last.text.push_str(content);
            }
            last.t_end = last.t_end.max(t_end);
        } else if !is_punct {
            out.push(RawUtterance {
                label: label.to_string(),
                text: content.to_string(),
                t_start,
                t_end,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(content: &str, speaker: &str, t0: f64, t1: f64) -> Value {
        json!({
            "type": "word",
            "start_time": t0,
            "end_time": t1,
            "alternatives": [{"content": content, "speaker": speaker}]
        })
    }

    fn punct(content: &str, speaker: &str, t: f64) -> Value {
        json!({
            "type": "punctuation",
            "start_time": t,
            "end_time": t,
            "alternatives": [{"content": content, "speaker": speaker}]
        })
    }

    #[test]
    fn groups_results_into_speaker_runs() {
        let results = json!([
            word("hey", "S1", 0.0, 0.3),
            word("there", "S1", 0.3, 0.6),
            punct(".", "S1", 0.6),
            word("hi", "S2", 1.0, 1.2),
            word("back", "S1", 2.0, 2.3),
        ]);
        let out = raw_utterances_from_results(&results);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].label, "S1");
        assert_eq!(out[0].text, "hey there.");
        assert_eq!(out[1].label, "S2");
        assert_eq!(out[1].text, "hi");
        assert_eq!(out[2].label, "S1");
        assert!((out[0].t_end - 0.6).abs() < 1e-9);
    }

    #[test]
    fn leading_punctuation_never_opens_a_run() {
        let results = json!([punct(",", "S1", 0.0), word("so", "S1", 0.1, 0.3)]);
        let out = raw_utterances_from_results(&results);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "so");
    }

    #[test]
    fn merges_same_speaker_fragments_within_gap() {
        let a = RawUtterance {
            label: "S1".into(),
            text: "hello".into(),
            t_start: 0.0,
            t_end: 1.0,
        };
        let close = RawUtterance {
            label: "S1".into(),
            text: "there".into(),
            t_start: 1.5,
            t_end: 2.0,
        };
        let far = RawUtterance {
            label: "S1".into(),
            text: "later".into(),
            t_start: 4.0,
            t_end: 4.5,
        };
        let other = RawUtterance {
            label: "S2".into(),
            text: "hi".into(),
            t_start: 1.2,
            t_end: 1.6,
        };
        assert!(should_merge(&a, &close));
        assert!(!should_merge(&a, &far), "gap beyond MERGE_GAP_S splits");
        assert!(!should_merge(&a, &other), "speaker change splits");
        let long = RawUtterance {
            label: "S1".into(),
            text: "x".into(),
            t_start: 5.9,
            t_end: 6.5,
        };
        let pending_long = RawUtterance {
            label: "S1".into(),
            text: "y".into(),
            t_start: 0.0,
            t_end: 5.8,
        };
        assert!(
            !should_merge(&pending_long, &long),
            "span beyond MERGE_MAX_SPAN_S splits"
        );
    }

    #[test]
    fn missing_speaker_tag_becomes_uu() {
        let results = json!([{
            "type": "word",
            "start_time": 0.0,
            "end_time": 0.4,
            "alternatives": [{"content": "hello"}]
        }]);
        let out = raw_utterances_from_results(&results);
        assert_eq!(out[0].label, "UU");
    }
}

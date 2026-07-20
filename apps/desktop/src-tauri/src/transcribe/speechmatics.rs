//! Speechmatics real-time transcription over WebSocket, `channel_and_speaker`
//! diarization — the migration path replacing stereo channel attribution
//! (docs/superpowers/specs/2026-07-14-diarization-speechmatics-design.md;
//! provider evidence in docs/DIARIZATION_RESEARCH.md).
//!
//! Two audio channels are sent separately: **mic → channel "you"** (the
//! founder, by construction — identical attribution to today's Deepgram
//! stereo path) and **system → channel "them"**, which Speechmatics diarizes
//! into distinct remote speakers (S1, S2, …). This keeps the founder-
//! attribution mechanism the product already ships with (channel-based, plus
//! the existing echo handling upstream) and adds only remote-speaker
//! separation — the original Jul 8 goal. No YOU-pinning heuristic is
//! involved; that mono-mix approach was dropped after dogfood showed single-
//! stream diarization merges short founder interjections into the remote
//! speaker (2026-07-15). See design doc §5c.
//!
//! Protocol (validated by the spike client in apps/desktop/spike/):
//! `StartRecognition` (diarization=channel_and_speaker,
//! channel_diarization_labels=[you, them]) → wait `RecognitionStarted` →
//! per-channel `AddChannelAudio` (base64-in-JSON — multichannel has no binary
//! path) → `AddTranscript` finals carrying a `channel` field + per-word
//! `speaker` labels → per-channel `EndOfChannel {last_seq_no}`.

use anyhow::{bail, Context, Result};
use base64::Engine;
use futures::{SinkExt, StreamExt};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, handshake::client::Request, Message};

use super::{SpeakerId, Utterance};

const DEFAULT_RT_URL: &str = "wss://eu2.rt.speechmatics.com/v2";
const CHANNEL_YOU: &str = "you";
const CHANNEL_THEM: &str = "them";

/// Finals-latency ceiling. The spike's max_delay sweep (1.0/2.0/4.0) showed
/// identical labels at every setting, so we run at the floor that leaves a
/// little headroom; measured finals arrive ~0.3s after this.
const MAX_DELAY_SECS: f64 = 1.0;

/// Which capture channel a frame belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chan {
    /// Founder mic → labeled "you".
    Mic,
    /// System/loopback (remote party) → diarized into remote speakers.
    System,
}

impl Chan {
    fn label(self) -> &'static str {
        match self {
            Chan::Mic => CHANNEL_YOU,
            Chan::System => CHANNEL_THEM,
        }
    }
}

/// One channel-tagged PCM frame from the audio forwarder.
pub struct ChannelFrame {
    pub chan: Chan,
    pub pcm: Vec<i16>,
}

/// A diarized span before role mapping. `is_final=false` marks a provisional
/// partial that drives the live interim line and is never merged or persisted.
#[derive(Debug, Clone)]
struct RawUtterance {
    /// Which channel produced it (mic = founder, system = remote).
    chan: Chan,
    /// Within-channel diarizer label ("S1", "S2", …). Only meaningful on the
    /// system channel; on the mic channel it's ignored (all founder).
    speaker: String,
    text: String,
    t_start: f64,
    t_end: f64,
    /// False for an `AddPartialTranscript` (display-only interim); true for a
    /// committed `AddTranscript` final.
    is_final: bool,
}

pub struct SpeechmaticsStream {
    /// Send channel-tagged 16 kHz PCM i16 frames here (~100ms cadence).
    /// Dropping the sender ends the stream: EndOfChannel is sent for both
    /// channels and the server flushes its final transcripts.
    pub audio_tx: mpsc::Sender<ChannelFrame>,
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
                "diarization": "channel_and_speaker",
                "channel_diarization_labels": [CHANNEL_YOU, CHANNEL_THEM],
                // Partials drive the live interim line (greyed/italic in the UI)
                // so the transcript reads near-realtime instead of waiting on
                // max_delay finals. Partials are display-only: they never reach
                // the DB, echo-guard, or coach (all gated on is_final), and the
                // YOU/THEM split rides the physical `channel` field (as stable
                // in partials as in finals), not the per-speaker diarizer label.
                "enable_partials": true,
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

        let (audio_tx, mut audio_rx) = mpsc::channel::<ChannelFrame>(256);
        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<RawUtterance>();

        // Sender task: base64-encode each channel frame into an
        // AddChannelAudio message; on drop, EndOfChannel for both channels.
        tokio::spawn(async move {
            let b64 = base64::engine::general_purpose::STANDARD;
            let mut seq_mic: u64 = 0;
            let mut seq_sys: u64 = 0;
            let mut last_send = std::time::Instant::now();
            while let Some(frame) = audio_rx.recv().await {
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
                let bytes: Vec<u8> = frame.pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
                match frame.chan {
                    Chan::Mic => seq_mic += 1,
                    Chan::System => seq_sys += 1,
                }
                let msg = json!({
                    "message": "AddChannelAudio",
                    "channel": frame.chan.label(),
                    "data": b64.encode(&bytes),
                });
                if ws_sink.send(Message::Text(msg.to_string())).await.is_err() {
                    tracing::warn!("speechmatics ws send failed, closing sender");
                    return;
                }
            }
            for (label, seq) in [(CHANNEL_YOU, seq_mic), (CHANNEL_THEM, seq_sys)] {
                let eoc = json!({"message": "EndOfChannel", "channel": label, "last_seq_no": seq});
                if let Err(e) = ws_sink.send(Message::Text(eoc.to_string())).await {
                    tracing::warn!("speechmatics EndOfChannel({label}) send failed: {e}");
                }
            }
            tracing::debug!("speechmatics audio sender finished");
        });

        // Reader task: AddTranscript finals → per-channel-run RawUtterances.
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
                let (is_final, is_transcript) = match v["message"].as_str() {
                    Some("AddTranscript") => (true, true),
                    Some("AddPartialTranscript") => (false, true),
                    _ => (false, false),
                };
                if is_transcript {
                    let chan = match v["channel"].as_str() {
                        Some(CHANNEL_YOU) => Chan::Mic,
                        // Any non-"you" channel (incl. absent) is the
                        // remote side — never mis-seat the founder.
                        _ => Chan::System,
                    };
                    let mut receiver_gone = false;
                    for raw in raw_utterances_from_results(chan, &v["results"], is_final) {
                        if raw_tx.send(raw).is_err() {
                            receiver_gone = true;
                            break;
                        }
                    }
                    if receiver_gone {
                        break;
                    }
                    continue;
                }
                match v["message"].as_str() {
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

    /// Wire the raw stream into the app `Utterance` stream + remote-speaker
    /// counter. Can only be called once.
    pub fn take_stream(&mut self) -> Option<(mpsc::UnboundedReceiver<Utterance>, RemoteSpeakerCount)> {
        let raw_rx = self.raw_rx.take()?;
        let counter = RemoteSpeakerCount::default();
        let rx = spawn_channel_mapper(raw_rx, counter.clone());
        Some((rx, counter))
    }
}

/// Shared count of distinct remote diarizer speakers seen this session
/// (telemetry `remote_speaker_count`; numbers only, no content).
#[derive(Clone, Default)]
pub struct RemoteSpeakerCount(std::sync::Arc<std::sync::atomic::AtomicU8>);

impl RemoteSpeakerCount {
    fn observe(&self, distinct: u8) {
        self.0
            .fetch_max(distinct, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn get(&self) -> u8 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Merge window: a same-channel/same-speaker fragment arriving within this
/// many stream-seconds extends the pending utterance. Speechmatics emits
/// AddTranscript every ~max_delay, so without aggregation a monologue becomes
/// word-confetti (163 one-word utterances on a 2-min dogfood session).
const MERGE_GAP_S: f64 = 1.2;
/// Cap a merged utterance's span so a long monologue still reaches the UI and
/// coach in readable chunks rather than one giant paragraph at the end. This
/// also bounds live latency for a continuous speaker: their text surfaces in
/// chunks of at most this span (a monologue at 6.0s felt laggy in dogfood —
/// 3.5s halves the wait while staying well above word-confetti granularity).
const MERGE_MAX_SPAN_S: f64 = 3.5;
/// Wall-clock flush: emit the pending utterance after this idle gap rather
/// than sitting on it through a silence.
const FLUSH_IDLE_MS: u64 = 1_300;

/// Utterances merge only within the same channel AND same remote speaker, so
/// two remote speakers never collapse and a founder interjection never joins
/// a remote turn.
fn merge_key(u: &RawUtterance) -> (Chan, &str) {
    match u.chan {
        Chan::Mic => (Chan::Mic, CHANNEL_YOU), // speaker label irrelevant for founder
        Chan::System => (Chan::System, u.speaker.as_str()),
    }
}

fn should_merge(pending: &RawUtterance, next: &RawUtterance) -> bool {
    merge_key(pending) == merge_key(next)
        && next.t_start - pending.t_end <= MERGE_GAP_S
        && next.t_end - pending.t_start <= MERGE_MAX_SPAN_S
}

fn role_of(raw: &RawUtterance) -> SpeakerId {
    match raw.chan {
        Chan::Mic => SpeakerId::Founder,
        Chan::System => SpeakerId::Prospect,
    }
}

/// Bridge channel-tagged diarizer output to the app `Utterance` stream:
/// consecutive fragments of the same channel+speaker merge into readable
/// utterances; mic → Founder, system → Prospect. (Phase 2 carries the remote
/// speaker index through as `remote_label` for multi-prospect display.)
///
/// Each channel has its OWN pending buffer: on laptop speakers the mic (echo)
/// and system (clean) fragments interleave word-by-word, and a single shared
/// buffer would flush them into one-word confetti (144 fragments / 65s
/// observed) — which then defeats the downstream text-level EchoGuard that
/// removes echoed founder text. Per-channel buffering keeps each side's
/// utterances coherent so EchoGuard can match them.
fn spawn_channel_mapper(
    mut raw_rx: mpsc::UnboundedReceiver<RawUtterance>,
    counter: RemoteSpeakerCount,
) -> mpsc::UnboundedReceiver<Utterance> {
    let (tx, rx) = mpsc::unbounded_channel::<Utterance>();
    tokio::spawn(async move {
        // Index 0 = mic (founder), 1 = system (remote).
        let mut slots: [Option<(RawUtterance, tokio::time::Instant)>; 2] = [None, None];
        // Stable 1-based labels for distinct remote diarizer speakers, assigned
        // in first-seen order on FINALS (authoritative). `next_label` is the
        // index the next new speaker will get. Partials look up read-only so a
        // transient interim never inflates the count.
        let mut remote_labels: std::collections::HashMap<String, u8> =
            std::collections::HashMap::new();
        let mut next_label: u8 = 1;
        // Diagnostic only (founder-side "You N" feasibility probe): distinct
        // diarizer labels seen on the MIC channel. If a call with two people at
        // the same laptop mic only ever logs one label, the AEC/voice-processing
        // is flattening the voices (or the labeled channel isn't sub-diarized)
        // and mic-side splitting isn't viable without a different mic path.
        // Does NOT change attribution — the founder stays unlabeled.
        let mut mic_labels: std::collections::HashSet<String> = std::collections::HashSet::new();
        let idle = std::time::Duration::from_millis(FLUSH_IDLE_MS);

        // Emits one utterance, stamping the remote label. System finals assign a
        // stable label (and update the distinct-speaker counter); system partials
        // look it up (falling back to the next index for a not-yet-final new
        // speaker); the founder mic channel is always unlabeled.
        let mut emit_raw = |raw: RawUtterance, tx: &mpsc::UnboundedSender<Utterance>| -> bool {
            let remote_label = match raw.chan {
                Chan::System if raw.is_final => match remote_labels.get(&raw.speaker) {
                    Some(&v) => Some(v),
                    None if distinct_word_count(&raw.text) >= MINT_MIN_DISTINCT_WORDS => {
                        let v =
                            assign_final_label(&raw.speaker, &mut remote_labels, &mut next_label);
                        counter.observe(remote_labels.len().min(u8::MAX as usize) as u8);
                        Some(v)
                    }
                    // A vendor id whose every final so far is backchannel-grade
                    // ("Mhm", "Yeah. No no no no.") is far more likely a
                    // diarizer fragment of an existing speaker than a new
                    // person — leave it unnumbered instead of minting a
                    // phantom "Them N". It can still earn a label from a later
                    // substantive final. See MINT_MIN_DISTINCT_WORDS.
                    None => None,
                },
                // Partial: number it ONLY if a final has already confirmed this
                // speaker. Partial diarization is provisional and noisier than
                // the committed pass, so trusting a partial's speaker label
                // (or worse, minting the next index for an unseen one) produced
                // a phantom "Them 2" on the live line that the authoritative
                // final then corrected back to "Them 1". Unknown → no number.
                Chan::System => remote_labels.get(&raw.speaker).copied(),
                Chan::Mic => {
                    // Probe only — log distinct mic-channel diarizer labels so we
                    // can tell whether founder-side "You N" splitting is viable.
                    // The founder stays unlabeled (None) regardless.
                    if raw.is_final && mic_labels.insert(raw.speaker.clone()) {
                        tracing::info!(
                            diarizer_label = %raw.speaker,
                            distinct_mic_speakers = mic_labels.len(),
                            "speechmatics: distinct MIC-channel speaker (founder-side probe; display unaffected)"
                        );
                    }
                    None
                }
            };
            tx.send(Utterance {
                speaker: role_of(&raw),
                text: raw.text,
                t_start: raw.t_start,
                t_end: raw.t_end,
                is_final: raw.is_final,
                remote_label,
            })
            .is_ok()
        };

        loop {
            // Wake at the earliest pending flush deadline (or block if idle).
            let now = tokio::time::Instant::now();
            let next_deadline = slots
                .iter()
                .flatten()
                .map(|(_, last)| *last + idle)
                .min();

            let recv = async {
                match next_deadline {
                    Some(dl) => {
                        tokio::select! {
                            v = raw_rx.recv() => Some(v),
                            _ = tokio::time::sleep_until(dl.max(now)) => None,
                        }
                    }
                    None => Some(raw_rx.recv().await),
                }
            }
            .await;

            match recv {
                // Timeout: flush any slot that has gone idle.
                None => {
                    let now = tokio::time::Instant::now();
                    for slot in slots.iter_mut() {
                        if slot.as_ref().is_some_and(|(_, last)| now.duration_since(*last) >= idle) {
                            let (raw, _) = slot.take().expect("checked");
                            if !emit_raw(raw, &tx) {
                                return;
                            }
                        }
                    }
                }
                // Stream closed: flush both slots and exit.
                Some(None) => {
                    for slot in slots.iter_mut() {
                        if let Some((raw, _)) = slot.take() {
                            let _ = emit_raw(raw, &tx);
                        }
                    }
                    break;
                }
                Some(Some(raw)) => {
                    // Partials are display-only: emit straight through as an
                    // interim (is_final=false) without touching the merge slots
                    // or the remote-speaker counter (emit_raw looks the label up
                    // read-only). They drive the live UI line and are replaced by
                    // the merged final that follows.
                    if !raw.is_final {
                        if !emit_raw(raw, &tx) {
                            return;
                        }
                        continue;
                    }
                    let idx = match raw.chan {
                        Chan::Mic => 0,
                        Chan::System => 1,
                    };
                    let now = tokio::time::Instant::now();
                    match &mut slots[idx] {
                        Some((pending, last)) if should_merge(pending, &raw) => {
                            pending.text.push(' ');
                            pending.text.push_str(&raw.text);
                            pending.t_end = pending.t_end.max(raw.t_end);
                            *last = now;
                        }
                        _ => {
                            // Speaker change within the system slot, or a
                            // fresh turn: flush the old, start the new.
                            if let Some((old, _)) = slots[idx].take() {
                                if !emit_raw(old, &tx) {
                                    return;
                                }
                            }
                            slots[idx] = Some((raw, now));
                        }
                    }
                }
            }
        }
        tracing::debug!("speechmatics channel mapper finished");
    });
    rx
}

/// A NEW remote diarizer speaker only earns a durable label once one of its
/// finals contains at least this many distinct word tokens. Calibrated on
/// dogfood data (2026-07-20 1:1 vs 2026-07-16 three-remote sessions): the
/// diarizer splits one person's backchannels into fresh vendor ids whose
/// finals never exceeded 4 distinct words ("Yeah. No no no no. This is"),
/// while every genuine additional speaker opened with 5+ ("Now. Are you broke
/// it."). Labels are evaluated on the merged utterance at flush, so a real
/// speaker's fragmented opener still accumulates toward the bar.
const MINT_MIN_DISTINCT_WORDS: usize = 5;

/// Distinct word tokens (case-insensitive, apostrophes kept so "that's" is one
/// token) — the phantom-vs-real signal is lexical diversity, not length:
/// "no no no no" is emphatic backchannel, not conversation.
fn distinct_word_count(text: &str) -> usize {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect::<std::collections::HashSet<_>>()
        .len()
}

/// Assign (or look up) the stable 1-based label for a distinct remote diarizer
/// speaker, in first-seen order. Called only on finals so a transient partial
/// can't claim a label a final never confirms.
fn assign_final_label(
    speaker: &str,
    labels: &mut std::collections::HashMap<String, u8>,
    next: &mut u8,
) -> u8 {
    if let Some(&v) = labels.get(speaker) {
        return v;
    }
    let v = *next;
    labels.insert(speaker.to_string(), v);
    *next = next.saturating_add(1);
    // One line per distinct remote the FINAL (committed) diarization produces —
    // the ground truth for how many people Speechmatics actually separated on
    // the system channel this session. No transcript content, diarizer label
    // only. If a genuinely 2-person call only ever logs "remote #1", the
    // committed pass is under-separating and speaker_sensitivity needs a bump.
    // NB: no custom `target:` — the log filter enables the module path
    // (`nugget_lib::transcribe::speechmatics`); a custom target is filtered out.
    tracing::info!(
        diarizer_label = speaker,
        remote_index = v,
        "speechmatics: new distinct remote speaker (finals)"
    );
    v
}

/// Group one AddTranscript's word/punctuation results into contiguous
/// same-speaker runs within a channel. Punctuation attaches to the current
/// run without a leading space and never opens one.
fn raw_utterances_from_results(chan: Chan, results: &Value, is_final: bool) -> Vec<RawUtterance> {
    let mut out: Vec<RawUtterance> = Vec::new();
    for r in results.as_array().into_iter().flatten() {
        let alt = &r["alternatives"][0];
        let Some(content) = alt["content"].as_str() else {
            continue;
        };
        let t_start = r["start_time"].as_f64().unwrap_or(0.0);
        let t_end = r["end_time"].as_f64().unwrap_or(t_start);
        let is_punct = r["type"].as_str() == Some("punctuation");
        let speaker = alt["speaker"].as_str().unwrap_or("UU");

        let extend_current = match out.last() {
            Some(last) => is_punct || last.speaker == speaker,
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
                chan,
                speaker: speaker.to_string(),
                text: content.to_string(),
                t_start,
                t_end,
                is_final,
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

    fn raw(chan: Chan, speaker: &str, t0: f64, t1: f64) -> RawUtterance {
        RawUtterance {
            chan,
            speaker: speaker.into(),
            text: "x".into(),
            t_start: t0,
            t_end: t1,
            is_final: true,
        }
    }

    #[test]
    fn mic_channel_is_always_founder() {
        let u = raw(Chan::Mic, "S1", 0.0, 1.0);
        assert_eq!(role_of(&u), SpeakerId::Founder);
    }

    #[test]
    fn system_channel_is_always_prospect() {
        let u = raw(Chan::System, "S2", 0.0, 1.0);
        assert_eq!(role_of(&u), SpeakerId::Prospect);
    }

    #[test]
    fn two_remote_speakers_never_merge() {
        // The Jul 8 failure in miniature: distinct system-channel speakers
        // must stay distinct utterances.
        let s1 = raw(Chan::System, "S1", 0.0, 1.0);
        let s2 = raw(Chan::System, "S2", 1.1, 2.0);
        assert!(!should_merge(&s1, &s2));
    }

    #[test]
    fn founder_never_merges_into_remote() {
        // A short founder interjection right after a remote turn must NOT be
        // absorbed — the exact mono-diarization failure channel mode fixes.
        let them = raw(Chan::System, "S1", 0.0, 2.0);
        let you = raw(Chan::Mic, "S1", 2.1, 2.6);
        assert!(!should_merge(&them, &you));
    }

    #[test]
    fn same_remote_speaker_merges_within_gap() {
        let a = raw(Chan::System, "S1", 0.0, 1.0);
        let close = raw(Chan::System, "S1", 1.5, 2.0);
        let far = raw(Chan::System, "S1", 4.0, 4.5);
        assert!(should_merge(&a, &close));
        assert!(!should_merge(&a, &far));
    }

    #[test]
    fn groups_results_into_speaker_runs_within_channel() {
        let results = json!([
            word("hey", "S1", 0.0, 0.3),
            word("there", "S1", 0.3, 0.6),
            punct(".", "S1", 0.6),
            word("hi", "S2", 1.0, 1.2),
        ]);
        let out = raw_utterances_from_results(Chan::System, &results, true);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].speaker, "S1");
        assert_eq!(out[0].text, "hey there.");
        assert_eq!(out[1].speaker, "S2");
        assert!(out.iter().all(|u| u.chan == Chan::System));
        assert!(out.iter().all(|u| u.is_final));
    }

    #[test]
    fn leading_punctuation_never_opens_a_run() {
        let results = json!([punct(",", "S1", 0.0), word("so", "S1", 0.1, 0.3)]);
        let out = raw_utterances_from_results(Chan::Mic, &results, true);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "so");
    }

    #[test]
    fn partials_are_marked_not_final() {
        let results = json!([word("hello", CHANNEL_YOU, 0.0, 0.4)]);
        let out = raw_utterances_from_results(Chan::Mic, &results, false);
        assert_eq!(out.len(), 1);
        assert!(!out[0].is_final);
    }

    #[tokio::test]
    async fn partials_pass_through_immediately_without_merging() {
        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<RawUtterance>();
        let mut out_rx = spawn_channel_mapper(raw_rx, RemoteSpeakerCount::default());

        // A partial must surface on its own, unbuffered, as a non-final
        // interim — not sit in the merge slot waiting for an idle flush.
        raw_tx
            .send(RawUtterance {
                chan: Chan::System,
                speaker: "S1".into(),
                text: "partial words".into(),
                t_start: 0.0,
                t_end: 0.5,
                is_final: false,
            })
            .unwrap();

        let got = out_rx.recv().await.expect("interim emitted");
        assert_eq!(got.speaker, SpeakerId::Prospect);
        assert_eq!(got.text, "partial words");
        assert!(!got.is_final);
        // A partial for a speaker no final has confirmed yet is UNNUMBERED —
        // provisional partial diarization must not mint a phantom "Them 2".
        assert_eq!(got.remote_label, None);
    }

    #[tokio::test]
    async fn partial_numbered_only_after_a_final_confirms_the_speaker() {
        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<RawUtterance>();
        let mut out_rx = spawn_channel_mapper(raw_rx, RemoteSpeakerCount::default());

        // Finals carry mint-worthy text (>= MINT_MIN_DISTINCT_WORDS distinct
        // words); the partial's content is irrelevant since partials only look
        // labels up.
        let mk = |spk: &str, t0: f64, is_final: bool| RawUtterance {
            chan: Chan::System,
            speaker: spk.into(),
            text: if is_final {
                "let me share a substantive thought".into()
            } else {
                "x".into()
            },
            t_start: t0,
            t_end: t0 + 1.0,
            is_final,
        };
        // Labels are assigned when a final FLUSHES from the merge slot, so the
        // S2 final flushes S1's slot (assigning S1→1); a following S1 partial
        // then carries the confirmed label. Emission order: S1 final, S1 partial,
        // then S2 final on close.
        raw_tx.send(mk("S1", 0.0, true)).unwrap();
        raw_tx.send(mk("S2", 2.0, true)).unwrap();
        raw_tx.send(mk("S1", 3.0, false)).unwrap();
        drop(raw_tx);

        let e1 = out_rx.recv().await.unwrap();
        assert!(e1.is_final && e1.remote_label == Some(1));
        let e2 = out_rx.recv().await.unwrap();
        assert!(!e2.is_final && e2.remote_label == Some(1)); // confirmed S1
        let e3 = out_rx.recv().await.unwrap();
        assert!(e3.is_final && e3.remote_label == Some(2));
    }

    #[tokio::test]
    async fn distinct_remotes_get_stable_1based_labels() {
        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<RawUtterance>();
        let mut out_rx = spawn_channel_mapper(raw_rx, RemoteSpeakerCount::default());

        // Two distinct system speakers + a founder turn. First-seen remote → 1,
        // second → 2, the founder is unlabeled, and S1 seen again keeps label 1.
        for (chan, spk, t0, t1, txt) in [
            (Chan::System, "S1", 0.0, 1.0, "here is my opening substantive turn"),
            (Chan::System, "S2", 2.0, 3.0, "and here is a second speaker talking"),
            (Chan::Mic, "S9", 4.0, 5.0, "the founder says something long here too"),
            (Chan::System, "S1", 6.0, 7.0, "the first speaker takes another turn"),
        ] {
            raw_tx
                .send(RawUtterance {
                    chan,
                    speaker: spk.into(),
                    text: txt.into(),
                    t_start: t0,
                    t_end: t1,
                    is_final: true,
                })
                .unwrap();
        }
        drop(raw_tx);

        let mut labels = Vec::new();
        while let Some(u) = out_rx.recv().await {
            labels.push((u.speaker, u.remote_label));
        }
        assert_eq!(
            labels,
            vec![
                (SpeakerId::Prospect, Some(1)),
                (SpeakerId::Prospect, Some(2)),
                (SpeakerId::Founder, None),
                (SpeakerId::Prospect, Some(1)),
            ]
        );
    }

    #[tokio::test]
    async fn backchannel_only_speakers_never_mint_labels() {
        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<RawUtterance>();
        let counter = RemoteSpeakerCount::default();
        let mut out_rx = spawn_channel_mapper(raw_rx, counter.clone());

        // The 2026-07-20 dogfood failure in miniature: the diarizer splits one
        // remote human's backchannels into fresh vendor ids (S2/S3 here), and
        // every one of those finals is lexically trivial — the richest phantom
        // observed was "Yeah. No no no no. This is" (4 distinct words). A vendor
        // id must not earn a durable "Them N" label until it produces a final
        // with real lexical content; a later genuinely-substantive new speaker
        // (S4) still mints immediately.
        let mk = |spk: &str, t0: f64, txt: &str| RawUtterance {
            chan: Chan::System,
            speaker: spk.into(),
            text: txt.into(),
            t_start: t0,
            t_end: t0 + 1.0,
            is_final: true,
        };
        raw_tx
            .send(mk("S1", 0.0, "let's walk through the rollout plan for the quarter"))
            .unwrap();
        raw_tx.send(mk("S2", 5.0, "Mhm.")).unwrap();
        raw_tx.send(mk("S3", 10.0, "Yeah. No no no no. This is")).unwrap();
        raw_tx.send(mk("S2", 15.0, "Yes, yes")).unwrap();
        raw_tx
            .send(mk("S4", 20.0, "sorry to interject but the budget approval just landed"))
            .unwrap();
        raw_tx.send(mk("S3", 25.0, "I agree. I agree")).unwrap();
        drop(raw_tx);

        let mut got = Vec::new();
        while let Some(u) = out_rx.recv().await {
            got.push((u.text, u.remote_label));
        }
        let labels: Vec<Option<u8>> = got.iter().map(|(_, l)| *l).collect();
        assert_eq!(
            labels,
            vec![Some(1), None, None, None, Some(2), None],
            "phantom backchannel speakers must stay unnumbered; got {got:?}"
        );
        // Telemetry must count substantive remotes only — a 1:1 with grunt
        // phantoms reported remote_speaker_count=6 and corrupted the rollout
        // metric.
        assert_eq!(counter.get(), 2);
    }

    #[tokio::test]
    async fn finals_still_merge_within_span() {
        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<RawUtterance>();
        let mut out_rx = spawn_channel_mapper(raw_rx, RemoteSpeakerCount::default());

        // The merged utterance (not each fragment) is what the label mint
        // evaluates at flush, so two sub-threshold fragments that merge into a
        // substantive utterance still earn the label.
        for (t0, t1, txt) in [(0.0, 1.0, "we should review the"), (1.2, 2.0, "plan tomorrow")] {
            raw_tx
                .send(RawUtterance {
                    chan: Chan::System,
                    speaker: "S1".into(),
                    text: txt.into(),
                    t_start: t0,
                    t_end: t1,
                    is_final: true,
                })
                .unwrap();
        }
        drop(raw_tx); // close the stream so the pending slot flushes and exits

        let got = out_rx.recv().await.expect("merged final emitted");
        assert!(got.is_final);
        assert_eq!(got.text, "we should review the plan tomorrow");
        assert_eq!(got.remote_label, Some(1));
    }

    #[test]
    fn remote_speaker_count_tracks_distinct_labels() {
        let c = RemoteSpeakerCount::default();
        c.observe(1);
        c.observe(3);
        c.observe(2);
        assert_eq!(c.get(), 3);
    }
}

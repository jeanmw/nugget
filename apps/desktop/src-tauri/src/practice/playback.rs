//! Counterpart audio playback: a segmented sample ring drained by a cpal
//! output stream on a dedicated thread.
//!
//! Two properties the practice design depends on live here:
//!
//! 1. **Per-sentence playback-start signaling.** Audio is pushed in
//!    sentence-sized segments; the output callback reports the moment it
//!    consumes a segment's first sample. That signal is what triggers
//!    transcript injection ("inject at playback start") and anchors echo
//!    suppression to the time the words were actually audible.
//!
//! 2. **Default-device follow.** cpal streams never follow Windows
//!    default-device changes (spike run 2: audio kept playing on the
//!    speakers after headphones were plugged in, stranding the user in
//!    echo-land), so the owning thread polls the default output device
//!    and rebuilds the stream when it changes (~1s takeover).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use tokio::sync::mpsc;

use super::turn::Levels;

/// All counterpart audio is synthesized at 16 kHz mono and resampled to
/// the device rate in the output callback.
pub const TTS_SAMPLE_RATE: u32 = 16_000;

/// The output callback consumed the first sample of segment `id` —
/// its sentence just became audible.
#[derive(Debug, Clone, Copy)]
pub struct SegmentStarted {
    pub id: u64,
    /// Samples buffered for this segment at start time. A lower bound on
    /// its true length (TTS may still be appending) — used only for the
    /// injected utterance's cosmetic t_end.
    pub buffered_samples: usize,
}

struct Segment {
    id: u64,
    samples: VecDeque<f32>,
    started: bool,
}

#[derive(Default)]
struct RingInner {
    segments: VecDeque<Segment>,
    /// Cancelled segment ids. Their frames may still be in flight from
    /// TTS after a clear; without the tombstone, a late `push` would
    /// re-create the segment at the back and a cancelled sentence would
    /// resurrect mid-conversation. Ids are session-unique, and a session
    /// sees at most a few dozen cancellations — no pruning needed.
    dead: std::collections::HashSet<u64>,
}

/// Sentence-segmented playback buffer. TTS appends; the output callback
/// drains front-to-back and reports segment starts.
#[derive(Default)]
pub struct PlaybackRing {
    inner: Mutex<RingInner>,
}

impl PlaybackRing {
    /// Append synthesized samples to segment `id`, creating it at the
    /// back of the queue on first append. Segments arrive in sentence
    /// order because the TTS WebSocket is ordered. Frames for cancelled
    /// ids are discarded — after a preempt, the dead sentences' audio
    /// keeps streaming in from TTS and must go nowhere.
    pub fn push(&self, id: u64, samples: &[f32]) {
        let mut inner = self.inner.lock().expect("playback ring poisoned");
        if inner.dead.contains(&id) {
            return;
        }
        match inner.segments.back_mut() {
            Some(seg) if seg.id == id => seg.samples.extend(samples.iter().copied()),
            _ => inner.segments.push_back(Segment {
                id,
                samples: samples.iter().copied().collect(),
                started: false,
            }),
        }
    }

    /// Drop everything (barge-in). Queued-but-unstarted segments
    /// disappear before their sentences were ever audible — which is
    /// exactly why injection waits for playback start.
    pub fn clear(&self) {
        let mut inner = self.inner.lock().expect("playback ring poisoned");
        let ids: Vec<u64> = inner.segments.iter().map(|s| s.id).collect();
        inner.dead.extend(ids);
        inner.segments.clear();
    }

    /// Drop queued segments but let the currently AUDIBLE sentence
    /// finish (preempt). Test 2's dominant complaint was replies dying
    /// mid-word when the user's continued speech committed a new turn —
    /// a person finishes their sentence before responding to the new
    /// thing. The finishing sentence was already injected at its
    /// playback start, so the transcript stays truthful — and because
    /// its id stays LIVE, its still-arriving tail frames keep appending
    /// and it plays out in full (test 7: clearing TTS upstream instead
    /// cut long sentences mid-word; the caller must NOT clear TTS on
    /// this path).
    pub fn clear_queued(&self) {
        let mut inner = self.inner.lock().expect("playback ring poisoned");
        let keep_front = inner.segments.front().is_some_and(|f| f.started);
        let skip = usize::from(keep_front);
        let ids: Vec<u64> = inner.segments.iter().skip(skip).map(|s| s.id).collect();
        inner.dead.extend(ids);
        if keep_front {
            inner.segments.truncate(1);
        } else {
            inner.segments.clear();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.inner
            .lock()
            .expect("playback ring poisoned")
            .segments
            .is_empty()
    }

    /// Drain up to `n` samples for the output callback, reporting any
    /// segments whose first sample was consumed by this call.
    fn drain(&self, n: usize, started: &mut Vec<SegmentStarted>) -> Vec<f32> {
        let mut inner = self.inner.lock().expect("playback ring poisoned");
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            let Some(seg) = inner.segments.front_mut() else {
                break;
            };
            if !seg.started && !seg.samples.is_empty() {
                seg.started = true;
                started.push(SegmentStarted {
                    id: seg.id,
                    buffered_samples: seg.samples.len(),
                });
            }
            let take = (n - out.len()).min(seg.samples.len());
            out.extend(seg.samples.drain(..take));
            if seg.samples.is_empty() {
                // A started-but-still-synthesizing segment may get more
                // frames appended under the same id; push() re-creates it
                // at the back, which keeps sample order because segments
                // ahead of it are already fully played by then.
                inner.segments.pop_front();
            }
        }
        out
    }
}

/// Spawn the playback thread. It owns the cpal stream (streams aren't
/// reliably Send, so build/drop stays on one thread) and rebuilds it
/// whenever the default output device changes. Returns when `stop` goes
/// true. Segment starts are reported on `started_tx`; playback energy is
/// stamped on the shared session clock so echo decisions can be aligned
/// to when the words were actually audible.
pub(crate) fn spawn_output_thread(
    ring: Arc<PlaybackRing>,
    levels: Arc<Levels>,
    clock: Arc<super::SessionClock>,
    started_tx: mpsc::UnboundedSender<SegmentStarted>,
    stop: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("practice-playback".into())
        .spawn(move || {
            let mut current_name = String::new();
            let mut stream: Option<cpal::Stream> = None;
            while !stop.load(Ordering::Relaxed) {
                let host = cpal::default_host();
                if let Some(device) = host.default_output_device() {
                    let name = device.name().unwrap_or_default();
                    if stream.is_none() || name != current_name {
                        stream = None; // drop the old stream first
                        match build_output_stream(
                            &device,
                            Arc::clone(&ring),
                            Arc::clone(&levels),
                            Arc::clone(&clock),
                            started_tx.clone(),
                        ) {
                            Ok(s) => {
                                tracing::info!(device = %name, "practice playback device");
                                stream = Some(s);
                                current_name = name;
                            }
                            Err(e) => tracing::warn!(
                                device = %name,
                                "practice output stream rebuild failed: {e:#}"
                            ),
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(1000));
            }
            drop(stream);
            tracing::debug!("practice playback thread stopped");
        })
        .expect("spawn practice playback thread");
}

/// Build the output stream on a specific device; drains the ring,
/// resampling 16 kHz mono → device rate/channels.
fn build_output_stream(
    device: &cpal::Device,
    ring: Arc<PlaybackRing>,
    levels: Arc<Levels>,
    clock: Arc<super::SessionClock>,
    started_tx: mpsc::UnboundedSender<SegmentStarted>,
) -> Result<cpal::Stream> {
    let config = device
        .default_output_config()
        .context("practice output config")?;
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;

    let mut started_scratch: Vec<SegmentStarted> = Vec::new();
    let stream = device.build_output_stream(
        &config.into(),
        move |out: &mut [f32], _| {
            let frames = out.len() / channels;
            let need_src = (frames as u64 * TTS_SAMPLE_RATE as u64 / rate as u64) as usize + 2;
            started_scratch.clear();
            let src = ring.drain(need_src, &mut started_scratch);
            for s in &started_scratch {
                let _ = started_tx.send(*s);
            }
            if src.is_empty() {
                out.fill(0.0);
                return;
            }
            let sq: f32 = src.iter().map(|s| s * s).sum::<f32>() / src.len() as f32;
            levels.note_playback(clock.now_secs(), sq.sqrt());
            let up = resample_linear(&src, TTS_SAMPLE_RATE, rate);
            for (i, frame) in out.chunks_mut(channels).enumerate() {
                let s = up.get(i).copied().unwrap_or(0.0);
                for c in frame.iter_mut() {
                    *c = s;
                }
            }
        },
        |e| tracing::warn!("practice output stream error: {e}"),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// Linear resampler — speech-grade, matches the file_source approach.
fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from_rate as f64 / to_rate as f64;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let a = input[idx.min(input.len() - 1)];
        let b = input[(idx + 1).min(input.len() - 1)];
        out.push(a + (b - a) * frac);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_reports_each_segment_start_exactly_once() {
        let ring = PlaybackRing::default();
        ring.push(1, &[0.1; 100]);
        ring.push(2, &[0.2; 100]);

        let mut started = Vec::new();
        let first = ring.drain(60, &mut started);
        assert_eq!(first.len(), 60);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].id, 1);

        // Rest of segment 1 + start of segment 2.
        started.clear();
        let second = ring.drain(60, &mut started);
        assert_eq!(second.len(), 60);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].id, 2);

        // No re-reporting on subsequent drains.
        started.clear();
        let _ = ring.drain(200, &mut started);
        assert!(started.is_empty());
        assert!(ring.is_empty());
    }

    #[test]
    fn clear_queued_lets_the_audible_sentence_finish() {
        let ring = PlaybackRing::default();
        ring.push(1, &[0.1; 100]);
        ring.push(2, &[0.2; 100]);
        ring.push(3, &[0.3; 100]);
        let mut started = Vec::new();
        let _ = ring.drain(10, &mut started); // segment 1 is audible
        ring.clear_queued();
        // Segment 1's still-arriving tail keeps appending (its id is
        // live) — test 7: the audible sentence must play out IN FULL,
        // including frames delivered after the preempt.
        ring.push(1, &[0.1; 50]);
        // Late frames for the cancelled segments go nowhere.
        ring.push(2, &[0.2; 50]);
        started.clear();
        let out = ring.drain(400, &mut started);
        assert_eq!(out.len(), 140, "90 buffered + 50 late tail frames");
        assert!(started.is_empty());
        assert!(ring.is_empty());

        // With nothing audible, clear_queued behaves like clear.
        ring.push(4, &[0.4; 10]);
        ring.clear_queued();
        assert!(ring.is_empty());
    }

    #[test]
    fn clear_drops_unplayed_segments_silently() {
        let ring = PlaybackRing::default();
        ring.push(1, &[0.1; 10]);
        ring.push(2, &[0.2; 10]);
        let mut started = Vec::new();
        let _ = ring.drain(5, &mut started); // segment 1 became audible
        ring.clear();
        assert!(ring.is_empty());
        // Segment 2 never started — nothing may report it after a clear,
        // and late frames for BOTH ids are tombstoned (a barged sentence
        // must not resurrect when its in-flight audio lands).
        ring.push(1, &[0.1; 20]);
        ring.push(2, &[0.2; 20]);
        started.clear();
        let out = ring.drain(100, &mut started);
        assert!(out.is_empty() && started.is_empty());
    }

    #[test]
    fn push_appends_to_open_tail_segment() {
        let ring = PlaybackRing::default();
        ring.push(7, &[0.1; 10]);
        ring.push(7, &[0.1; 10]);
        let mut started = Vec::new();
        let out = ring.drain(25, &mut started);
        assert_eq!(out.len(), 20, "both appends drain as one segment");
        assert_eq!(started.len(), 1);
    }

    #[test]
    fn resample_identity_and_downsample() {
        let input = [0.0f32, 0.5, 1.0, 0.5];
        assert_eq!(resample_linear(&input, 16_000, 16_000), input.to_vec());
        let up = resample_linear(&input, 16_000, 32_000);
        assert_eq!(up.len(), 8);
    }
}

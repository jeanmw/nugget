//! Non-biometric YOU-pinning for diarized mono transcription.
//!
//! The diarizer returns anonymous labels (S1, S2, …). This module decides
//! which label is the founder by correlating each label's speech spans with
//! **system-channel (loopback) activity**: the loopback IS the remote audio,
//! so a remote label's speech always co-occurs with an active system channel,
//! while the founder's speech happens over a quiet one. Crucially this is
//! immune to mic gain: an earlier amplitude-comparison design (mic RMS vs
//! sys RMS) inverted on setups where the mic's room pickup of the laptop
//! speakers was louder than the loopback's digital level, pinning YOU onto a
//! remote voice (first dogfood run, 2026-07-15). Activity thresholds reuse
//! the calibrated audio constants (`channel_health::ACTIVE_RMS_FLOOR` for
//! the mic, `echo_gate::LOOPBACK_ACTIVE_RMS` for the system channel). See
//! docs/superpowers/specs/2026-07-14-diarization-speechmatics-design.md §3.

use std::collections::{HashMap, VecDeque};

use super::SpeakerId;

/// One 100ms evidence sample from the audio forwarder.
#[derive(Debug, Clone, Copy)]
pub struct EvidenceSample {
    /// Stream time in seconds (same clock as utterance timestamps).
    pub t: f64,
    pub mic_rms: f32,
    pub sys_rms: f32,
}

/// Bounded ring of evidence samples. The diarizer's finals lag the audio by
/// max_delay (~1-2s) plus network; 120s of headroom is far more than enough
/// and stays tiny (1200 samples).
pub struct EvidenceRing {
    samples: VecDeque<EvidenceSample>,
    cap: usize,
}

impl Default for EvidenceRing {
    fn default() -> Self {
        Self::new(1200)
    }
}

impl EvidenceRing {
    pub fn new(cap: usize) -> Self {
        Self {
            samples: VecDeque::with_capacity(cap),
            cap,
        }
    }

    pub fn push(&mut self, s: EvidenceSample) {
        if self.samples.len() == self.cap {
            self.samples.pop_front();
        }
        self.samples.push_back(s);
    }

    /// Classify a time span's frames by channel activity. Returns None when
    /// no samples overlap the span (evidence evicted, or clock mismatch).
    fn activity(&self, t_start: f64, t_end: f64) -> Option<SpanActivity> {
        let mut out = SpanActivity::default();
        for s in &self.samples {
            if s.t >= t_start && s.t <= t_end {
                out.frames += 1;
                out.mic_sum += s.mic_rms;
                out.sys_sum += s.sys_rms;
                let sys_active =
                    s.sys_rms > crate::audio::echo_gate::LOOPBACK_ACTIVE_RMS;
                let mic_active =
                    s.mic_rms > crate::audio::channel_health::ACTIVE_RMS_FLOOR;
                if sys_active {
                    // Remote audio is playing — whatever the diarizer heard in
                    // this window came (at least partly) from the far side.
                    // Echo makes the mic active in exactly these windows, so
                    // mic activity here proves nothing.
                    out.remote_frames += 1;
                } else if mic_active {
                    // Mic active while the loopback is quiet: only the local
                    // user can do that.
                    out.founder_frames += 1;
                }
            }
        }
        (out.frames > 0).then_some(out)
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct SpanActivity {
    frames: u32,
    founder_frames: u32,
    remote_frames: u32,
    mic_sum: f32,
    sys_sum: f32,
}

/// How the pinner decides. MicEvidence needs a real system stream to compare
/// against; sessions that never had one (mic-only fallback) use the legacy
/// first-speaker heuristic so behavior there is unchanged from today.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PinMode {
    MicEvidence,
    FirstSpeaker,
}

/// Cumulative mic-dominance a label must reach before pinning (in
/// dominance-weighted seconds — roughly "2s of clearly mic-while-loopback-
/// quiet speech"). 3.0 left the user's first short interjection unpinned on
/// the 2026-07-15 dogfood run (score 2.24); with the loopback-liveness gate
/// filtering garbage evidence, 2.0 is safe and pins on the first sentence.
const PIN_THRESHOLD: f64 = 2.0;
/// A challenger label must beat the pinned label's score by this much to
/// steal the pin. Label flips mid-call are worse than a slow first pin.
const REPIN_MARGIN: f64 = 10.0;
/// The loopback must have proven alive (this many remote-active frames seen
/// across all labels, ~2s of remote audio) before founder evidence means
/// anything. A dead system-audio tap makes every speech span look
/// mic-while-loopback-quiet, and scoring that garbage pinned YOU onto an
/// arbitrary label (2026-07-15 dogfood, dead-tap session). Until the
/// loopback proves alive we neither score nor pin — utterances stay
/// Prospect, the safe default.
const MIN_REMOTE_FRAMES_GLOBAL: u32 = 20;

/// Decides which diarizer label is the founder.
pub struct SeatPinner {
    mode: PinMode,
    scores: HashMap<String, f64>,
    pinned: Option<String>,
    first_label: Option<String>,
    /// Stream time when the pin landed (telemetry: seat_pin_seconds).
    pinned_at: Option<f64>,
    /// Remote-active frames observed across all labels — loopback liveness.
    remote_frames_total: u32,
}

impl SeatPinner {
    pub fn new(mode: PinMode) -> Self {
        Self {
            mode,
            scores: HashMap::new(),
            pinned: None,
            first_label: None,
            pinned_at: None,
            remote_frames_total: 0,
        }
    }

    /// Feed one final utterance span and get its seat.
    ///
    /// Also updates the running pin. Utterances that arrive before any pin
    /// exists map to Prospect — safe default, identical to today's mono
    /// fallback for a not-yet-identified speaker.
    pub fn assign(
        &mut self,
        label: &str,
        t_start: f64,
        t_end: f64,
        evidence: &EvidenceRing,
    ) -> SpeakerId {
        match self.mode {
            PinMode::FirstSpeaker => {
                let first = self.first_label.get_or_insert_with(|| label.to_string());
                if first == label {
                    SpeakerId::Founder
                } else {
                    SpeakerId::Prospect
                }
            }
            PinMode::MicEvidence => {
                self.observe(label, t_start, t_end, evidence);
                match &self.pinned {
                    Some(p) if p == label => SpeakerId::Founder,
                    Some(_) => SpeakerId::Prospect,
                    None => SpeakerId::Prospect,
                }
            }
        }
    }

    fn observe(&mut self, label: &str, t_start: f64, t_end: f64, evidence: &EvidenceRing) {
        let Some(act) = evidence.activity(t_start, t_end) else {
            return;
        };
        if act.founder_frames == 0 && act.remote_frames == 0 {
            // Silence on both channels — nothing to learn from this span.
            return;
        }
        self.remote_frames_total += act.remote_frames;
        if self.remote_frames_total < MIN_REMOTE_FRAMES_GLOBAL {
            // Loopback hasn't proven alive yet — founder evidence is
            // meaningless (a dead tap makes everyone look mic-dominant).
            // Also drop anything accumulated so far, so eventual scores are
            // built purely on live-loopback evidence.
            self.scores.clear();
            tracing::debug!(
                event = "seat.evidence",
                label,
                remote_frames_total = self.remote_frames_total,
                "seat evidence deferred — loopback not yet proven alive"
            );
            return;
        }
        // Dominance in [-1, 1]: +1 = the span is entirely mic-while-loopback-
        // quiet (only the local user can produce that), -1 = entirely
        // loopback-active (remote speech, echo included). Weight by span
        // length so one long turn counts more than a grunt.
        let dominance = (f64::from(act.founder_frames) - f64::from(act.remote_frames))
            / f64::from(act.frames);
        let weight = (t_end - t_start).max(0.1);
        let score = {
            let entry = self.scores.entry(label.to_string()).or_default();
            *entry += dominance * weight;
            *entry
        };
        tracing::debug!(
            event = "seat.evidence",
            label,
            t_start,
            t_end,
            founder_frames = act.founder_frames,
            remote_frames = act.remote_frames,
            frames = act.frames,
            mic_sum = act.mic_sum,
            sys_sum = act.sys_sum,
            dominance,
            score,
            pinned = self.pinned.as_deref().unwrap_or("-"),
            "seat evidence"
        );

        let best = self
            .scores
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(l, s)| (l.clone(), *s));
        let Some((best_label, best_score)) = best else {
            return;
        };
        match &self.pinned {
            None => {
                if best_score >= PIN_THRESHOLD {
                    self.pinned = Some(best_label);
                    self.pinned_at = Some(t_end);
                }
            }
            Some(current) => {
                let current_score = self.scores.get(current).copied().unwrap_or(0.0);
                if best_label != *current && best_score > current_score + REPIN_MARGIN {
                    tracing::warn!(
                        from = %current,
                        to = %best_label,
                        "seat pin moved — sustained contrary mic evidence"
                    );
                    self.pinned = Some(best_label);
                }
            }
        }
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned.is_some()
    }

    pub fn pinned_at_secs(&self) -> Option<f64> {
        self.pinned_at
    }

    /// Distinct labels seen (telemetry: remote_speaker_count is this minus
    /// the pinned one).
    pub fn labels_seen(&self) -> usize {
        match self.mode {
            PinMode::MicEvidence => self.scores.len(),
            PinMode::FirstSpeaker => usize::from(self.first_label.is_some()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring_with(pattern: &[(f64, f32, f32)]) -> EvidenceRing {
        let mut ring = EvidenceRing::default();
        for &(t, mic, sys) in pattern {
            ring.push(EvidenceSample {
                t,
                mic_rms: mic,
                sys_rms: sys,
            });
        }
        ring
    }

    /// 100ms samples over [t0, t1) with constant levels.
    fn span(t0: f64, t1: f64, mic: f32, sys: f32) -> Vec<(f64, f32, f32)> {
        let mut out = Vec::new();
        let mut t = t0;
        while t < t1 {
            out.push((t, mic, sys));
            t += 0.1;
        }
        out
    }

    #[test]
    fn headphones_founder_pins_even_speaking_second() {
        // Prospect speaks first (system-only energy), founder replies
        // (mic-only). The old first-speaker heuristic would seat-invert this.
        let mut pattern = span(0.0, 5.0, 0.0, 0.5);
        pattern.extend(span(5.0, 10.0, 0.5, 0.0));
        let ring = ring_with(&pattern);

        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 5.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S2", 5.0, 10.0, &ring), SpeakerId::Founder);
        assert!(pinner.is_pinned());
        // And the pin holds on the next exchange.
        assert_eq!(pinner.assign("S1", 0.0, 5.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S2", 5.0, 10.0, &ring), SpeakerId::Founder);
    }

    #[test]
    fn speaker_echo_does_not_steal_the_pin() {
        // Laptop speakers: remote speech raises mic RMS (echo) but system RMS
        // is higher in the same windows; founder speech is mic-high/sys-low.
        let mut pattern = span(0.0, 6.0, 0.3, 0.6); // remote, with echo bleed
        pattern.extend(span(6.0, 12.0, 0.5, 0.02)); // founder (loopback quiet)
        let ring = ring_with(&pattern);

        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 6.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S2", 6.0, 12.0, &ring), SpeakerId::Founder);
    }

    #[test]
    fn three_remote_speakers_all_map_to_prospect() {
        let mut pattern = span(0.0, 4.0, 0.5, 0.02); // founder speaks first
        pattern.extend(span(4.0, 8.0, 0.0, 0.5)); // remote A
        pattern.extend(span(8.0, 12.0, 0.0, 0.4)); // remote B
        pattern.extend(span(12.0, 16.0, 0.0, 0.6)); // remote C
        let ring = ring_with(&pattern);

        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        // Founder-first is deferred: the loopback hasn't proven alive yet,
        // so this span can't pin (a dead tap would look identical).
        assert_eq!(pinner.assign("S1", 0.0, 4.0, &ring), SpeakerId::Prospect);
        assert!(!pinner.is_pinned());
        assert_eq!(pinner.assign("S2", 4.0, 8.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S3", 8.0, 12.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S4", 12.0, 16.0, &ring), SpeakerId::Prospect);
        // Loopback is now proven alive; the founder's next turn pins.
        assert_eq!(pinner.assign("S1", 0.0, 4.0, &ring), SpeakerId::Founder);
        assert_eq!(pinner.labels_seen(), 4);
    }

    #[test]
    fn cold_start_maps_to_prospect_until_pin() {
        // A short founder grunt isn't enough evidence to pin — stays
        // Prospect until the threshold accumulates.
        let ring = ring_with(&span(0.0, 0.5, 0.5, 0.0));
        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 0.5, &ring), SpeakerId::Prospect);
        assert!(!pinner.is_pinned());
    }

    #[test]
    fn missing_evidence_is_ignored() {
        let ring = EvidenceRing::default();
        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 5.0, &ring), SpeakerId::Prospect);
        assert!(!pinner.is_pinned());
    }

    #[test]
    fn first_speaker_mode_matches_legacy_behavior() {
        let ring = EvidenceRing::default();
        let mut pinner = SeatPinner::new(PinMode::FirstSpeaker);
        assert_eq!(pinner.assign("S1", 0.0, 2.0, &ring), SpeakerId::Founder);
        assert_eq!(pinner.assign("S2", 2.0, 4.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S1", 4.0, 6.0, &ring), SpeakerId::Founder);
    }

    #[test]
    fn loud_echo_cannot_pin_a_remote_label() {
        // The 2026-07-15 dogfood failure: the mic's room pickup of the
        // laptop speakers was LOUDER than the loopback's digital level, so
        // an amplitude comparison called remote speech mic-dominant and
        // pinned YOU onto a podcast voice within seconds. Activity-based
        // scoring must not: the loopback is active during every remote span,
        // however loud the echo.
        let mut pattern = span(0.0, 20.0, 0.6, 0.2); // remote; echo 3x louder than loopback
        pattern.extend(span(20.0, 24.0, 0.5, 0.01)); // founder, video paused
        let ring = ring_with(&pattern);

        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 20.0, &ring), SpeakerId::Prospect);
        assert!(!pinner.is_pinned(), "remote label must never pin");
        assert_eq!(pinner.assign("S2", 20.0, 24.0, &ring), SpeakerId::Founder);
    }

    #[test]
    fn overlap_speech_is_ambiguous_not_founder() {
        // Founder talking OVER the remote party: loopback is active, so the
        // span teaches nothing (counts remote) — the pin must wait for a
        // clean founder span rather than guess.
        let ring = ring_with(&span(0.0, 10.0, 0.7, 0.5));
        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 10.0, &ring), SpeakerId::Prospect);
        assert!(!pinner.is_pinned());
    }

    #[test]
    fn repin_requires_sustained_margin() {
        // Founder pins after the loopback proves alive; a single ambiguous
        // echo-ish span must NOT steal the pin.
        let mut pattern = span(0.0, 5.0, 0.0, 0.5); // remote first (loopback alive)
        pattern.extend(span(5.0, 10.0, 0.5, 0.0)); // founder
        pattern.extend(span(10.0, 11.0, 0.4, 0.3)); // ambiguous echo-ish span
        let ring = ring_with(&pattern);

        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S9", 0.0, 5.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S1", 5.0, 10.0, &ring), SpeakerId::Founder);
        assert_eq!(pinner.assign("S2", 10.0, 11.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S1", 5.0, 10.0, &ring), SpeakerId::Founder);
    }
}

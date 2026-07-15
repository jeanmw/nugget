//! Non-biometric YOU-pinning for diarized mono transcription.
//!
//! The diarizer returns anonymous labels (S1, S2, …). This module decides
//! which label is the founder by correlating each label's speech spans with
//! mic-channel energy: we hold mic and system audio separately *before* the
//! mono mix, so windows where the mic dominates are windows where the local
//! user was speaking. Echo doesn't break this — echoed remote speech raises
//! mic RMS but raises system RMS in the same windows, so the *difference*
//! stays negative. See docs/superpowers/specs/
//! 2026-07-14-diarization-speechmatics-design.md §3.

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

    /// Sum mic/system energy over a time span. Returns None when no samples
    /// overlap the span (evidence already evicted, or clock mismatch).
    fn integrate(&self, t_start: f64, t_end: f64) -> Option<(f32, f32)> {
        let mut mic = 0.0f32;
        let mut sys = 0.0f32;
        let mut n = 0u32;
        for s in &self.samples {
            if s.t >= t_start && s.t <= t_end {
                mic += s.mic_rms;
                sys += s.sys_rms;
                n += 1;
            }
        }
        (n > 0).then_some((mic, sys))
    }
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
/// dominance-weighted seconds — roughly "3s of clearly mic-dominant
/// speech").
const PIN_THRESHOLD: f64 = 3.0;
/// A challenger label must beat the pinned label's score by this much to
/// steal the pin. Label flips mid-call are worse than a slow first pin.
const REPIN_MARGIN: f64 = 10.0;
/// Ignore spans where both channels are essentially silent.
const ENERGY_FLOOR: f32 = 1e-4;

/// Decides which diarizer label is the founder.
pub struct SeatPinner {
    mode: PinMode,
    scores: HashMap<String, f64>,
    pinned: Option<String>,
    first_label: Option<String>,
    /// Stream time when the pin landed (telemetry: seat_pin_seconds).
    pinned_at: Option<f64>,
}

impl SeatPinner {
    pub fn new(mode: PinMode) -> Self {
        Self {
            mode,
            scores: HashMap::new(),
            pinned: None,
            first_label: None,
            pinned_at: None,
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
        let Some((mic, sys)) = evidence.integrate(t_start, t_end) else {
            return;
        };
        if mic + sys < ENERGY_FLOOR {
            return;
        }
        // Dominance in [-1, 1]: +1 = pure mic (local voice), -1 = pure
        // system (remote voice). Weight by span length so one long turn
        // counts more than a grunt.
        let dominance = f64::from((mic - sys) / (mic + sys));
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
            mic,
            sys,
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
        pattern.extend(span(6.0, 12.0, 0.5, 0.05)); // founder
        let ring = ring_with(&pattern);

        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 6.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S2", 6.0, 12.0, &ring), SpeakerId::Founder);
    }

    #[test]
    fn three_remote_speakers_all_map_to_prospect() {
        let mut pattern = span(0.0, 4.0, 0.5, 0.05); // founder
        pattern.extend(span(4.0, 8.0, 0.0, 0.5)); // remote A
        pattern.extend(span(8.0, 12.0, 0.0, 0.4)); // remote B
        pattern.extend(span(12.0, 16.0, 0.0, 0.6)); // remote C
        let ring = ring_with(&pattern);

        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 4.0, &ring), SpeakerId::Founder);
        assert_eq!(pinner.assign("S2", 4.0, 8.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S3", 8.0, 12.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S4", 12.0, 16.0, &ring), SpeakerId::Prospect);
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
    fn repin_requires_sustained_margin() {
        // Founder pins first; a single ambiguous remote span must NOT steal
        // the pin.
        let mut pattern = span(0.0, 5.0, 0.5, 0.0); // founder
        pattern.extend(span(5.0, 6.0, 0.4, 0.3)); // ambiguous echo-ish span
        let ring = ring_with(&pattern);

        let mut pinner = SeatPinner::new(PinMode::MicEvidence);
        assert_eq!(pinner.assign("S1", 0.0, 5.0, &ring), SpeakerId::Founder);
        assert_eq!(pinner.assign("S2", 5.0, 6.0, &ring), SpeakerId::Prospect);
        assert_eq!(pinner.assign("S1", 0.0, 5.0, &ring), SpeakerId::Founder);
    }
}

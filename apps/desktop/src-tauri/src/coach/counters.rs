//! Per-session coach suppression-drop counters.
//!
//! The coach pipeline silently drops items at several points — the
//! cross-stream [`crate::coach::gate::SurfaceGate`] (nudge + guidance
//! forwarders in `commands.rs`), the coach loop's same-rule debounce, and
//! the General dwell backstop. Each drop was previously a tracing line
//! only, so the DB couldn't distinguish "coach quiet" from "coach gated".
//! One `CoachDropCounters` is created per session, Arc-shared into the
//! coach tasks alongside the `SurfaceGate`, snapshotted at session stop
//! into `sessions.coach_drop_counts_json` and the `session_ended`
//! telemetry counts. Counts only — never item content.

use serde::Serialize;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Debug, Default)]
pub struct CoachDropCounters {
    /// Nudges dropped by the surface gate (cadence) in a nudge forwarder.
    pub gate_nudge: AtomicU32,
    /// Guidance cards dropped by the surface gate in the guidance forwarder.
    pub gate_guidance: AtomicU32,
    /// Nudges dropped by the gate's cross-surface content memory
    /// (near-verbatim repeat of a recently surfaced item).
    pub similar_nudge: AtomicU32,
    /// Guidance cards dropped by the gate's content memory.
    pub similar_guidance: AtomicU32,
    /// Nudges dropped by the coach loop's debounce (same normalized rule
    /// OR near-verbatim same advice within the window).
    pub debounce: AtomicU32,
    /// Nudges dropped by the General dwell backstop (premature question age).
    pub dwell: AtomicU32,
    /// Founder-behavior nudges dropped because the founder was answering
    /// a direct counterpart question (answer-grace window).
    pub answer_grace: AtomicU32,
    /// Held probe nudges dropped at maturation (founder already probing,
    /// or superseded by a newer probe).
    pub probe_settle: AtomicU32,
    /// Nudges dropped by exclusion enforcement / evidence hygiene
    /// (permission slips, honest negatives, recaps, leaked internals,
    /// unverifiable evidence quotes).
    pub exclusion: AtomicU32,
    /// Commit-family items dropped because a concrete next step was
    /// already secured this call (nudges + booking-shaped cards).
    pub secured: AtomicU32,
    /// Items masked during Demo/WindDown phases (nudges + cards).
    pub phase_mask: AtomicU32,
    /// Nudges dropped by the gate's anchor memory (the moment already
    /// surfaced an item on either stream — Track B first-wins).
    pub anchor_nudge: AtomicU32,
    /// Guidance cards dropped by the gate's anchor memory.
    pub anchor_guidance: AtomicU32,
    /// Guidance cards dropped by the guidance loop's offer-time debounce
    /// (persistent re-emitted intent — same kind on the same moment, or
    /// near-verbatim same advice).
    pub debounce_guidance: AtomicU32,
    /// Guidance cards deferred to post-call advice by GENRE (Pass-2.3):
    /// `anticipate` cards in builtin modes are reflective coaching, not
    /// live interventions. Distinct from `phase_mask` (Demo/WindDown) so
    /// the metric doesn't conflate the two — genre is the dominant defer
    /// reason in a Q&A-heavy pitch.
    pub genre_guidance: AtomicU32,
}

impl CoachDropCounters {
    pub fn snapshot(&self) -> CoachDropSnapshot {
        CoachDropSnapshot {
            gate_nudge: self.gate_nudge.load(Ordering::Relaxed),
            gate_guidance: self.gate_guidance.load(Ordering::Relaxed),
            similar_nudge: self.similar_nudge.load(Ordering::Relaxed),
            similar_guidance: self.similar_guidance.load(Ordering::Relaxed),
            debounce: self.debounce.load(Ordering::Relaxed),
            dwell: self.dwell.load(Ordering::Relaxed),
            answer_grace: self.answer_grace.load(Ordering::Relaxed),
            probe_settle: self.probe_settle.load(Ordering::Relaxed),
            exclusion: self.exclusion.load(Ordering::Relaxed),
            secured: self.secured.load(Ordering::Relaxed),
            phase_mask: self.phase_mask.load(Ordering::Relaxed),
            anchor_nudge: self.anchor_nudge.load(Ordering::Relaxed),
            anchor_guidance: self.anchor_guidance.load(Ordering::Relaxed),
            debounce_guidance: self.debounce_guidance.load(Ordering::Relaxed),
            genre_guidance: self.genre_guidance.load(Ordering::Relaxed),
        }
    }
}

/// Plain-number snapshot taken at session stop, serialized onto the
/// session row and mirrored into `session_ended` telemetry attrs.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct CoachDropSnapshot {
    pub gate_nudge: u32,
    pub gate_guidance: u32,
    pub similar_nudge: u32,
    pub similar_guidance: u32,
    pub debounce: u32,
    pub dwell: u32,
    pub answer_grace: u32,
    pub probe_settle: u32,
    pub exclusion: u32,
    pub secured: u32,
    pub phase_mask: u32,
    pub anchor_nudge: u32,
    pub anchor_guidance: u32,
    pub debounce_guidance: u32,
    pub genre_guidance: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_reflects_increments_and_serializes_flat() {
        let c = CoachDropCounters::default();
        c.gate_nudge.fetch_add(2, Ordering::Relaxed);
        c.gate_guidance.fetch_add(1, Ordering::Relaxed);
        c.similar_nudge.fetch_add(4, Ordering::Relaxed);
        c.debounce.fetch_add(3, Ordering::Relaxed);

        let snap = c.snapshot();
        assert_eq!(snap.gate_nudge, 2);
        assert_eq!(snap.gate_guidance, 1);
        assert_eq!(snap.similar_nudge, 4);
        assert_eq!(snap.similar_guidance, 0);
        assert_eq!(snap.debounce, 3);
        assert_eq!(snap.dwell, 0);
        assert_eq!(snap.answer_grace, 0);
        assert_eq!(snap.probe_settle, 0);

        let json = serde_json::to_string(&snap).expect("serialize snapshot");
        assert_eq!(
            json,
            "{\"gate_nudge\":2,\"gate_guidance\":1,\"similar_nudge\":4,\"similar_guidance\":0,\"debounce\":3,\"dwell\":0,\"answer_grace\":0,\"probe_settle\":0,\"exclusion\":0,\"secured\":0,\"phase_mask\":0,\"anchor_nudge\":0,\"anchor_guidance\":0,\"debounce_guidance\":0,\"genre_guidance\":0}"
        );
    }
}

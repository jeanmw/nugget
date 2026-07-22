//! Cross-stream surface gate.
//!
//! The live coach runs two independent loops — fast Haiku nudges
//! ([`crate::coach::coach_loop`]) and slower Sonnet guidance cards
//! ([`crate::coach::guidance`]) — that each emit on their own tick. Without
//! coordination they flood the founder: the guidance loop alone has produced
//! 12–15 cards in five minutes. This gate sits on the shared egress (the emit
//! loops in `commands.rs`) and rations how often *any* item reaches the
//! founder.
//!
//! The floor is tiered by SOURCE TRUST, not by the high/normal label, because
//! inflation lives in only one stream. A critical coach nudge is already
//! capped upstream by the 90s per-rule debounce (~1/min in practice), so it
//! gets a short floor and can never be starved by a marginal item that just
//! surfaced. A `high` guidance card is a self-assessed label from the chatty
//! guidance model — the actual inflation surface — so it clears the full
//! floor. Everything else waits the longer per-mode interval.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::coach::suppress::{text_similarity, CONTENT_SIM_THRESHOLD};

/// Which rate-limit tier an item falls into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceTier {
    /// Coach nudge with `severity == "critical"`.
    CriticalNudge,
    /// Guidance card with `priority == "high"`.
    HighGuidance,
    /// Suggestion nudge or normal-priority guidance card.
    Normal,
}

/// Why an item was (not) admitted — forwarders count drops by reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateVerdict {
    Admitted,
    /// Inside the tier's cadence floor.
    Cadence,
    /// Near-verbatim similar to something that surfaced recently, on
    /// EITHER stream (nudge ↔ card) — the cross-surface redundancy class.
    Similar,
}

/// Content-memory shape: how many recently-surfaced item texts the gate
/// remembers, and for how long. Short-windowed and near-verbatim-only by
/// design — generic good advice ("Ask when that last happened")
/// legitimately recurs on new topics later in a call. The window sits
/// deliberately UNDER the deterministic timers' 300s min re-fire gap
/// (`coach::timers`), so a legitimate constant-text PACE-01 re-fire can
/// never race the memory expiry.
const CONTENT_MEMORY_ITEMS: usize = 10;
const CONTENT_MEMORY_WINDOW: Duration = Duration::from_secs(240);

/// Per-mode floors. Hardcoded aggressive Phase-1 values; Phase 3 will derive
/// these from the persisted nudge-volume level instead.
#[derive(Debug, Clone, Copy)]
pub struct GateConfig {
    critical_floor: Duration,
    high_floor: Duration,
    normal_interval: Duration,
}

impl GateConfig {
    /// Resolve floors from the wire mode string ("discovery" | "sales" |
    /// "fundraising" | "general" | "custom:<id>"). Fundraising is tightest —
    /// a wrong nudge mid-pitch costs the most.
    pub fn for_mode(mode_wire: &str) -> Self {
        if mode_wire == "fundraising" {
            Self {
                critical_floor: Duration::from_secs(5),
                high_floor: Duration::from_secs(20),
                normal_interval: Duration::from_secs(150),
            }
        } else if mode_wire == "general" {
            // General's quietness is enforced at the SOURCE (fire-once
            // episodes in coach::general, a two-rule high-selectivity LLM
            // prompt) — so the gate is only an anti-burst backstop. A long
            // normal interval here would permanently DROP one-shot observer
            // nudges: everything General emits is severity "info" (Normal
            // tier), and GEN-05 → GEN-06 legitimately land ~30s apart at
            // the close. The critical/high tiers are dead for this mode
            // (no critical nudges, no guidance stream) but kept for
            // struct uniformity.
            Self {
                critical_floor: Duration::from_secs(4),
                high_floor: Duration::from_secs(13),
                normal_interval: Duration::from_secs(20),
            }
        } else {
            // discovery, sales, custom:<id>
            Self {
                critical_floor: Duration::from_secs(4),
                high_floor: Duration::from_secs(13),
                normal_interval: Duration::from_secs(75),
            }
        }
    }

    fn floor(&self, tier: SurfaceTier) -> Duration {
        match tier {
            SurfaceTier::CriticalNudge => self.critical_floor,
            SurfaceTier::HighGuidance => self.high_floor,
            SurfaceTier::Normal => self.normal_interval,
        }
    }
}

/// Shared (behind a `Mutex`) by the nudge and guidance emit loops so the
/// floor is enforced ACROSS streams, not per-stream.
pub struct SurfaceGate {
    config: GateConfig,
    last_surfaced: Option<Instant>,
    /// Texts of recently-admitted items (both streams) — the content
    /// memory that rejects near-verbatim repeats regardless of tier.
    recent_texts: VecDeque<(String, Instant)>,
}

impl SurfaceGate {
    pub fn new(config: GateConfig) -> Self {
        Self {
            config,
            last_surfaced: None,
            recent_texts: VecDeque::new(),
        }
    }

    /// Swap the per-mode floors mid-session (live coach auto-selection).
    /// The gate Arc is shared with the session-level nudge/guidance
    /// forwarders, so a coach swap must mutate the config IN PLACE — a
    /// second gate would split-brain admission. `last_surfaced` (and the
    /// content memory) are deliberately preserved so the anti-burst floor
    /// spans the swap boundary: a freshly swapped-in coach can't fire on
    /// top of a nudge that just surfaced, nor re-state it.
    pub fn set_config(&mut self, config: GateConfig) {
        self.config = config;
    }

    fn is_similar_to_recent(&self, text: &str, now: Instant) -> bool {
        !text.trim().is_empty()
            && self
                .recent_texts
                .iter()
                .filter(|(_, at)| now.saturating_duration_since(*at) < CONTENT_MEMORY_WINDOW)
                .any(|(t, _)| text_similarity(t, text) >= CONTENT_SIM_THRESHOLD)
    }

    /// Whether an item of `tier` with body `text` may surface at `now`.
    /// On allow, records `now` as the new last-surfaced time and `text`
    /// in the content memory. The clock is passed in so the policy is
    /// unit-testable. A surfaced item of any tier resets the shared
    /// clock, so a marginal item that just went out delays the next
    /// *normal* item — but a critical nudge only ever waits the short
    /// critical floor. Content similarity outranks tier: a repeat is a
    /// repeat even when the cadence floor is clear.
    pub fn admit_at(&mut self, tier: SurfaceTier, text: &str, now: Instant) -> GateVerdict {
        if self.is_similar_to_recent(text, now) {
            return GateVerdict::Similar;
        }
        if !self.would_admit(tier, now) {
            return GateVerdict::Cadence;
        }
        self.last_surfaced = Some(now);
        // Empty text = the caller opted this item out of the content
        // memory (deterministic sources); don't burn a memory slot on it.
        if !text.trim().is_empty() {
            self.recent_texts.push_back((text.to_string(), now));
            while self.recent_texts.len() > CONTENT_MEMORY_ITEMS {
                self.recent_texts.pop_front();
            }
        }
        GateVerdict::Admitted
    }

    /// Non-mutating peek: whether an item of `tier` WOULD be admitted at
    /// `now`, without recording a surface. The General observer checks this
    /// before consuming a one-shot episode (GEN-05/06 fire once per call) so
    /// it can defer to its next tick instead of emitting into a drop — the
    /// forwarder's `admit_at` stays the single authoritative admission.
    pub fn would_admit(&self, tier: SurfaceTier, now: Instant) -> bool {
        match self.last_surfaced {
            None => true,
            Some(prev) => now.saturating_duration_since(prev) >= self.config.floor(tier),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discovery() -> GateConfig {
        GateConfig::for_mode("discovery") // 4 / 13 / 75
    }

    /// Admission helper: distinct texts per call so the content memory
    /// never interferes with cadence-focused tests.
    fn admit(g: &mut SurfaceGate, tier: SurfaceTier, text: &str, at: Instant) -> bool {
        g.admit_at(tier, text, at) == GateVerdict::Admitted
    }

    #[test]
    fn first_item_is_always_admitted() {
        let mut g = SurfaceGate::new(discovery());
        assert!(admit(&mut g, SurfaceTier::Normal, "ask about the budget", Instant::now()));
    }

    #[test]
    fn critical_clears_short_floor_even_right_after_a_normal_item() {
        // The key guarantee: a marginal normal item that just surfaced must
        // NOT make a closing-moment critical nudge wait out the 75s interval.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "ask about the budget", t0));
        assert!(admit(
            &mut g,
            SurfaceTier::CriticalNudge,
            "pin a date before you hang up",
            t0 + Duration::from_secs(4)
        ));
    }

    #[test]
    fn second_high_guidance_within_floor_is_blocked() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::HighGuidance, "who owns the budget", t0));
        assert_eq!(
            g.admit_at(
                SurfaceTier::HighGuidance,
                "what broke last week",
                t0 + Duration::from_secs(5)
            ),
            GateVerdict::Cadence
        );
        assert!(admit(
            &mut g,
            SurfaceTier::HighGuidance,
            "what broke last week",
            t0 + Duration::from_secs(13)
        ));
    }

    #[test]
    fn normal_waits_the_long_interval() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "ask about the budget", t0));
        assert_eq!(
            g.admit_at(
                SurfaceTier::Normal,
                "what broke last week",
                t0 + Duration::from_secs(40)
            ),
            GateVerdict::Cadence
        );
        assert!(admit(
            &mut g,
            SurfaceTier::Normal,
            "what broke last week",
            t0 + Duration::from_secs(75)
        ));
    }

    #[test]
    fn fundraising_is_tighter_than_discovery() {
        let f = GateConfig::for_mode("fundraising");
        let d = GateConfig::for_mode("discovery");
        assert!(f.normal_interval > d.normal_interval);
        assert!(f.high_floor > d.high_floor);
    }

    #[test]
    fn set_config_swaps_floors_but_preserves_last_surfaced() {
        // A General session (20s normal interval) swaps to discovery (75s)
        // mid-call: the new floors apply immediately AND the pre-swap
        // surface still anchors the clock, so the swapped-in coach can't
        // burst on top of a just-emitted nudge.
        let mut g = SurfaceGate::new(GateConfig::for_mode("general"));
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "ask about the budget", t0));

        g.set_config(GateConfig::for_mode("discovery"));
        assert!(
            !g.would_admit(SurfaceTier::Normal, t0 + Duration::from_secs(25)),
            "25s clears General's 20s interval but not discovery's 75s — new floors govern"
        );
        assert!(admit(
            &mut g,
            SurfaceTier::Normal,
            "what broke last week",
            t0 + Duration::from_secs(75)
        ));
    }

    #[test]
    fn would_admit_peeks_without_recording() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(g.would_admit(SurfaceTier::Normal, t0));
        // Peeking never resets the clock — a subsequent admit still counts
        // as the first surfaced item.
        assert!(g.would_admit(SurfaceTier::Normal, t0));
        assert!(admit(&mut g, SurfaceTier::Normal, "ask about the budget", t0));
        // Inside the floor the peek says no; at the floor it says yes, and
        // saying yes still didn't record anything.
        assert!(!g.would_admit(SurfaceTier::Normal, t0 + Duration::from_secs(10)));
        assert!(g.would_admit(SurfaceTier::Normal, t0 + Duration::from_secs(75)));
        assert!(admit(
            &mut g,
            SurfaceTier::Normal,
            "what broke last week",
            t0 + Duration::from_secs(75)
        ));
    }

    #[test]
    fn general_config_is_a_permissive_backstop() {
        // Quietness lives at the source for General; the gate must not
        // starve the close-of-call sequence (GEN-05 then GEN-06 ~30s later,
        // both Normal tier).
        let mut g = SurfaceGate::new(GateConfig::for_mode("general"));
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "sounds like wrapping up", t0));
        assert_eq!(
            g.admit_at(
                SurfaceTier::Normal,
                "before you wrap: pricing is open",
                t0 + Duration::from_secs(5)
            ),
            GateVerdict::Cadence,
            "anti-burst floor still applies"
        );
        assert!(
            admit(
                &mut g,
                SurfaceTier::Normal,
                "before you wrap: pricing is open",
                t0 + Duration::from_secs(30)
            ),
            "a 30s-later wrap nudge must clear the gate"
        );
    }

    // ── Content memory ──

    #[test]
    fn near_verbatim_repeat_is_rejected_regardless_of_tier_and_floor() {
        // The cross-surface redundancy class: a card re-stating a nudge
        // (or vice versa) minutes later must not surface, even though the
        // cadence floor has long since cleared.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "Ask when that last happened", t0));
        assert_eq!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "Ask when that last happened.",
                t0 + Duration::from_secs(120)
            ),
            GateVerdict::Similar,
            "same advice at a louder tier is still a repeat"
        );
        // Different advice at the same moment is fine.
        assert!(admit(
            &mut g,
            SurfaceTier::CriticalNudge,
            "Pin down who owns the budget",
            t0 + Duration::from_secs(120)
        ));
    }

    #[test]
    fn content_memory_expires_after_the_window() {
        // Generic good advice legitimately recurs on a NEW topic later in
        // the call — the memory is short-windowed by design.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "Ask when that last happened", t0));
        assert!(admit(
            &mut g,
            SurfaceTier::Normal,
            "Ask when that last happened",
            t0 + CONTENT_MEMORY_WINDOW + Duration::from_secs(1)
        ));
    }

    #[test]
    fn rejected_similar_item_is_not_recorded() {
        // A Similar rejection must not refresh the memory window or reset
        // the cadence clock — only ADMITTED items are state.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "Ask when that last happened", t0));
        let mid = t0 + Duration::from_secs(200);
        assert_eq!(
            g.admit_at(SurfaceTier::Normal, "Ask when that last happened", mid),
            GateVerdict::Similar
        );
        // Past the window from the ORIGINAL admit, the advice may recur —
        // the rejected attempt at t+200 must not have extended the window.
        assert!(admit(
            &mut g,
            SurfaceTier::Normal,
            "Ask when that last happened",
            t0 + CONTENT_MEMORY_WINDOW + Duration::from_secs(1)
        ));
    }

    #[test]
    fn empty_text_never_trips_the_content_memory() {
        // Some deterministic emissions carry sparse text in tests; an
        // empty string must neither match nor poison the memory.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "", t0));
        assert!(admit(&mut g, SurfaceTier::CriticalNudge, "", t0 + Duration::from_secs(4)));
    }

    #[test]
    fn cadence_rejection_never_records_and_similar_outranks_cadence() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "Ask when that last happened", t0));
        // Distinct text inside the floor: Cadence, and NOT recorded — a
        // never-surfaced text must not poison the memory.
        assert_eq!(
            g.admit_at(SurfaceTier::Normal, "Pin down the budget owner", t0 + Duration::from_secs(10)),
            GateVerdict::Cadence
        );
        assert!(
            admit(&mut g, SurfaceTier::Normal, "Pin down the budget owner", t0 + Duration::from_secs(75)),
            "the cadence-dropped text was never surfaced, so it must not read as a repeat"
        );
        // Similar + inside the floor reports Similar (the more actionable
        // reason for over-suppression debugging).
        assert_eq!(
            g.admit_at(
                SurfaceTier::Normal,
                "Pin down the budget owner",
                t0 + Duration::from_secs(80)
            ),
            GateVerdict::Similar
        );
    }

    #[test]
    fn memory_caps_item_count() {
        let topics = [
            "ask about the budget owner",
            "pin the rollout date down",
            "what broke last tuesday",
            "who signs the contract",
            "how long onboarding took",
            "what the workaround costs",
            "when the outage happened",
            "which vendor they replaced",
            "why the pilot stalled out",
            "where the data lives today",
            "book the follow-up meeting",
        ];
        let mut g = SurfaceGate::new(discovery());
        let mut t = Instant::now();
        for text in topics {
            assert!(admit(&mut g, SurfaceTier::CriticalNudge, text, t), "{text}");
            t += Duration::from_secs(5);
        }
        assert!(g.recent_texts.len() <= CONTENT_MEMORY_ITEMS);
    }
}


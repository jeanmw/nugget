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

use std::time::{Duration, Instant};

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
}

impl SurfaceGate {
    pub fn new(config: GateConfig) -> Self {
        Self {
            config,
            last_surfaced: None,
        }
    }

    /// Swap the per-mode floors mid-session (live coach auto-selection).
    /// The gate Arc is shared with the session-level nudge/guidance
    /// forwarders, so a coach swap must mutate the config IN PLACE — a
    /// second gate would split-brain admission. `last_surfaced` is
    /// deliberately preserved so the anti-burst floor spans the swap
    /// boundary: a freshly swapped-in coach can't fire on top of a nudge
    /// that just surfaced.
    pub fn set_config(&mut self, config: GateConfig) {
        self.config = config;
    }

    /// Whether an item of `tier` may surface at `now`. On allow, records `now`
    /// as the new last-surfaced time. The clock is passed in so the policy is
    /// unit-testable. A surfaced item of any tier resets the shared clock, so
    /// a marginal item that just went out delays the next *normal* item — but
    /// a critical nudge only ever waits the short critical floor.
    pub fn admit_at(&mut self, tier: SurfaceTier, now: Instant) -> bool {
        let ok = self.would_admit(tier, now);
        if ok {
            self.last_surfaced = Some(now);
        }
        ok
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

    #[test]
    fn first_item_is_always_admitted() {
        let mut g = SurfaceGate::new(discovery());
        assert!(g.admit_at(SurfaceTier::Normal, Instant::now()));
    }

    #[test]
    fn critical_clears_short_floor_even_right_after_a_normal_item() {
        // The key guarantee: a marginal normal item that just surfaced must
        // NOT make a closing-moment critical nudge wait out the 75s interval.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(g.admit_at(SurfaceTier::Normal, t0));
        assert!(g.admit_at(SurfaceTier::CriticalNudge, t0 + Duration::from_secs(4)));
    }

    #[test]
    fn second_high_guidance_within_floor_is_blocked() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(g.admit_at(SurfaceTier::HighGuidance, t0));
        assert!(!g.admit_at(SurfaceTier::HighGuidance, t0 + Duration::from_secs(5)));
        assert!(g.admit_at(SurfaceTier::HighGuidance, t0 + Duration::from_secs(13)));
    }

    #[test]
    fn normal_waits_the_long_interval() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(g.admit_at(SurfaceTier::Normal, t0));
        assert!(!g.admit_at(SurfaceTier::Normal, t0 + Duration::from_secs(40)));
        assert!(g.admit_at(SurfaceTier::Normal, t0 + Duration::from_secs(75)));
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
        assert!(g.admit_at(SurfaceTier::Normal, t0));

        g.set_config(GateConfig::for_mode("discovery"));
        assert!(
            !g.would_admit(SurfaceTier::Normal, t0 + Duration::from_secs(25)),
            "25s clears General's 20s interval but not discovery's 75s — new floors govern"
        );
        assert!(g.admit_at(SurfaceTier::Normal, t0 + Duration::from_secs(75)));
    }

    #[test]
    fn would_admit_peeks_without_recording() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(g.would_admit(SurfaceTier::Normal, t0));
        // Peeking never resets the clock — a subsequent admit still counts
        // as the first surfaced item.
        assert!(g.would_admit(SurfaceTier::Normal, t0));
        assert!(g.admit_at(SurfaceTier::Normal, t0));
        // Inside the floor the peek says no; at the floor it says yes, and
        // saying yes still didn't record anything.
        assert!(!g.would_admit(SurfaceTier::Normal, t0 + Duration::from_secs(10)));
        assert!(g.would_admit(SurfaceTier::Normal, t0 + Duration::from_secs(75)));
        assert!(g.admit_at(SurfaceTier::Normal, t0 + Duration::from_secs(75)));
    }

    #[test]
    fn general_config_is_a_permissive_backstop() {
        // Quietness lives at the source for General; the gate must not
        // starve the close-of-call sequence (GEN-05 then GEN-06 ~30s later,
        // both Normal tier).
        let mut g = SurfaceGate::new(GateConfig::for_mode("general"));
        let t0 = Instant::now();
        assert!(g.admit_at(SurfaceTier::Normal, t0));
        assert!(
            !g.admit_at(SurfaceTier::Normal, t0 + Duration::from_secs(5)),
            "anti-burst floor still applies"
        );
        assert!(
            g.admit_at(SurfaceTier::Normal, t0 + Duration::from_secs(30)),
            "a 30s-later wrap nudge must clear the gate"
        );
    }
}

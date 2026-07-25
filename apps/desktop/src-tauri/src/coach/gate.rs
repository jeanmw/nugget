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
    /// May surface. `demoted`: a critical admitted past its spent
    /// interrupt budget — it cleared the ambient (high) floor, not the
    /// critical one, and should RENDER ambient too: interrupt visuals are
    /// earned by rarity, so a queue-jumper that lost its budget slot
    /// keeps its standing but not its siren.
    Admitted { demoted: bool },
    /// Inside the tier's cadence floor.
    Cadence,
    /// Near-verbatim similar to something that surfaced recently, on
    /// EITHER stream (nudge ↔ card) — the cross-surface redundancy class.
    Similar,
    /// Anchored to the same transcript moment as a recently surfaced item
    /// on EITHER stream — one slot per moment, first arrival wins.
    SameAnchor,
}

/// Content-memory shape: how many recently-surfaced items the gate
/// remembers, and for how long. Short-windowed and near-verbatim-only by
/// design — generic good advice ("Ask when that last happened")
/// legitimately recurs on new topics later in a call. The window sits
/// deliberately UNDER the deterministic timers' 300s min re-fire gap
/// (`coach::timers`), so a legitimate constant-text PACE-01 re-fire can
/// never race the memory expiry.
const CONTENT_MEMORY_ITEMS: usize = 10;
const CONTENT_MEMORY_WINDOW: Duration = Duration::from_secs(240);

// One item per anchor moment (Phase 2 Track B). All 6 duplicate pairs in
// the 2026-07-22 dogfood shared an anchor moment while scoring only
// 0.25–0.71 text similarity (under the 0.8 memory threshold), and the
// non-duplicate pairs did NOT share anchors — the anchor separates what
// no lexical threshold can. An item is same-anchor when its transcript
// anchor lands within this window of an admitted item's, or its evidence
// quote token-overlaps one. First arrival wins (approved 2026-07-22);
// dropped items are logged in FULL at the forwarders so dogfood can
// adjudicate whether the loser was better-phrased before any
// displacement mechanism gets built.
pub(crate) const ANCHOR_SLOT_SECS: f64 = 20.0;
const ANCHOR_QUOTE_CONTAINMENT: f64 = 0.7;

// Rolling volume caps (Phase 1 item 7). The strategy's push target is a
// RATE — ~3–6 items per 30 min sustained over the whole call — and the
// interrupt tier must stay rare enough to keep earning attention (~2 per
// 15 min). Both are rolling windows, never per-call budgets, so a 60-min
// call is coached in its second half exactly like its first. The total
// cap sits slightly above the target band as a backstop (the primary
// volume control is upstream precision); critical overflow DEMOTES to the
// HighGuidance floor rather than dropping — the item still matters, it
// just stops jumping the queue once interrupts are frequent enough to
// stop reading as interrupts. High, NOT Normal: demoting below the
// self-assessed high-card tier inverted priority in the 2026-07-22
// dogfood (spent budget made criticals wait the 75–150s normal interval
// while chatty-model high cards cleared at 13–20s — killed F-03a at the
// fundraising close and PR-02 in a card-first race in the press call).
// An upstream-trusted critical must never queue behind the one stream
// whose labels are known to inflate.
const CRITICAL_CAP: usize = 2;
const CRITICAL_CAP_WINDOW: Duration = Duration::from_secs(900);
const TOTAL_CAP: usize = 8;
const TOTAL_CAP_WINDOW: Duration = Duration::from_secs(1800);

// One conversion ask per closing moment, across streams. The 2026-07-23
// discovery close surfaced a "Lock it in" nudge and then a "book that
// right now" guidance card 27s later on a DIFFERENT anchor (the founder's
// own follow-up line) — same intent twice in half a minute, which no
// anchor or text-similarity memory can see. A commit-tier NUDGE is never
// blocked by this (the converter's fires and the coach's commit rule are
// the family's core, already capped upstream); only the lower-trust
// tiers wait. Deliberately under the converter's 120s re-fire gap so the
// legit "last call" is never eaten.
const CONVERSION_COOLDOWN: Duration = Duration::from_secs(90);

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

/// One remembered admission: the content memory (near-verbatim repeats)
/// and the anchor memory (one item per moment) share these entries.
struct Remembered {
    text: String,
    /// Transcript anchor of the admitted item; 0.0 = unanchored (never
    /// participates in same-anchor matching).
    t_anchor: f64,
    quote: String,
    at: Instant,
}

/// Shared (behind a `Mutex`) by the nudge and guidance emit loops so the
/// floor is enforced ACROSS streams, not per-stream.
pub struct SurfaceGate {
    config: GateConfig,
    last_surfaced: Option<Instant>,
    /// Recently-admitted items (both streams) — rejects near-verbatim
    /// repeats and same-anchor duplicates regardless of tier.
    recent_texts: VecDeque<Remembered>,
    /// Admission history for the rolling volume caps.
    admitted: VecDeque<(Instant, SurfaceTier)>,
    /// Newest admitted conversion-intent item (see `CONVERSION_COOLDOWN`).
    last_conversion_at: Option<Instant>,
}

impl SurfaceGate {
    pub fn new(config: GateConfig) -> Self {
        Self {
            config,
            last_surfaced: None,
            recent_texts: VecDeque::new(),
            admitted: VecDeque::new(),
            last_conversion_at: None,
        }
    }

    fn admitted_within(&self, window: Duration, now: Instant, tier: Option<SurfaceTier>) -> usize {
        self.admitted
            .iter()
            .filter(|(at, t)| {
                now.saturating_duration_since(*at) < window && tier.is_none_or(|want| *t == want)
            })
            .count()
    }

    /// The tier an item actually competes at: critical overflow demotes
    /// to HighGuidance once the interrupt budget for the window is spent
    /// (never below it — see the cap comment on the priority inversion).
    fn effective_tier(&self, tier: SurfaceTier, now: Instant) -> SurfaceTier {
        if tier == SurfaceTier::CriticalNudge
            && self.admitted_within(CRITICAL_CAP_WINDOW, now, Some(SurfaceTier::CriticalNudge))
                >= CRITICAL_CAP
        {
            SurfaceTier::HighGuidance
        } else {
            tier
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
                .filter(|r| now.saturating_duration_since(r.at) < CONTENT_MEMORY_WINDOW)
                .any(|r| text_similarity(&r.text, text) >= CONTENT_SIM_THRESHOLD)
    }

    /// One item per anchor moment: an incoming item collides with a
    /// remembered one when their transcript anchors sit within
    /// `ANCHOR_SLOT_SECS` (both anchored — 0.0 = unverified/unanchored,
    /// never participates), or their evidence quotes token-overlap
    /// (anchors can drift past the slot when one item is a late catch of
    /// the same utterance). The containment path needs the shorter quote
    /// to carry at least `CONTAINMENT_MIN_TOKENS` — a 3-token fragment
    /// ("we tried that") contains into half the transcript.
    fn is_same_anchor(&self, t_anchor: f64, quote: &str, now: Instant) -> bool {
        let q_tokens = crate::coach::suppress::token_set(quote);
        self.recent_texts
            .iter()
            .filter(|r| now.saturating_duration_since(r.at) < CONTENT_MEMORY_WINDOW)
            .any(|r| {
                let anchor_hit =
                    t_anchor > 0.0 && r.t_anchor > 0.0 && (t_anchor - r.t_anchor).abs() <= ANCHOR_SLOT_SECS;
                let quote_hit = {
                    let r_tokens = crate::coach::suppress::token_set(&r.quote);
                    let (small, large) = if q_tokens.len() <= r_tokens.len() {
                        (&q_tokens, &r_tokens)
                    } else {
                        (&r_tokens, &q_tokens)
                    };
                    small.len() >= crate::coach::suppress::CONTAINMENT_MIN_TOKENS
                        && crate::coach::suppress::set_containment(small, large)
                            >= ANCHOR_QUOTE_CONTAINMENT
                };
                anchor_hit || quote_hit
            })
    }

    /// Non-mutating collision peek for producers that spend real cost
    /// before their item reaches `admit_at` (the converter's phrasing
    /// call, the guidance loop's re-offers): whether this content would
    /// be rejected as a repeat (`Similar`) or an already-taken moment
    /// (`SameAnchor`). Unlike `would_admit`, this DOES consult the
    /// content/anchor memories — that's its whole purpose.
    pub fn would_collide(&self, text: &str, t_anchor: f64, quote: &str, now: Instant) -> bool {
        self.is_similar_to_recent(text, now) || self.is_same_anchor(t_anchor, quote, now)
    }

    /// Whether an item of `tier` with body `text`, anchored at transcript
    /// time `t_anchor` citing `quote`, may surface at `now`. On allow,
    /// records `now` as the new last-surfaced time and the item in the
    /// content/anchor memory. The clock is passed in so the policy is
    /// unit-testable. A surfaced item of any tier resets the shared
    /// clock, so a marginal item that just went out delays the next
    /// *normal* item — but a critical nudge only ever waits the short
    /// critical floor. Content similarity and anchor collisions outrank
    /// tier: a repeat is a repeat even when the cadence floor is clear.
    /// `source_rationed`: the item comes from a deterministic source that
    /// is already rationed at its origin (lexical count-updates, General
    /// observations) — it neither consumes nor is blocked by the rolling
    /// volume caps, only the cadence floors, and it skips the content and
    /// anchor memories both ways. Without this, a filler-word coach's
    /// count-updates would eat the whole 8/30min budget and freeze the
    /// semantic coach (and a General call could lose fire-once GEN-05/06
    /// to cap saturation at the close).
    pub fn admit_at(
        &mut self,
        tier: SurfaceTier,
        text: &str,
        t_anchor: f64,
        quote: &str,
        source_rationed: bool,
        now: Instant,
    ) -> GateVerdict {
        self.admit_at_inner(tier, text, t_anchor, quote, source_rationed, false, now)
    }

    /// Commit-family–aware admission. `commit_family`: the CALLER knows,
    /// from the item's TYPE, that this is a commitment-conversion ask —
    /// more reliable than its text. A commit-family NUDGE (nudge_type
    /// "commit": F-03b, S-09, the converter's CONVERT-01) carries no
    /// lexical booking cue in its body ("Say exactly what you'll send…")
    /// yet is the call's most valuable moment. Deriving conversion from
    /// text ALONE (the Pass-2.2 shape) dropped it at the TOTAL cap while
    /// the converter's own `would_admit_commit` peek said yes — peek and
    /// admit disagreed and the close starved (2026-07-24 fundraising
    /// dogfood). The hint is OR'd with the text derivation, so it only
    /// ever ADMITS more, never less; cards call the plain `admit_at`
    /// (their text carries the cue).
    pub fn admit_at_commit_aware(
        &mut self,
        tier: SurfaceTier,
        text: &str,
        t_anchor: f64,
        quote: &str,
        source_rationed: bool,
        commit_family: bool,
        now: Instant,
    ) -> GateVerdict {
        self.admit_at_inner(tier, text, t_anchor, quote, source_rationed, commit_family, now)
    }

    fn admit_at_inner(
        &mut self,
        tier: SurfaceTier,
        text: &str,
        t_anchor: f64,
        quote: &str,
        source_rationed: bool,
        commit_family: bool,
        now: Instant,
    ) -> GateVerdict {
        if self.is_similar_to_recent(text, now) {
            return GateVerdict::Similar;
        }
        if !source_rationed && self.is_same_anchor(t_anchor, quote, now) {
            return GateVerdict::SameAnchor;
        }
        // Conversion-intent cooldown: same-intent-different-anchor repeats
        // in a closing cluster. Commit-tier nudges pass (and re-arm it).
        let conversion =
            !source_rationed && (commit_family || crate::coach::phase::is_conversion_card(text));
        if conversion
            && tier != SurfaceTier::CriticalNudge
            && self
                .last_conversion_at
                .is_some_and(|at| now.saturating_duration_since(at) < CONVERSION_COOLDOWN)
        {
            return GateVerdict::Similar;
        }
        if !self.would_admit_inner(tier, !source_rationed, conversion, now) {
            return GateVerdict::Cadence;
        }
        if conversion {
            self.last_conversion_at = Some(now);
        }
        self.last_surfaced = Some(now);
        // Record the EFFECTIVE tier: a demoted critical surfaced at ambient
        // cadence, so it must not consume the interrupt budget (recording
        // the original tier would keep the budget pinned at the cap until
        // the window empties).
        let mut demoted = false;
        if !source_rationed {
            let effective = self.effective_tier(tier, now);
            demoted = effective != tier;
            self.admitted.push_back((now, effective));
        }
        while self
            .admitted
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= TOTAL_CAP_WINDOW)
        {
            self.admitted.pop_front();
        }
        // Empty text = the caller opted this item out of the content
        // memory (deterministic sources); don't burn a memory slot on it.
        if !text.trim().is_empty() {
            self.recent_texts.push_back(Remembered {
                text: text.to_string(),
                t_anchor,
                quote: quote.to_string(),
                at: now,
            });
            while self.recent_texts.len() > CONTENT_MEMORY_ITEMS {
                self.recent_texts.pop_front();
            }
        }
        GateVerdict::Admitted { demoted }
    }

    /// Non-mutating peek: whether an item of `tier` WOULD be admitted at
    /// `now`, without recording a surface. The General observer and the
    /// timer observer check this before consuming fire state so they can
    /// defer to their next tick instead of emitting into a drop — the
    /// forwarder's `admit_at` stays the single authoritative admission.
    /// Evaluates the SAME policy as `admit_at` minus the content and
    /// anchor memories (the peekers' items are deterministic and
    /// exempted there anyway).
    /// The General observer peeks with `capped=false` (its items are
    /// source-rationed); the timer observer peeks `capped=true` (PACE
    /// fires are push volume like any interrupt).
    pub fn would_admit(&self, tier: SurfaceTier, now: Instant) -> bool {
        self.would_admit_inner(tier, true, false, now)
    }

    pub fn would_admit_uncapped(&self, tier: SurfaceTier, now: Instant) -> bool {
        self.would_admit_inner(tier, false, false, now)
    }

    /// Peek for producers whose output is conversion-intent by
    /// construction (the commitment converter): shares the conversion
    /// criticals' TOTAL_CAP bypass below.
    pub fn would_admit_commit(&self, tier: SurfaceTier, now: Instant) -> bool {
        self.would_admit_inner(tier, true, true, now)
    }

    fn would_admit_inner(&self, tier: SurfaceTier, capped: bool, conversion: bool, now: Instant) -> bool {
        // CONVERSION-intent criticals bypass the TOTAL volume cap (they
        // remain bounded by the interrupt budget's demotion, the cadence
        // floors, the conversion cooldown, and the converter's own 2/call
        // cap): the Pass-2.2 sales dogfood burned all 8 rolling slots on
        // ramble coaching, then the cap starved the CLOSE — the S-09
        // commit nudge and the converter's gate peek both dropped at the
        // single most valuable moment of the call. Narrowed to the
        // conversion class deliberately: a blanket critical bypass would
        // let demoted (ambient-rendered) criticals refill the window
        // indefinitely and pin the cap shut against guidance.
        let bypass = conversion && tier == SurfaceTier::CriticalNudge;
        if capped && !bypass && self.admitted_within(TOTAL_CAP_WINDOW, now, None) >= TOTAL_CAP {
            return false;
        }
        let tier = if capped {
            self.effective_tier(tier, now)
        } else {
            tier
        };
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
        matches!(
            g.admit_at(tier, text, 0.0, "", false, at),
            GateVerdict::Admitted { .. }
        )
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
                0.0,
                "",
                false,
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
                0.0,
                "",
                false,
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
                0.0,
                "",
                false,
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
                0.0,
                "",
                false,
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
            g.admit_at(SurfaceTier::Normal, "Ask when that last happened", 0.0, "", false, mid),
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
            g.admit_at(SurfaceTier::Normal, "Pin down the budget owner", 0.0, "", false, t0 + Duration::from_secs(10)),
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
                0.0,
                "",
                false,
                t0 + Duration::from_secs(80)
            ),
            GateVerdict::Similar
        );
    }

    // ── Rolling volume caps ──

    #[test]
    fn third_critical_in_the_window_demotes_to_the_high_floor() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::CriticalNudge, "pin the date down now", t0));
        assert!(admit(
            &mut g,
            SurfaceTier::CriticalNudge,
            "they asked for a number",
            t0 + Duration::from_secs(60)
        ));
        // Interrupt budget (2/15min) spent: a third critical no longer
        // clears the 4s critical floor — it waits the 13s high floor.
        assert_eq!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "stop selling and ask them",
                0.0,
                "",
                false,
                t0 + Duration::from_secs(70)
            ),
            GateVerdict::Cadence,
            "demoted critical must wait the high floor"
        );
        // The demoted admit reports its demotion so the forwarder can
        // render it at ambient severity.
        assert_eq!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "stop selling and ask them",
                0.0,
                "",
                false,
                t0 + Duration::from_secs(74)
            ),
            GateVerdict::Admitted { demoted: true }
        );
        // Past the 15-min window the interrupt budget refills — and a
        // budget-clear critical is NOT demoted.
        assert_eq!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "circle back to their churn worry",
                0.0,
                "",
                false,
                t0 + Duration::from_secs(1000)
            ),
            GateVerdict::Admitted { demoted: false }
        );
    }

    #[test]
    fn demoted_critical_never_waits_longer_than_a_high_card() {
        // The 2026-07-22 priority inversion: with the interrupt budget
        // spent, criticals used to demote to the NORMAL floor (150s in
        // fundraising) while self-labeled high cards cleared at 20s — a
        // chatty-model card could surface at the exact moment a demoted
        // critical was dropped (killed F-03a at the fundraising close).
        let mut g = SurfaceGate::new(GateConfig::for_mode("fundraising")); // 5 / 20 / 150
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::CriticalNudge, "pin the check size", t0));
        assert!(admit(
            &mut g,
            SurfaceTier::CriticalNudge,
            "they asked about runway",
            t0 + Duration::from_secs(30)
        ));
        // 21s after the last surface: a high card would clear the 20s
        // floor — the demoted critical must clear it too, not wait 150s.
        let t = t0 + Duration::from_secs(51);
        assert!(g.would_admit(SurfaceTier::HighGuidance, t));
        assert!(admit(
            &mut g,
            SurfaceTier::CriticalNudge,
            "lock the follow-up before you hang up",
            t
        ));
    }

    #[test]
    fn total_rolling_cap_bounds_push_volume() {
        let texts = [
            "ask about the budget owner",
            "pin the rollout date down",
            "what broke last tuesday",
            "who signs the contract",
            "how long onboarding took",
            "what the workaround costs",
            "when the outage happened",
            "which vendor they replaced",
        ];
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        let mut t = t0;
        // 8 items over ~10 minutes (alternating tiers to clear floors).
        for (i, text) in texts.iter().enumerate() {
            let tier = if i % 2 == 0 {
                SurfaceTier::CriticalNudge
            } else {
                SurfaceTier::Normal
            };
            t += Duration::from_secs(80);
            assert!(admit(&mut g, tier, text, t), "{text}");
        }
        // 9th AMBIENT item inside the 30-min window: over the rate cap —
        // and the peek agrees, so observers defer instead of consuming
        // episodes.
        let over = t + Duration::from_secs(80);
        assert_eq!(
            g.admit_at(SurfaceTier::Normal, "why the pilot stalled out", 0.0, "", false, over),
            GateVerdict::Cadence
        );
        assert_eq!(
            g.admit_at(
                SurfaceTier::HighGuidance,
                "who owns the budget for this",
                0.0,
                "",
                false,
                over
            ),
            GateVerdict::Cadence
        );
        // A NON-conversion critical still respects the cap (a blanket
        // bypass would let demoted ambient-rendered criticals pin the
        // window shut against guidance)...
        assert!(!g.would_admit(SurfaceTier::CriticalNudge, over));
        assert_eq!(
            g.admit_at(SurfaceTier::CriticalNudge, "why the pilot stalled out", 0.0, "", false, over),
            GateVerdict::Cadence
        );
        // ...but a CONVERSION critical bypasses: the Pass-2.2 sales close
        // starved exactly here — 8 slots spent on ramble coaching, then
        // the S-09 commit nudge (and the converter's peek) dropped at the
        // most valuable moment of the call. Bounded by the interrupt-
        // budget demotion, floors, cooldown, and the converter's own cap.
        assert!(g.would_admit_commit(SurfaceTier::CriticalNudge, over));
        assert!(matches!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "Get a specific date — Tuesday or Friday",
                0.0,
                "",
                false,
                over
            ),
            GateVerdict::Admitted { .. }
        ));
        // Once the admissions (including the bypassing critical at `over`)
        // age out of the window, ambient flow resumes.
        let later = t0 + TOTAL_CAP_WINDOW + Duration::from_secs(800);
        assert!(admit(&mut g, SurfaceTier::Normal, "when the outage last hit them", later));
    }

    #[test]
    fn commit_family_hint_bypasses_cap_when_text_carries_no_cue() {
        // The 2026-07-24 fundraising close: the cap filled with ambient
        // guidance, then F-03b ("Say exactly what you'll send and when")
        // and CONVERT-01 ("Send data room by end of week, confirm receipt
        // Thursday") both dropped at TOTAL cap — their bodies carry no
        // lexical booking cue, so text-derived conversion missed them, yet
        // the converter's `would_admit_commit` peek said the gate was open.
        // The commit-family TYPE hint closes that peek/admit gap.
        // Distinct texts so the content memory never intervenes — this
        // test is about the cap, not near-verbatim rejection.
        let fillers = [
            "ask about the budget owner",
            "pin the rollout date down",
            "what broke last tuesday",
            "who signs the contract",
            "how long onboarding took",
            "what the workaround costs",
            "when the outage happened",
            "which vendor they replaced",
        ];
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        let mut t = t0;
        for text in fillers {
            t += Duration::from_secs(80);
            assert!(admit(&mut g, SurfaceTier::Normal, text, t));
        }
        let over = t + Duration::from_secs(80);
        // Text-derived conversion is blind to this body → capped.
        assert_eq!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "Say exactly what you'll send and when you'll send it.",
                0.0,
                "",
                false,
                over
            ),
            GateVerdict::Cadence,
            "commit body without a booking keyword is capped without the type hint"
        );
        // The commit-family hint restores the bypass the peek assumed.
        assert!(matches!(
            g.admit_at_commit_aware(
                SurfaceTier::CriticalNudge,
                "Say exactly what you'll send and when you'll send it.",
                0.0,
                "",
                false,
                true,
                over
            ),
            GateVerdict::Admitted { .. }
        ));
    }

    // ── Same-anchor arbitration (Track B) ──

    #[test]
    fn same_anchor_cross_stream_first_wins() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        // A card admitted on the moment at anchor ~300s...
        assert!(matches!(
            g.admit_at(
                SurfaceTier::HighGuidance,
                "Ask who owns the budget for this",
                300.0,
                "we don't really have budget for tools",
                false,
                t0
            ),
            GateVerdict::Admitted { .. }
        ));
        // ...blocks a nudge on the same moment seconds later — the
        // measured duplicate class sits at 0.25–0.71 text similarity
        // (under the 0.8 memory threshold); the ANCHOR is the separator.
        assert_eq!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "Pin down the budget owner now",
                310.0,
                "",
                false,
                t0 + Duration::from_secs(6)
            ),
            GateVerdict::SameAnchor
        );
        // A different moment passes at the same wall-clock time.
        assert!(matches!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "Pin down the budget owner now",
                400.0,
                "",
                false,
                t0 + Duration::from_secs(6)
            ),
            GateVerdict::Admitted { .. }
        ));
    }

    #[test]
    fn quote_overlap_is_same_anchor_even_past_the_slot() {
        // Late catch: anchors drifted past the 20s slot but both items
        // cite the same utterance — still one moment, one slot.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(matches!(
            g.admit_at(
                SurfaceTier::Normal,
                "Ask what the workaround costs them",
                100.0,
                "we just export it to a spreadsheet every friday",
                false,
                t0
            ),
            GateVerdict::Admitted { .. }
        ));
        assert_eq!(
            g.admit_at(
                SurfaceTier::Normal,
                "Dig into the spreadsheet export pain",
                140.0,
                "export it to a spreadsheet every friday",
                false,
                t0 + Duration::from_secs(80)
            ),
            GateVerdict::SameAnchor
        );
    }

    #[test]
    fn unanchored_and_expired_anchors_never_collide() {
        // t_anchor 0.0 = unanchored: two of them are not "the same moment"
        // (the helper passes 0.0 — every cadence test above relies on this).
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(admit(&mut g, SurfaceTier::Normal, "ask about the budget", t0));
        assert!(admit(
            &mut g,
            SurfaceTier::Normal,
            "what broke last week",
            t0 + Duration::from_secs(75)
        ));

        // And a real anchor collision lapses with the memory window.
        let mut g = SurfaceGate::new(discovery());
        assert!(matches!(
            g.admit_at(SurfaceTier::Normal, "Ask what the workaround costs", 100.0, "", false, t0),
            GateVerdict::Admitted { .. }
        ));
        assert!(matches!(
            g.admit_at(
                SurfaceTier::Normal,
                "Ask about the fallout from that",
                105.0,
                "",
                false,
                t0 + CONTENT_MEMORY_WINDOW + Duration::from_secs(1)
            ),
            GateVerdict::Admitted { .. }
        ));
    }

    #[test]
    fn short_quote_fragments_never_quote_collide() {
        // "we tried that" (3 tokens) is contained in half the transcript —
        // the containment path needs the CONTAINMENT_MIN_TOKENS floor,
        // same as text_similarity.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(matches!(
            g.admit_at(
                SurfaceTier::Normal,
                "Ask what broke when they tried it",
                100.0,
                "yeah we tried that last quarter and it broke the export",
                false,
                t0
            ),
            GateVerdict::Admitted { .. }
        ));
        assert!(matches!(
            g.admit_at(
                SurfaceTier::Normal,
                "Pin down the rollout timeline",
                300.0,
                "we tried that",
                false,
                t0 + Duration::from_secs(80)
            ),
            GateVerdict::Admitted { .. }
        ));
    }

    #[test]
    fn would_collide_peeks_content_and_anchor_without_recording() {
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(!g.would_collide("Ask when that last happened", 100.0, "", t0));
        assert!(matches!(
            g.admit_at(SurfaceTier::Normal, "Ask when that last happened", 100.0, "", false, t0),
            GateVerdict::Admitted { .. }
        ));
        // Near-verbatim repeat AND same-anchor both collide; a fresh
        // moment with fresh text does not — and peeking recorded nothing.
        let later = t0 + Duration::from_secs(30);
        assert!(g.would_collide("Ask when that last happened.", 0.0, "", later));
        assert!(g.would_collide("Pin down the budget owner", 110.0, "", later));
        assert!(!g.would_collide("Pin down the budget owner", 400.0, "", later));
    }

    #[test]
    fn conversion_cooldown_blocks_same_intent_cards_not_commit_nudges() {
        // 2026-07-23 discovery close: a "Lock it in" nudge surfaced, then
        // a "book that right now" card 27s later on a DIFFERENT anchor —
        // same intent twice in half a minute.
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(matches!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "What's the next step—can we set a time this week?",
                558.0,
                "",
                false,
                t0
            ),
            GateVerdict::Admitted { .. }
        ));
        assert_eq!(
            g.admit_at(
                SurfaceTier::HighGuidance,
                "Can we book that right now — what does Thursday look like?",
                585.0,
                "",
                false,
                t0 + Duration::from_secs(27)
            ),
            GateVerdict::Similar,
            "conversion-intent card inside the cooldown"
        );
        // Non-conversion guidance at the same moment still flows.
        assert!(matches!(
            g.admit_at(
                SurfaceTier::HighGuidance,
                "Ask what their team decision process is",
                585.0,
                "",
                false,
                t0 + Duration::from_secs(27)
            ),
            GateVerdict::Admitted { .. }
        ));
        // A commit-tier nudge (the converter's "last call") is NEVER
        // cooldown-blocked — the family's core is upstream-capped.
        assert!(matches!(
            g.admit_at(
                SurfaceTier::CriticalNudge,
                "Before you hang up — book the 15 minutes for Tuesday",
                700.0,
                "",
                false,
                t0 + Duration::from_secs(60)
            ),
            GateVerdict::Admitted { .. }
        ));
        // And past the cooldown, conversion guidance flows again.
        assert!(matches!(
            g.admit_at(
                SurfaceTier::HighGuidance,
                "Confirm the calendar invite before you drop",
                900.0,
                "",
                false,
                t0 + Duration::from_secs(200)
            ),
            GateVerdict::Admitted { .. }
        ));
    }

    #[test]
    fn source_rationed_items_skip_the_anchor_memory() {
        // Deterministic sources are rationed at their origin: a lexical
        // count-update landing on the same moment as an admitted LLM item
        // must not be anchor-blocked (nor block later anchored items —
        // its empty dedup text keeps it out of the memory).
        let mut g = SurfaceGate::new(discovery());
        let t0 = Instant::now();
        assert!(matches!(
            g.admit_at(SurfaceTier::Normal, "Ask when that last happened", 200.0, "", false, t0),
            GateVerdict::Admitted { .. }
        ));
        assert!(matches!(
            g.admit_at(SurfaceTier::Normal, "", 205.0, "", true, t0 + Duration::from_secs(76)),
            GateVerdict::Admitted { .. }
        ));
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
            // Spaced past every floor/cap so all 11 admit; the assertion
            // is purely about the memory's size bound.
            assert!(admit(&mut g, SurfaceTier::CriticalNudge, text, t), "{text}");
            t += Duration::from_secs(500);
        }
        assert!(g.recent_texts.len() <= CONTENT_MEMORY_ITEMS);
    }
}


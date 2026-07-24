//! Deterministic continuous-speech timer observer — the turn-taking
//! family, served in Rust for ALL coached modes.
//!
//! The 2026-07 nudge review found the LLM coach fabricates elapsed time:
//! 0/28 timer-rule fires on Jean's corpus were valid, while turn-taking
//! is simultaneously the most-loved nudge family (one tester acted on the 90s
//! stop live; "the shut-up ones are the most valuable" — a tester). The fix is
//! structural: elapsed time is a deterministic fact, so timer rules never
//! go to the model. This module generalizes General mode's GEN-01a
//! mechanics into parameterized specs that fire on the FLOOR-HOLDING RUN
//! — wall-clock since the counterpart's last substantive turn, with a
//! voiced-activity floor and a backchannel tolerance, min-gap-limited
//! (voiced-density-in-window semantics proved unfireable on real
//! hesitant speech — 2026-07-23 dogfood):
//!
//! - a universal pacing rule (`PACE-01`, "Let them talk") for discovery,
//!   sales and custom sessions, and a LONG-threshold variant for
//!   fundraising (a pitch is a monologue by format, so only a ramble past
//!   pitch length fires; F-05 stays a turn-structure LLM rule) — NOT
//!   General (GEN-01 already owns it there);
//! - per-mode compiled timer rules (`MethodologyRule.timer_match`), which
//!   are excluded from the LLM coach prompt and served here instead.
//!
//! Unlike GEN-01a's fire-once episodes (General's restraint contract), a
//! coached-mode timer RE-FIRES after `min_gap_secs` while the condition
//! still holds: five more minutes of unbroken monologue is a new fact the
//! founder should hear again, and it also bounds the loss when a fire is
//! dropped at the surface gate (the episode state can't wedge closed).
//!
//! Everything is keyed to TRANSCRIPT time so file replays behave
//! identically to live sessions. Emissions ride the same nudge channel as
//! the coach loop, so gating, persistence and telemetry apply unchanged.

use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Mutex};

use crate::coach::coach_loop::{GeneralSnapshot, Nudge, NudgeMsg, TranscriptBuffer};
use crate::coach::custom_mode::{LexicalSpeaker, MethodologyRule};
use crate::coach::gate::{SurfaceGate, SurfaceTier};
use crate::coach::general::speech_secs;
use crate::transcribe::SpeakerId;

pub(crate) const TIMER_OBSERVER_TICK: Duration = Duration::from_secs(5);
/// Own-emission spacing, mirroring the General observer's discipline: a
/// mode with several timer specs must not land two interrupt-tier nudges
/// a tick apart (the gate's 4s critical floor alone would let it).
const MIN_EMIT_SPACING: Duration = Duration::from_secs(25);

/// Stable id of the universal pacing rule (see `universal_pacing_spec`).
pub const PACING_RULE_ID: &str = "PACE-01";

// Universal pacing thresholds. The fire condition is RUN-based (wall-
// clock floor-holding since the counterpart's last substantive turn),
// not voiced-seconds-in-window: the 2026-07-23 dogfood proved the voiced
// condition unfireable on real speech — a 6.5-minute unbroken fundraising
// ramble (counterpart voiced ZERO seconds) peaked at 168 voiced seconds
// against the 240s threshold, because hesitant human monologue runs
// ~50% voiced density while the window ratio demanded 71%. "You've had
// the floor N minutes" is a wall-clock fact; the condition now measures
// exactly what the body claims. 150s of floor-holding is past every
// conversational methodology's comfort zone (one tester's loved nudge fired
// at ~90s); the 10s other-party tolerance absorbs backchannel ("mm-hmm",
// "right") without resetting the run, same rationale as GEN-01a.
const PACING_WINDOW: f64 = 180.0;
const PACING_RUN_MIN: f64 = 150.0;
const PACING_OTHER_MAX: f64 = 10.0;
const PACING_MIN_GAP: f64 = 300.0;
/// The watched speaker must have voiced at least this fraction of the
/// (window-clamped) run — dead air isn't a monologue, it's just silence.
/// 0.4 sits comfortably under the ~50% density the 2026-07-23 ramble
/// measured and far under the ~83% of dense scripted speech.
const ACTIVITY_MIN_FRACTION: f64 = 0.4;

// Fundraising pacing threshold. A pitch is a monologue by format, so the
// 150s universal threshold would flag every competent pitch — but the
// 2026-07-22 fundraising dogfood ramble ran ~5 unbroken minutes while the
// blanket PACE-01 exclusion left no deterministic backstop (F-05 fired
// once at 0:37; the LLM's own pacing nudge died at the 150s gate floor).
// 300s of holding the floor with zero investor engagement is past any
// pitch section's natural length. Window/tolerance derive from the same
// ratios as compiled timers.
const FUNDRAISING_RUN_MIN: f64 = 300.0;

// Compiled-timer derivation. The compiler states only intent (who + how
// long); the tuning ratios are derived here so they can evolve without
// recompiling every mode. `threshold_secs` is the floor-holding RUN in
// wall-clock seconds — exactly the author's "talking continuously for N
// seconds" intent (voiced-seconds semantics proved unfireable on real
// hesitant speech, 2026-07-23). The window bounds the activity/quiet
// measurement span with slack for inter-utterance gaps.
const CUSTOM_WINDOW_FACTOR: f64 = 1.4;
const CUSTOM_OTHER_MAX_FRACTION: f64 = 0.08;
const MIN_THRESHOLD_SECS: f64 = 30.0;
const MAX_THRESHOLD_SECS: f64 = 900.0;

/// One deterministic timer rule: fire when `speaker` has held the floor
/// for at least `run_min_secs` of wall-clock (measured since the other
/// party's last SUBSTANTIVE turn — ≥3s AND ≥3 tokens, so backchannel
/// can't reset it), with real voiced activity inside the trailing
/// `window_secs` and at most `other_max_secs` of other-party voice;
/// re-fire no sooner than `min_gap_secs` after the previous fire.
#[derive(Debug, Clone)]
pub struct TimerSpec {
    pub rule_id: String,
    pub label: String,
    /// Nudge body (glanceably short). For compiled rules this is the
    /// rule's own `nudge_action`.
    pub text: String,
    pub emoji: String,
    pub speaker: SpeakerId,
    pub window_secs: f64,
    pub run_min_secs: f64,
    pub other_max_secs: f64,
    pub min_gap_secs: f64,
    /// Appended to the measured PACE body — the mode's cheap-if-wrong
    /// action framing (fundraising: a mid-pitch check-in costs nothing
    /// even when the pitch is going well, which is what protects trust
    /// around an unavoidably imprecise time threshold).
    pub body_suffix: String,
}

fn counterpart_of(speaker: SpeakerId) -> SpeakerId {
    match speaker {
        SpeakerId::Founder => SpeakerId::Prospect,
        _ => SpeakerId::Founder,
    }
}

/// t_end of the counterpart's newest SUBSTANTIVE turn — ≥3s AND ≥3
/// tokens, so a long "mm-hmm" (duration without content) or a clipped
/// "right" (content without duration) never resets the floor-holding
/// run. Shared by the fire condition and the body copy so the measured
/// claim and the trigger can't disagree.
fn last_substantive_turn_end(snap: &GeneralSnapshot, counterpart: SpeakerId) -> Option<f64> {
    snap.recent
        .iter()
        .filter(|u| {
            u.speaker == counterpart
                && u.t_end - u.t_start >= 3.0
                && u.text.split_whitespace().count() >= 3
        })
        .map(|u| u.t_end)
        .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |a| a.max(v))))
}

/// Honest body text for a PACE-01 fire: state the measured length of the
/// current uninterrupted run, not the threshold. The 2026-07-22 dogfood
/// fire said "~2 min" after a ~4.5-minute floor (the constant described
/// the 120s trigger) and read as broken time-tracking. The claim derives
/// from the SAME `run_start` the fire condition used, so body and
/// trigger can't disagree; `exact` = the run start is an observed
/// counterpart turn on this observer's watch. When it isn't (the run
/// predates the watch, or rode through a sanctioned demo segment), the
/// true run is only known to be AT LEAST this long — claim a floor
/// ("N+ min"), never a rounded guess.
///
/// `floor_mins` is derived from the FIRING SPEC's run threshold, not a
/// constant — the fundraising long-form variant fires at 300s, and a
/// "~2 min" body on it would be the same broken-time-tracking read in
/// the one mode where 2 minutes of floor is explicitly fine.
fn pacing_body(run_start: f64, exact: bool, t: f64, floor_mins: f64) -> String {
    if exact {
        let mins = ((t - run_start) / 60.0).round().max(floor_mins) as u32;
        format!("You've had the floor ~{mins} min.")
    } else {
        let mins = ((t - run_start) / 60.0).floor().max(floor_mins) as u32;
        format!("You've had the floor {mins}+ min.")
    }
}

/// The built-in turn-taking rule every coached (non-General,
/// non-fundraising) session gets. Deterministic + rare = allowed to
/// interrupt (severity "critical" → the short gate floor); this is the
/// Phase-2 "Let them talk" interrupt tier, unlike General's info-severity
/// GEN-01 observation.
fn universal_pacing_spec() -> TimerSpec {
    TimerSpec {
        rule_id: PACING_RULE_ID.to_string(),
        label: crate::coach::nudge_type::NudgeType::LetThemTalk.label().to_string(),
        // Nominal only — PACE-01 fires replace this with the measured
        // run length (`pacing_body`); compiled rules keep their spec text.
        text: "You've had the floor ~2 min.".to_string(),
        emoji: crate::coach::nudge_type::NudgeType::LetThemTalk.emoji().to_string(),
        speaker: SpeakerId::Founder,
        window_secs: PACING_WINDOW,
        run_min_secs: PACING_RUN_MIN,
        other_max_secs: PACING_OTHER_MAX,
        min_gap_secs: PACING_MIN_GAP,
        // No action suffix: the measured fact IS the nudge — "Hand the
        // floor back." read as unnecessary words (Pass-2.2, twice).
        // Fundraising's check-in suffix stays (it carries the mode's
        // cheap-if-wrong framing).
        body_suffix: String::new(),
    }
}

/// Shared threshold→shape derivation (window slack, engagement
/// tolerance, min re-fire gap). Compiled rules and the fundraising
/// long-form variant must stay on the SAME calibration — retuning one
/// must retune the other, so the formulas live once.
fn derive_timer_shape(threshold: f64) -> (f64, f64, f64) {
    (
        threshold * CUSTOM_WINDOW_FACTOR,
        (threshold * CUSTOM_OTHER_MAX_FRACTION).clamp(8.0, 20.0),
        threshold.max(PACING_MIN_GAP),
    )
}

/// The long-form variant fundraising gets: same rule id (one pacing
/// family for debounce/dedup/telemetry), thresholds derived at 300s via
/// the compiled-timer ratios so only past-pitch-length rambles fire.
fn fundraising_pacing_spec() -> TimerSpec {
    let mut spec = universal_pacing_spec();
    spec.text = "You've had the floor ~5 min.".to_string();
    spec.run_min_secs = FUNDRAISING_RUN_MIN;
    (spec.window_secs, spec.other_max_secs, spec.min_gap_secs) =
        derive_timer_shape(FUNDRAISING_RUN_MIN);
    // Check-in framing, not "stop talking": inviting a question is good
    // pitch practice even mid-deck, so a borderline fire is cheap — the
    // semantic early-warning for genuine rambles is F-05 (LLM), which
    // judges content coherence a timer can't.
    spec.body_suffix = " Pause — ask what questions they have.".to_string();
    spec
}

/// Which universal pacing spec a mode's timer observer gets. A mode's own
/// compiled user-side timer always outranks either variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UniversalPacing {
    /// 150s of floor-holding — conversational modes, where a monologue
    /// is a methodology violation in itself.
    Standard,
    /// 300s of floor-holding — monologue-by-format modes (fundraising):
    /// the pitch is sanctioned, the endless ramble is not.
    LongForm,
    /// No universal timer (General runs its own GEN-01 observer).
    None,
}

/// Derive runnable specs from a compiled rule's `timer_match`. Returns an
/// empty vec for rules without one; `Any` expands to BOTH sides (one spec
/// each) so "either party monologuing" actually covers the counterpart.
fn specs_from_rule(rule: &MethodologyRule) -> Vec<TimerSpec> {
    let Some(tm) = rule.timer_match.as_ref() else {
        return Vec::new();
    };
    let threshold = (tm.threshold_secs as f64).clamp(MIN_THRESHOLD_SECS, MAX_THRESHOLD_SECS);
    let speakers: &[SpeakerId] = match tm.speaker {
        LexicalSpeaker::User => &[SpeakerId::Founder],
        LexicalSpeaker::Counterpart => &[SpeakerId::Prospect],
        LexicalSpeaker::Any => &[SpeakerId::Founder, SpeakerId::Prospect],
    };
    let (window_secs, other_max_secs, min_gap_secs) = derive_timer_shape(threshold);
    speakers
        .iter()
        .map(|&speaker| TimerSpec {
            rule_id: rule.id.clone(),
            label: rule.name.clone(),
            text: rule.nudge_action.clone(),
            emoji: if rule.emoji_default.trim().is_empty() {
                "⏱️".to_string()
            } else {
                rule.emoji_default.clone()
            },
            speaker,
            window_secs,
            run_min_secs: threshold,
            other_max_secs,
            min_gap_secs,
            body_suffix: String::new(),
        })
        .collect()
}

/// The spec set for one coach-layer generation: the mode's compiled timer
/// rules, plus the mode's universal pacing variant UNLESS the mode ships
/// its own user-side timer (the author's threshold wins — two monologue
/// timers would double-fire on the same stretch).
pub fn specs_for_mode(
    custom_rules: Option<&[MethodologyRule]>,
    pacing: UniversalPacing,
) -> Vec<TimerSpec> {
    let mut specs: Vec<TimerSpec> = custom_rules
        .unwrap_or(&[])
        .iter()
        .flat_map(specs_from_rule)
        .collect();
    let has_user_timer = specs.iter().any(|s| s.speaker == SpeakerId::Founder);
    let universal = match pacing {
        UniversalPacing::Standard => Some(universal_pacing_spec()),
        UniversalPacing::LongForm => Some(fundraising_pacing_spec()),
        UniversalPacing::None => None,
    };
    if let Some(spec) = universal {
        if !has_user_timer {
            specs.insert(0, spec);
        }
    }
    specs
}

/// Fire-anchor discipline for the observer's tick loop: fires must be
/// grounded in speech observed on THIS observer's watch AND outside any
/// sanctioned segment (demo or wind-down). While a sanctioned segment is
/// live the origin ADVANCES with the transcript head, so when the
/// segment lapses the trailing speech window has to refill with fresh
/// monologue before anything may fire — without this, deferral turns
/// into deferred misfire (the 2026-07-22 sales PACE-01 fired at 4:38
/// anchored in the very demo monologue it had just deferred through).
#[derive(Debug, Default)]
struct TickAnchors {
    origin_t: Option<f64>,
}

impl TickAnchors {
    /// The fire-anchor origin for this tick, or `None` when the tick must
    /// not evaluate at all (no content yet, or a sanctioned segment in
    /// progress).
    fn on_tick(&mut self, latest_t_end: f64, sanctioned: bool) -> Option<f64> {
        if latest_t_end <= 0.0 {
            return None;
        }
        if sanctioned {
            self.origin_t = Some(latest_t_end);
            return None;
        }
        Some(*self.origin_t.get_or_insert(latest_t_end))
    }
}

/// Evaluate one spec against a snapshot. `origin_t` is the transcript
/// time at which this observer generation came alive: fires must be
/// anchored in speech that happened on THIS observer's watch, so a
/// resumed session's preloaded transcript or a live coach swap's
/// pre-swap monologue can't produce an instant stale fire.
fn check_timer(
    snap: &GeneralSnapshot,
    spec: &TimerSpec,
    last_fired_t: &mut Option<f64>,
    origin_t: f64,
    tracked_substantive_end: Option<f64>,
    counterpart_captured: bool,
) -> Option<Nudge> {
    let t = snap.latest_t_end;
    // Same layout-awareness as GEN-01a: a user-side timer needs the
    // counterpart to be capturable or already on the transcript — a solo
    // recording is not a monologue at anyone.
    match spec.speaker {
        SpeakerId::Founder => {
            if !(counterpart_captured || snap.has_prospect_ever) {
                return None;
            }
        }
        _ => {
            if !snap.has_prospect_ever {
                return None;
            }
        }
    }
    if last_fired_t.is_some_and(|last| t - last < spec.min_gap_secs) {
        return None;
    }
    // Floor-holding run: wall-clock since the counterpart's last
    // substantive turn — clamped by the origin so speech that predates
    // this observer's watch (resume preload, coach swap, deferred-through
    // demo) never anchors a fire. The turn is TRACKED across ticks by the
    // observer loop (`tracked_substantive_end`), not recomputed from the
    // snapshot: min_gap (300s) exceeds the lookback, so by every re-fire
    // the anchoring turn has aged out of `snap.recent`, and a
    // snapshot-only fallback either overclaims ("17+ min" since origin)
    // or underclaims ("4+ min" of visible window on a real ~8-min run —
    // the Pass-2.2 flag). With tracking, re-fires state the true run.
    // The 2026-07-23 dogfood killed the older voiced-seconds-in-window
    // condition: it demanded a speech density (71%) that real hesitant
    // monologue (~50%) can never reach.
    let (run_start, run_exact) = match tracked_substantive_end {
        Some(r) if r >= origin_t => (r, true),
        _ => (origin_t, false),
    };
    if t - run_start < spec.run_min_secs {
        return None;
    }
    // The run must carry real voiced activity from the watched speaker
    // (dead air isn't a monologue) and stay near-free of other-party
    // voice (substantive turns already reset the run; this bounds
    // accumulated backchannel). Both are measured over the trailing
    // window at most — the snapshot can't see further anyway.
    let from = run_start.max(t - spec.window_secs);
    let span = t - from;
    if speech_secs(&snap.recent, spec.speaker, from) >= ACTIVITY_MIN_FRACTION * span
        && speech_secs(&snap.recent, counterpart_of(spec.speaker), from) <= spec.other_max_secs
    {
        *last_fired_t = Some(t);
        // Compiled rules keep the author's own nudge_action verbatim; only
        // the universal pacing rule states a measured duration, floored at
        // what THIS spec's threshold guarantees (2 min standard, 5 min
        // fundraising long-form).
        let text = if spec.rule_id == PACING_RULE_ID {
            let floor_mins = (spec.run_min_secs / 60.0).floor().max(1.0);
            // Exact arm: the tracked turn is an observed fact — claim the
            // true run (the Pass-2.2 fix; a silence gap inside it is still
            // the founder's floor). Floor arm: no substantive turn ever
            // observed — a dead system channel makes "since origin"
            // untrustworthy, so bound the "N+" claim by the window the
            // snapshot actually proves (an honest under-claim).
            let claim_start = if run_exact {
                run_start
            } else {
                let earliest_visible = snap.recent.iter().map(|u| u.t_start).fold(t, f64::min);
                run_start.max(earliest_visible)
            };
            format!(
                "{}{}",
                pacing_body(claim_start, run_exact, t, floor_mins),
                spec.body_suffix
            )
        } else {
            spec.text.clone()
        };
        return Some(Nudge {
            emoji: spec.emoji.clone(),
            label: spec.label.clone(),
            text,
            severity: "critical".to_string(),
            rule: spec.rule_id.clone(),
            evidence_quote: String::new(),
            t_anchor: t,
            // Every timer fire IS the pacing type — compiled custom
            // timers included (they're monologue watches by construction).
            nudge_type: Some("pacing".to_string()),
        });
    }
    None
}

pub async fn run_timer_observer(
    buffer: Arc<Mutex<TranscriptBuffer>>,
    nudge_tx: mpsc::UnboundedSender<NudgeMsg>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    specs: Vec<TimerSpec>,
    counterpart_captured: bool,
    surface_gate: Arc<std::sync::Mutex<SurfaceGate>>,
) {
    if specs.is_empty() {
        return;
    }
    let lookback = specs
        .iter()
        .map(|s| s.window_secs)
        .fold(0.0f64, f64::max)
        + 60.0;
    let mut last_fired: Vec<Option<f64>> = vec![None; specs.len()];
    // Per-spec newest substantive counterpart turn, tracked across ticks:
    // the 5s tick against a 240s+ lookback means no turn is ever missed,
    // and re-fire bodies can state the TRUE floor-holding run after the
    // turn ages out of the snapshot (Pass-2.2: "4+ min" on a ~8-min run).
    let mut tracked_sub: Vec<Option<f64>> = vec![None; specs.len()];
    let mut anchors = TickAnchors::default();
    let mut last_emit_wall: Option<Instant> = None;

    loop {
        tokio::select! {
            _ = tokio::time::sleep(TIMER_OBSERVER_TICK) => {}
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("timer observer cancelled");
                    return;
                }
            }
        }

        let (snap, sanctioned) = {
            let buf = buffer.lock().await;
            let signals = buf.det_signals();
            // RAW flags, not the collapsed phase(): WindDown outranks Demo
            // in phase() precedence, so a weak-pair wrap cue mid-demo
            // ("next steps" + "get back to you" is routine demo talk)
            // would otherwise flip in_demo false while the screen-share
            // monologue is still running — un-deferring the exact fire
            // TickAnchors exists to block. Wind-down defers timers too:
            // "let them talk" at a closing is the same misread as during
            // a demo (they should be locking next steps — fundraising's
            // F-05 prompt states this rule; the deterministic timer must
            // not escape it).
            (
                buf.snapshot_for_general(lookback),
                signals.phase_is_demo || signals.phase_is_winddown,
            )
        };
        // Track the newest substantive counterpart turn per spec BEFORE
        // any deferral branch — a turn observed during a sanctioned
        // segment must still reset the run.
        for (spec, tracked) in specs.iter().zip(tracked_sub.iter_mut()) {
            if let Some(t) = last_substantive_turn_end(&snap, counterpart_of(spec.speaker)) {
                *tracked = Some(tracked.map_or(t, |p: f64| p.max(t)));
            }
        }

        // A demo (or closing) segment IS a sanctioned monologue — "let
        // them talk" during an agreed screen-share is the one tester-class
        // misread ("but YOU were telling the story"). Deferral, not
        // suppression: the window re-evaluates once the cues age out —
        // but the origin rides the transcript head through the segment so
        // the deferred-through speech can never anchor a later fire. On
        // the first content tick outside a sanctioned segment, everything
        // earlier is pre-observer transcript (resume preload / pre-swap
        // conversation), never a valid anchor either.
        let Some(origin) = anchors.on_tick(snap.latest_t_end, sanctioned) else {
            continue;
        };

        // Deferral, not suppression: eligibility is state-derived, so a
        // closed window re-evaluates 5s later with nothing lost.
        if last_emit_wall.is_some_and(|last| last.elapsed() < MIN_EMIT_SPACING) {
            continue;
        }
        // Same peek discipline as the General observer: emitting into a
        // closed gate would drop the nudge at the forwarder. Timers emit
        // at critical tier.
        let gate_open = surface_gate
            .lock()
            .expect("surface gate mutex poisoned")
            .would_admit(SurfaceTier::CriticalNudge, Instant::now());
        if !gate_open {
            continue;
        }

        for ((spec, fired), tracked) in
            specs.iter().zip(last_fired.iter_mut()).zip(tracked_sub.iter())
        {
            if let Some(nudge) =
                check_timer(&snap, spec, fired, origin, *tracked, counterpart_captured)
            {
                tracing::info!(rule = %nudge.rule, text = %nudge.text, "deterministic timer fire");
                last_emit_wall = Some(Instant::now());
                let _ = nudge_tx.send(NudgeMsg::Live(nudge));
                break; // at most one per tick
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coach::custom_mode::{RuleFamily, RuleTarget, TimerMatch};
    use crate::transcribe::Utterance;

    fn utt(t_start: f64, t_end: f64, speaker: SpeakerId, text: &str) -> Utterance {
        Utterance {
            speaker,
            text: text.into(),
            t_start,
            t_end,
            is_final: true,
            remote_label: None,
        }
    }

    fn snapshot(recent: Vec<Utterance>) -> GeneralSnapshot {
        let latest_t_end = recent.iter().map(|u| u.t_end).fold(0.0, f64::max);
        let has_founder_ever = recent.iter().any(|u| u.speaker == SpeakerId::Founder);
        let has_prospect_ever = recent.iter().any(|u| u.speaker == SpeakerId::Prospect);
        GeneralSnapshot {
            recent,
            latest_t_end,
            planned_secs: None,
            has_founder_ever,
            has_prospect_ever,
        }
    }

    /// `speaker` holds the floor from 30s to `until` in dense 25s-of-30s
    /// blocks, with the other party present at the start.
    fn monologue_by(speaker: SpeakerId, until: f64, backchannel_secs: f64) -> GeneralSnapshot {
        let other = counterpart_of(speaker);
        let mut utts = vec![utt(0.0, 5.0, other, "hey, good to see you")];
        let mut t = 30.0;
        while t < until {
            utts.push(utt(t, t + 25.0, speaker, "and another thing about our approach"));
            t += 30.0;
        }
        if backchannel_secs > 0.0 {
            utts.push(utt(150.0, 150.0 + backchannel_secs, other, "mm-hmm"));
        }
        snapshot(utts)
    }

    /// Tests track the substantive turn from the same snapshot they
    /// evaluate (single-tick semantics); the observer loop does this
    /// across ticks.
    fn tracked_for(snap: &GeneralSnapshot, spec: &TimerSpec) -> Option<f64> {
        last_substantive_turn_end(snap, counterpart_of(spec.speaker))
    }

    fn monologue(until: f64, backchannel_secs: f64) -> GeneralSnapshot {
        monologue_by(SpeakerId::Founder, until, backchannel_secs)
    }

    fn timer_rule(threshold: u32, speaker: LexicalSpeaker) -> MethodologyRule {
        MethodologyRule {
            id: "TT-01".into(),
            name: "Monologue watch".into(),
            family: RuleFamily::StopAndRedirect,
            trigger: "USER has been talking continuously for too long.".into(),
            examples: vec![],
            nudge_action: "Pause — hand the floor back.".into(),
            emoji_default: "🛑".into(),
            target: RuleTarget::User,
            lexical_match: None,
            timer_match: Some(TimerMatch {
                threshold_secs: threshold,
                speaker,
            }),
        }
    }

    #[test]
    fn pacing_fires_on_two_minute_monologue_with_backchannel() {
        let spec = universal_pacing_spec();
        let snap = monologue(240.0, 8.0); // 8s of "mm-hmm" doesn't save it
        let mut fired = None;
        let n = check_timer(&snap, &spec, &mut fired, 0.0, tracked_for(&snap, &spec), true).expect("should fire");
        assert_eq!(n.rule, "PACE-01");
        assert_eq!(n.severity, "critical");
        assert_eq!(n.label, "Let them talk");
        assert!(n.evidence_quote.is_empty(), "deterministic fires carry no quote");
        assert_eq!(fired, Some(snap.latest_t_end));
        // The body states the MEASURED run (since the greeting at t=5),
        // not the threshold — and the long "mm-hmm" is duration-only
        // backchannel, so it must not reset the run start.
        assert_eq!(n.text, "You've had the floor ~4 min.");
    }

    #[test]
    fn pacing_body_claims_a_floor_when_the_run_predates_the_watch() {
        // Counterpart absent from the whole snapshot (silent-counterpart
        // stereo case): the run start clamps to the observer's origin and
        // the true run may be longer, so the body says "N+ min" instead
        // of overclaiming a rounded measure.
        let spec = universal_pacing_spec();
        let mut solo = monologue(240.0, 0.0);
        solo.recent.retain(|u| u.speaker != SpeakerId::Prospect);
        let n = check_timer(&solo, &spec, &mut None, 30.0, tracked_for(&solo, &spec), true).expect("should fire");
        assert_eq!(n.text, "You've had the floor 3+ min.");
    }

    #[test]
    fn sparse_hesitant_ramble_fires_at_real_speech_density() {
        // The 2026-07-23 dogfood shape, verbatim in structure: a 5.5-min
        // unbroken fundraising ramble at ~50% voiced density (thinking
        // pauses between bursts), counterpart voiced ZERO seconds after
        // one early substantive answer. The old voiced-in-window
        // condition needed 71% density and never fired on the entire
        // call; the run-based condition fires on the floor-holding fact.
        let spec = fundraising_pacing_spec();
        let mut utts = vec![utt(27.0, 30.0, SpeakerId::Prospect, "yeah I mean sometimes they go bad")];
        let mut t = 33.0;
        while t < 360.0 {
            utts.push(utt(t, t + 20.0, SpeakerId::Founder, "and it also works for another fruit"));
            t += 40.0; // 20s voiced per 40s — 50% density
        }
        let snap = snapshot(utts);
        let n = check_timer(&snap, &spec, &mut None, 0.0, tracked_for(&snap, &spec), true).expect("should fire");
        // Run measured from the counterpart's answer at t=30 to the
        // ramble's head (~373s): ~5.7 min.
        assert_eq!(
            n.text,
            "You've had the floor ~6 min. Pause — ask what questions they have."
        );
    }

    #[test]
    fn refire_body_states_the_true_run_after_the_turn_ages_out() {
        // Pass-2.2 flag, verbatim scenario: the counterpart's last
        // substantive turn ended at ~t=600 and the founder held the floor
        // to ~t=1080 (~8 min). min_gap (300s) exceeds the lookback, so by
        // the re-fire that turn is GONE from the snapshot — only the
        // cross-tick tracked value can state the true "~8 min" (a
        // snapshot-only fallback either underclaims the visible window or
        // overclaims since-origin).
        let spec = universal_pacing_spec();
        let mut utts = Vec::new();
        let mut t = 840.0;
        while t < 1080.0 {
            utts.push(utt(t, t + 25.0, SpeakerId::Founder, "and another thing about our approach"));
            t += 30.0;
        }
        let snap = snapshot(utts);
        assert!(
            tracked_for(&snap, &spec).is_none(),
            "the anchoring turn must be outside the snapshot for this test"
        );
        let n = check_timer(&snap, &spec, &mut None, 0.0, Some(600.0), true).expect("fires");
        assert_eq!(n.text, "You've had the floor ~8 min.");

        // And when NO substantive turn was ever observed, the "N+" claim
        // bounds to the window the snapshot proves — a dead system
        // channel makes since-origin untrustworthy, and the fire itself
        // is the message.
        let n = check_timer(&snap, &spec, &mut None, 0.0, None, true).expect("fires");
        assert_eq!(n.text, "You've had the floor 3+ min.");
    }

    #[test]
    fn dead_air_is_not_a_monologue() {
        // Occasional short sentences with long silences between them hold
        // the floor by the clock but carry no monologue — the activity
        // floor keeps the timer quiet.
        let spec = universal_pacing_spec();
        let mut utts = vec![utt(0.0, 5.0, SpeakerId::Prospect, "hey, good to see you")];
        for start in [30.0, 100.0, 170.0, 240.0] {
            utts.push(utt(start, start + 10.0, SpeakerId::Founder, "still thinking about it"));
        }
        let snap = snapshot(utts);
        assert!(check_timer(&snap, &spec, &mut None, 0.0, tracked_for(&snap, &spec), true).is_none());
    }

    #[test]
    fn pacing_blocked_when_counterpart_engaged_or_too_early() {
        let spec = universal_pacing_spec();
        // Counterpart spoke 20s inside the window → not a monologue.
        let mut snap = monologue(240.0, 0.0);
        snap.recent.push(utt(200.0, 220.0, SpeakerId::Prospect, "well, from our side"));
        assert!(check_timer(&snap, &spec, &mut None, 0.0, tracked_for(&snap, &spec), true).is_none());

        // Too early in the call: window not yet elapsed.
        let early = monologue(100.0, 0.0);
        assert!(check_timer(&early, &spec, &mut None, 0.0, tracked_for(&early, &spec), true).is_none());
    }

    #[test]
    fn demo_lapse_bumps_origin_so_demo_speech_cannot_anchor() {
        // The 2026-07-22 sales dogfood fire: PACE-01 deferred through the
        // demo, then fired seconds after the demo window lapsed — anchored
        // in the sanctioned monologue itself. The origin must ride the
        // transcript head during a demo so only POST-demo speech counts.
        let spec = universal_pacing_spec();
        let mut anchors = TickAnchors::default();
        // Pre-demo tick anchors at first content.
        assert_eq!(anchors.on_tick(30.0, false), Some(30.0));
        // Demo ticks: no evaluation, origin advances with the transcript.
        assert_eq!(anchors.on_tick(100.0, true), None);
        assert_eq!(anchors.on_tick(300.0, true), None);
        // Demo lapsed: the origin is the demo's end, not the old 30.0.
        let origin = anchors.on_tick(305.0, false).expect("tick evaluates");
        assert_eq!(origin, 300.0);
        // 130s of post-demo monologue: under the run threshold, still quiet.
        let snap = monologue(430.0, 0.0);
        assert!(check_timer(&snap, &spec, &mut None, origin, tracked_for(&snap, &spec), true).is_none());
        // A full run of post-demo monologue: now it's a real fire.
        let snap = monologue(300.0 + PACING_WINDOW + 30.0, 0.0);
        assert!(check_timer(&snap, &spec, &mut None, origin, tracked_for(&snap, &spec), true).is_some());
    }

    #[test]
    fn tick_anchors_skip_empty_snapshots() {
        let mut anchors = TickAnchors::default();
        assert_eq!(anchors.on_tick(0.0, false), None, "no content yet");
        assert_eq!(anchors.on_tick(12.0, false), Some(12.0));
        // Later ticks keep the original origin.
        assert_eq!(anchors.on_tick(50.0, false), Some(12.0));
    }

    #[test]
    fn origin_gate_blocks_fires_anchored_in_preexisting_transcript() {
        // Resume / live-swap regression: the observer comes alive on a
        // buffer that already contains a full monologue. Nothing may fire
        // until a window's worth of NEW transcript accumulates.
        let spec = universal_pacing_spec();
        let snap = monologue(240.0, 0.0);
        let origin = snap.latest_t_end; // observer started here
        assert!(
            check_timer(&snap, &spec, &mut None, origin, tracked_for(&snap, &spec), true).is_none(),
            "pre-observer speech must not anchor a fire"
        );
        // The monologue continues for another full window after the swap:
        // now it's this observer's own observation.
        let later = monologue(240.0 + PACING_WINDOW + 30.0, 0.0);
        assert!(check_timer(&later, &spec, &mut None, origin, tracked_for(&later, &spec), true).is_some());
    }

    #[test]
    fn pacing_layout_guard_mirrors_gen01a() {
        let spec = universal_pacing_spec();
        let mut solo = monologue(240.0, 0.0);
        solo.recent.retain(|u| u.speaker != SpeakerId::Prospect);
        solo.has_prospect_ever = false;
        // Stereo capture: a silent counterpart is exactly the reportable fact.
        assert!(check_timer(&solo, &spec, &mut None, 0.0, tracked_for(&solo, &spec), true).is_some());
        // Mic-only: a solo recording is not a monologue at anyone.
        assert!(check_timer(&solo, &spec, &mut None, 0.0, tracked_for(&solo, &spec), false).is_none());
    }

    #[test]
    fn timer_refires_after_min_gap_while_condition_holds() {
        // Unlike GEN-01a's fire-once episode, a coached-mode timer must
        // remind again during a CONTINUING monologue once min_gap elapses
        // (and this also bounds the loss if a fire is gate-dropped).
        let spec = universal_pacing_spec();
        let mut fired = None;
        let first = monologue(240.0, 0.0);
        assert!(
            check_timer(&first, &spec, &mut fired, 0.0, tracked_for(&first, &spec), true)
                .is_some()
        );

        // 100s later: inside min_gap, still monologuing → quiet.
        let snap = monologue(340.0, 0.0);
        assert!(check_timer(&snap, &spec, &mut fired, 0.0, tracked_for(&snap, &spec), true).is_none());

        // 310s later: min_gap cleared, monologue unbroken → re-fires.
        let snap = monologue(560.0, 0.0);
        assert!(check_timer(&snap, &spec, &mut fired, 0.0, tracked_for(&snap, &spec), true).is_some());
    }

    #[test]
    fn custom_spec_derivation_scales_with_threshold() {
        let specs = specs_from_rule(&timer_rule(180, LexicalSpeaker::User));
        assert_eq!(specs.len(), 1);
        let spec = &specs[0];
        assert_eq!(spec.rule_id, "TT-01");
        assert_eq!(spec.speaker, SpeakerId::Founder);
        assert_eq!(spec.run_min_secs, 180.0);
        // Tuning ratios may evolve; the invariants are the shape, not the
        // exact constants: slack window, small other-party tolerance, a
        // min gap at least as long as the pacing default.
        assert!(spec.window_secs > spec.run_min_secs);
        assert!(spec.other_max_secs >= 8.0 && spec.other_max_secs <= 20.0);
        assert!(spec.min_gap_secs >= PACING_MIN_GAP);
        assert_eq!(spec.text, "Pause — hand the floor back.");

        // Counterpart timers watch the other seat.
        let specs = specs_from_rule(&timer_rule(240, LexicalSpeaker::Counterpart));
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].speaker, SpeakerId::Prospect);

        // `Any` covers BOTH sides — "either party monologuing" must not
        // silently lose counterpart coverage.
        let specs = specs_from_rule(&timer_rule(240, LexicalSpeaker::Any));
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].speaker, SpeakerId::Founder);
        assert_eq!(specs[1].speaker, SpeakerId::Prospect);

        // Absurd thresholds are clamped.
        let specs = specs_from_rule(&timer_rule(2, LexicalSpeaker::User));
        assert_eq!(specs[0].run_min_secs, 30.0);
        let specs = specs_from_rule(&timer_rule(100_000, LexicalSpeaker::User));
        assert_eq!(specs[0].run_min_secs, 900.0);
    }

    #[test]
    fn non_timer_rules_produce_no_spec() {
        let mut r = timer_rule(180, LexicalSpeaker::User);
        r.timer_match = None;
        assert!(specs_from_rule(&r).is_empty());
    }

    #[test]
    fn specs_for_mode_prefers_the_modes_own_user_timer() {
        // A mode with its own user-side timer: no PACE-01, author's rule wins.
        let rules = vec![timer_rule(180, LexicalSpeaker::User)];
        let specs = specs_for_mode(Some(&rules), UniversalPacing::Standard);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].rule_id, "TT-01");

        // A counterpart-side timer coexists with the universal user one.
        let rules = vec![timer_rule(240, LexicalSpeaker::Counterpart)];
        let specs = specs_for_mode(Some(&rules), UniversalPacing::Standard);
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].rule_id, PACING_RULE_ID);
        assert_eq!(specs[1].rule_id, "TT-01");

        // An `Any` timer covers the user side, so PACE-01 stays out.
        let rules = vec![timer_rule(240, LexicalSpeaker::Any)];
        let specs = specs_for_mode(Some(&rules), UniversalPacing::Standard);
        assert_eq!(specs.len(), 2, "founder + prospect specs from the Any rule");
        assert!(specs.iter().all(|s| s.rule_id == "TT-01"));

        // No custom rules: just the universal spec.
        let specs = specs_for_mode(None, UniversalPacing::Standard);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].rule_id, PACING_RULE_ID);

        // No universal (General never reaches here, but the arm exists).
        let specs = specs_for_mode(None, UniversalPacing::None);
        assert!(specs.is_empty());
    }

    #[test]
    fn fundraising_gets_the_long_form_pacing_spec() {
        let specs = specs_for_mode(None, UniversalPacing::LongForm);
        assert_eq!(specs.len(), 1);
        let spec = &specs[0];
        // Same family id: debounce, dedup and telemetry treat pacing as
        // one rule regardless of mode.
        assert_eq!(spec.rule_id, PACING_RULE_ID);
        assert_eq!(spec.run_min_secs, FUNDRAISING_RUN_MIN);
        // Shape invariants, not exact ratios (they may be retuned): the
        // pitch-length threshold is at least double the conversational
        // one, with a slack window and a bounded engagement tolerance.
        assert!(spec.run_min_secs >= 2.0 * PACING_RUN_MIN);
        assert!(spec.window_secs > spec.run_min_secs);
        assert!(spec.other_max_secs >= 8.0 && spec.other_max_secs <= 20.0);
        assert!(spec.min_gap_secs >= PACING_MIN_GAP);

        // A ~7-minute unbroken ramble fires; a ~3.5-minute one (fine for
        // a pitch) does not.
        let ramble = monologue(420.0, 0.0);
        let n = check_timer(&ramble, spec, &mut None, 0.0, tracked_for(&ramble, spec), true).expect("ramble fires");
        assert_eq!(n.rule, PACING_RULE_ID);
        // Check-in framing: the ask is cheap even mid-good-pitch, which
        // is what makes an imprecise time threshold trustworthy.
        assert_eq!(
            n.text,
            "You've had the floor ~7 min. Pause — ask what questions they have."
        );
        let pitch = monologue(210.0, 0.0);
        assert!(check_timer(&pitch, spec, &mut None, 0.0, tracked_for(&pitch, spec), true).is_none());

        // A SUBSTANTIVE investor turn resets the floor-holding run — the
        // founder answering a minute-old question is not monopolizing,
        // even mid-pitch (this is the run semantics: the body's claim and
        // the trigger measure the same fact).
        let mut interjected = monologue(420.0, 0.0);
        interjected
            .recent
            .push(utt(350.0, 355.0, SpeakerId::Prospect, "and how big is the team"));
        assert!(check_timer(&interjected, spec, &mut None, 0.0, tracked_for(&interjected, spec), true).is_none());

        // Brief NON-substantive backchannel ("right", "mm-hmm") neither
        // resets the run nor blocks the fire inside the tolerance.
        let mut backchanneled = monologue(420.0, 0.0);
        backchanneled.recent.push(utt(350.0, 354.0, SpeakerId::Prospect, "right"));
        let n = check_timer(&backchanneled, spec, &mut None, 0.0, tracked_for(&backchanneled, spec), true).expect("still fires");
        assert_eq!(
            n.text,
            "You've had the floor ~7 min. Pause — ask what questions they have."
        );
    }

    #[test]
    fn custom_counterpart_timer_fires_on_their_monologue() {
        let specs = specs_from_rule(&timer_rule(120, LexicalSpeaker::Counterpart));
        let snap = monologue_by(SpeakerId::Prospect, 220.0, 0.0);
        let n = check_timer(&snap, &specs[0], &mut None, 0.0, tracked_for(&snap, &specs[0]), true).expect("should fire");
        assert_eq!(n.rule, "TT-01");
    }
}

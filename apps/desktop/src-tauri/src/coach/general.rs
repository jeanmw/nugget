//! Deterministic observer for General ("Listening") mode.
//!
//! Owns the structural rules that are computable without a model:
//! GEN-01 (talk-ratio, both directions), GEN-04 (no-questions stretch),
//! GEN-05 (wind-down) and GEN-06 (open loops at close). The two rules that
//! need semantic judgment (GEN-02/GEN-03) live in the LLM coach loop via
//! `prompts::general`; the open-loops/wind-down state comes from
//! `state::run_general_state_loop`.
//!
//! Everything is computed on TRANSCRIPT time (the latest utterance's
//! `t_end`), not wall clock, so a file-replay session behaves identically
//! to a live one. Quietness is enforced here at the source: each rule
//! fires once per episode (re-stating the same fact isn't a new
//! observation) — the `SurfaceGate` downstream is only an anti-burst
//! backstop. Observations are emitted into the same nudge channel the
//! coach loop uses, so gating, persistence, notifications and telemetry
//! counts all apply unchanged (same pattern as `coach::lexical`).

use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Mutex, Notify, RwLock};

use crate::coach::coach_loop::{GeneralSnapshot, Nudge, NudgeMsg, TranscriptBuffer};
use crate::coach::gate::{SurfaceGate, SurfaceTier};
use crate::coach::state::{AnyCallState, GeneralCallState, OpenLoopKind};
use crate::transcribe::{SpeakerId, Utterance};

pub(crate) const GENERAL_OBSERVER_TICK: Duration = Duration::from_secs(5);
/// Trailing transcript the observer needs: GEN-04's window plus slack.
const LOOKBACK_SECS: f64 = 660.0;
/// The observer never emits two of its own observations closer than this
/// (wall clock). An eligible rule is DEFERRED, not dropped — episode state
/// is only consumed on actual emission, so it re-attempts next tick. This
/// guarantees the downstream gate never discards a one-shot observation.
const MIN_EMIT_SPACING: Duration = Duration::from_secs(25);

// GEN-01a — monologue. ~58% voiced density over the window reads as
// continuously holding the floor (Deepgram spans under-count the gaps
// between utterances); OTHER_MAX tolerates backchannel ("mm-hmm", "right")
// that a since-last-utterance formulation would reset on.
const MONO_WINDOW: f64 = 240.0;
const MONO_USER_MIN: f64 = 140.0;
const MONO_OTHER_MAX: f64 = 12.0;
const MONO_REARM_OTHER: f64 = 20.0;
const MONO_MIN_GAP: f64 = 300.0;

// GEN-01b — inverse quiet. OTHER_MIN is load-bearing: it excludes dead
// air, pause gaps, and mic-only mono sessions (counterpart absent) — the
// fact "you haven't spoken" only means something while they have been.
const QUIET_WINDOW: f64 = 300.0;
const QUIET_USER_MAX: f64 = 10.0;
const QUIET_OTHER_MIN: f64 = 60.0;
const QUIET_REARM_USER: f64 = 15.0;
const QUIET_MIN_GAP: f64 = 300.0;

// GEN-04 — no questions from either side. The activity floor keeps a
// paused / mostly-silent stretch (screenshare, lunch gap) from counting
// as a question-less conversation.
const NOQ_WINDOW: f64 = 600.0;
const NOQ_MIN_ACTIVITY: f64 = 240.0;

// GEN-05 — wind-down. The planned-duration floor keeps a 10-minute call
// from getting a "~5 min left" at its halfway point.
const WRAP_REMAINING: f64 = 300.0;
const WRAP_MIN_PLANNED: f64 = 900.0;

// GEN-06 — open loops at close. The delay applies ONLY when eligibility
// came from the planned-time path (nothing urgent about "~5 min left");
// the cue path fires immediately — its triggering extraction pass already
// resolved what it could, and calls end 20-40s after a closing cue.
const GEN06_TIME_PATH_DELAY: f64 = 30.0;
const GEN06_MAX_ITEMS: usize = 2;

/// Lexical closing cues that force an immediate state-extraction tick so
/// `winding_down` doesn't wait out the 60s base cadence while the call is
/// ending. This is only a TRIGGER for extraction — the model still decides
/// `winding_down`, so a mid-call false positive costs one early extraction
/// pass, never a wrong nudge.
const WRAP_CUE_PATTERNS: &[&str] = &[
    "wrap up",
    "wrapping up",
    "let you go",
    "hard stop",
    "gotta run",
    "got to run",
    "have to run",
    "have to go",
    "got to go",
    "gotta go",
    "need to go",
    "have to head",
    "need to head",
    "should head",
    "another meeting",
    "next meeting",
    "running late",
    "out of time",
    "last thing before",
    "one last thing",
    "thanks for your time",
    "thank you for your time",
    "before we go",
    "i should go",
    "have to jump",
    "need to jump",
    "let's wrap",
];
const WRAP_NOTIFY_DEBOUNCE: Duration = Duration::from_secs(30);

// ── GEN-02/03 dwell backstop ────────────────────────────────────────
//
// The General coach prompt instructs the model to verify, from the
// transcript timestamps, that a question has had time to be answered
// before flagging it (45s for GEN-02, 20s for GEN-03). Dogfooding showed
// the model fires immediately anyway — timestamp arithmetic is a
// deterministic fact, and this mode's own design principle is that
// deterministic facts don't get delegated to a model. `run_coach_loop`
// calls this before surfacing a GEN-02/03 nudge; a premature one is
// dropped WITHOUT being recorded as recently-fired, so the model can
// legitimately re-flag the same question once it has aged.
//
// Conservative bias, accepted for the quietest mode: the check anchors on
// the NEWEST '?'-utterance by the relevant speaker, so when two questions
// are in flight a valid nudge about the older one may be suppressed; and
// a question Deepgram failed to punctuate drops the nudge entirely
// (nothing verifiable to anchor it to).

// Lowered 45/20 → 30/15 after dogfood round 3: the longer gates cleared
// answers-in-progress fine but felt sluggish live, and the mid-question
// protection now rests on the prompt's elaboration clause plus the
// clock-reset-on-new-question behavior, not on the constant. Keep these
// in sync with the numbers stated in the GEN-02/GEN-03 prompt sections.
pub(crate) const GEN02_MIN_QUESTION_AGE: f64 = 30.0;
pub(crate) const GEN03_MIN_QUESTION_AGE: f64 = 15.0;

/// Whether an utterance asks a question, tolerating Deepgram's unreliable
/// punctuation. Dogfood regression (2026-07-08, interview rerun): "what
/// languages, you're proficient in." was transcribed with a period, so the
/// '?'-only anchor stayed on an OLDER question and the 15s dwell gate
/// passed while the real question was seconds old — GEN-03 fired before
/// the counterpart could answer. Lexical openers make the anchor catch
/// unpunctuated questions; false positives only make the backstop MORE
/// conservative (a recent question-looking utterance delays the nudge,
/// which re-fires once genuinely aged).
pub(crate) fn utterance_asks_question(text: &str) -> bool {
    if text.contains('?') {
        return true;
    }
    let lower = text.to_lowercase();
    lower
        .split(['.', '!', '\u{2026}'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|sentence| {
            const OPENERS: [&str; 18] = [
                "what ", "how ", "why ", "when ", "where ", "who ", "which ", "do you",
                "does ", "did you", "are you", "is there", "can you", "could you",
                "would you", "will you", "have you", "tell me",
            ];
            OPENERS.iter().any(|o| sentence.starts_with(o))
        })
}

/// Computed by `TranscriptBuffer::question_recency()` under the same lock
/// as the coach prompt build, so "now" matches what the model saw.
pub(crate) struct QuestionRecency {
    /// t_end of the latest finalized utterance.
    pub latest_t_end: f64,
    /// t_end of the newest finalized counterpart utterance (any content) —
    /// the probe-hold's "is their thread still open" cursor.
    pub last_counterpart_utt_t: f64,
    /// t_end of the newest SUBSTANTIVE counterpart utterance (long enough
    /// to be a turn, not backchannel). The answer-grace check uses it to
    /// distinguish "founder still answering the question" from "the Q&A
    /// completed and the founder launched something new".
    pub last_substantive_counterpart_t: f64,
    /// t_end of the newest finalized counterpart utterance containing '?'.
    pub last_counterpart_question_t: Option<f64>,
    /// t_end of the newest finalized user utterance containing '?'.
    pub last_user_question_t: Option<f64>,
}

/// True when a nudge may surface. Rules other than GEN-02/GEN-03 pass
/// through untouched (their prompts don't make question-age claims).
pub(crate) fn dwell_backstop_ok(rule: &str, r: &QuestionRecency) -> bool {
    let (question_t, min_age) = match rule {
        "GEN-02" => (r.last_counterpart_question_t, GEN02_MIN_QUESTION_AGE),
        "GEN-03" => (r.last_user_question_t, GEN03_MIN_QUESTION_AGE),
        _ => return true,
    };
    match question_t {
        None => false,
        Some(qt) => r.latest_t_end - qt >= min_age,
    }
}

#[cfg(test)]
mod question_detection_tests {
    use super::utterance_asks_question;

    #[test]
    fn detects_unpunctuated_questions_by_opener() {
        // The exact dogfood utterance that slipped past the '?'-only anchor.
        assert!(utterance_asks_question("what languages, you're proficient in."));
        assert!(utterance_asks_question(
            "Oh, okay. Very cool. what languages are you proficient in."
        ));
        assert!(utterance_asks_question(
            "tell me a little bit more about why you want this job."
        ));
        assert!(utterance_asks_question("do you still write code by hand."));
        // '?' always counts, regardless of shape.
        assert!(utterance_asks_question("and the pricing?"));
    }

    #[test]
    fn statements_are_not_questions() {
        assert!(!utterance_asks_question("Oh, okay. Very cool. Very cool."));
        assert!(!utterance_asks_question(
            "You know, we have a pretty robust process."
        ));
        assert!(!utterance_asks_question("We do the work that matters."));
        assert!(!utterance_asks_question(
            "I really like working here. I think it's a great place to work."
        ));
    }
}

struct EpisodeState {
    last_fired_t: Option<f64>,
    armed: bool,
}

impl EpisodeState {
    fn new() -> Self {
        Self {
            last_fired_t: None,
            armed: true,
        }
    }
}

struct ObserverState {
    mono: EpisodeState,
    quiet: EpisodeState,
    noq: EpisodeState,
    /// Transcript time GEN-05 fired (either variant) — once per call.
    gen05_fired_t: Option<f64>,
    /// Whether GEN-05 fired via the planned-time path (drives GEN-06's delay).
    gen05_via_time: bool,
    gen06_fired: bool,
    last_emit_wall: Option<Instant>,
    /// Wrap-cue scan cursor (transcript time).
    wrap_scanned_t: f64,
    last_wrap_notify: Option<Instant>,
}

impl ObserverState {
    fn new() -> Self {
        Self {
            mono: EpisodeState::new(),
            quiet: EpisodeState::new(),
            noq: EpisodeState::new(),
            gen05_fired_t: None,
            gen05_via_time: false,
            gen06_fired: false,
            last_emit_wall: None,
            wrap_scanned_t: 0.0,
            last_wrap_notify: None,
        }
    }
}

/// `counterpart_captured`: whether the session's audio layout actually
/// captures the other party (stereo system-audio channel, or a diarized
/// file replay). When true, GEN-01a treats counterpart *silence* as the
/// reportable fact it is; when false (mic-only fallback), the rule stays
/// structurally silent unless the counterpart shows up in the transcript
/// anyway — otherwise every solo recording would be "a monologue".
pub async fn run_general_observer(
    buffer: Arc<Mutex<TranscriptBuffer>>,
    state: Arc<RwLock<AnyCallState>>,
    nudge_tx: mpsc::UnboundedSender<NudgeMsg>,
    wrap_cue_notify: Arc<Notify>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    counterpart_captured: bool,
    surface_gate: Arc<std::sync::Mutex<SurfaceGate>>,
) {
    let mut st = ObserverState::new();

    loop {
        tokio::select! {
            _ = tokio::time::sleep(GENERAL_OBSERVER_TICK) => {}
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("general observer cancelled");
                    return;
                }
            }
        }

        let snap = { buffer.lock().await.snapshot_for_general(LOOKBACK_SECS) };
        if snap.latest_t_end <= 0.0 {
            continue;
        }

        let gstate = {
            let s = state.read().await;
            match &*s {
                AnyCallState::General(g) => g.clone(),
                _ => {
                    tracing::error!("general observer received non-general state");
                    return;
                }
            }
        };

        // Wrap-cue fast path: new closing-cue utterance while the state
        // loop still thinks the call is mid-flight → force an extraction.
        if let Some(cue_t) = newest_wrap_cue_t(&snap.recent, st.wrap_scanned_t) {
            if !gstate.winding_down {
                let debounced = st
                    .last_wrap_notify
                    .is_some_and(|i| i.elapsed() < WRAP_NOTIFY_DEBOUNCE);
                if !debounced {
                    tracing::debug!(cue_t, "wrap cue heard — forcing state extraction tick");
                    wrap_cue_notify.notify_one();
                    st.last_wrap_notify = Some(Instant::now());
                }
            }
        }
        st.wrap_scanned_t = snap.latest_t_end;

        update_rearms(&snap, &mut st);

        // Deferral, not suppression: eligibility is state-derived, so a
        // skipped tick re-evaluates 5s later with nothing lost.
        if st
            .last_emit_wall
            .is_some_and(|last| last.elapsed() < MIN_EMIT_SPACING)
        {
            continue;
        }

        // Cross-stream deferral: MIN_EMIT_SPACING only spaces our own
        // emissions — a coach GEN-02/03 that surfaced seconds ago also
        // resets the shared gate, and emitting into a closed window DROPS
        // the nudge at the forwarder (dogfood: a fire-once GEN-06 was lost
        // exactly this way). Peek without recording; the forwarder's
        // admit_at stays authoritative. A nudge admitted between this peek
        // and our send could still shred us, but that window is sub-second
        // against a 20s floor.
        let gate_open = surface_gate
            .lock()
            .expect("surface gate mutex poisoned")
            .would_admit_uncapped(SurfaceTier::Normal, Instant::now());
        if !gate_open {
            continue;
        }

        if let Some(obs) = select_observation(&snap, &gstate, &mut st, counterpart_captured) {
            tracing::info!(rule = %obs.rule, text = %obs.text, "general observation");
            st.last_emit_wall = Some(Instant::now());
            let _ = nudge_tx.send(NudgeMsg::Live(obs));
        }
    }
}

/// Evaluate rules in priority order and return at most one observation.
/// Mutates episode state only for the rule that actually fires.
fn select_observation(
    snap: &GeneralSnapshot,
    gstate: &GeneralCallState,
    st: &mut ObserverState,
    counterpart_captured: bool,
) -> Option<Nudge> {
    if let Some(n) = check_gen06(snap, gstate, st) {
        return Some(n);
    }
    if let Some(n) = check_gen05(snap, gstate, st) {
        return Some(n);
    }
    if let Some(n) = check_gen01_monologue(snap, &mut st.mono, counterpart_captured) {
        return Some(n);
    }
    if let Some(n) = check_gen01_quiet(snap, &mut st.quiet) {
        return Some(n);
    }
    check_gen04(snap, &mut st.noq)
}

fn observation(emoji: &str, label: &str, text: String, rule: &str, t_anchor: f64) -> Nudge {
    Nudge {
        emoji: emoji.to_string(),
        label: label.to_string(),
        text,
        severity: "info".to_string(),
        rule: rule.to_string(),
        evidence_quote: String::new(),
        t_anchor,
        // General is exempt from the typed vocabulary — observations are
        // not coaching moves (see coach::nudge_type module docs).
        nudge_type: None,
    }
}

/// Voiced seconds for `speaker` after `from_t`, clamping utterances that
/// straddle the boundary. Shared with the all-modes timer observer
/// (`coach::timers`), which generalizes GEN-01a's mechanics.
pub(crate) fn speech_secs(recent: &[Utterance], speaker: SpeakerId, from_t: f64) -> f64 {
    recent
        .iter()
        .filter(|u| u.speaker == speaker && u.t_end > from_t)
        .map(|u| (u.t_end - u.t_start.max(from_t)).max(0.0))
        .sum()
}

/// Voiced seconds for everyone (Unknown included) after `from_t`.
fn total_speech_secs(recent: &[Utterance], from_t: f64) -> f64 {
    recent
        .iter()
        .filter(|u| u.t_end > from_t)
        .map(|u| (u.t_end - u.t_start.max(from_t)).max(0.0))
        .sum()
}

/// Deepgram runs with punctuate=true, so a spoken question reliably
/// carries a '?' in the finalized text.
fn has_question_since(recent: &[Utterance], from_t: f64) -> bool {
    recent
        .iter()
        .any(|u| u.t_end > from_t && u.text.contains('?'))
}

fn matches_wrap_cue(text: &str) -> bool {
    let lower = text.to_lowercase();
    WRAP_CUE_PATTERNS.iter().any(|p| lower.contains(p))
}

/// `t_end` of the newest utterance after `after_t` containing a closing cue.
fn newest_wrap_cue_t(recent: &[Utterance], after_t: f64) -> Option<f64> {
    recent
        .iter()
        .filter(|u| u.t_end > after_t && matches_wrap_cue(&u.text))
        .map(|u| u.t_end)
        .fold(None, |acc, t| Some(acc.map_or(t, |a: f64| a.max(t))))
}

/// Episode re-arms run every tick, independent of emission, so a deferred
/// tick can't miss the condition resetting.
fn update_rearms(snap: &GeneralSnapshot, st: &mut ObserverState) {
    if !st.mono.armed {
        if let Some(t) = st.mono.last_fired_t {
            if speech_secs(&snap.recent, SpeakerId::Prospect, t) >= MONO_REARM_OTHER {
                st.mono.armed = true;
            }
        }
    }
    if !st.quiet.armed {
        if let Some(t) = st.quiet.last_fired_t {
            if speech_secs(&snap.recent, SpeakerId::Founder, t) >= QUIET_REARM_USER {
                st.quiet.armed = true;
            }
        }
    }
    if !st.noq.armed {
        if let Some(t) = st.noq.last_fired_t {
            if has_question_since(&snap.recent, t) {
                st.noq.armed = true;
            }
        }
    }
}

/// GEN-01a: the user has held the floor for ~the whole window while the
/// other party said almost nothing. Requires the counterpart to be
/// capturable (stereo/replay) OR to have already appeared on the
/// transcript — a counterpart who is captured but silent is exactly what
/// this rule reports; one who isn't captured at all must not be.
fn check_gen01_monologue(
    snap: &GeneralSnapshot,
    st: &mut EpisodeState,
    counterpart_captured: bool,
) -> Option<Nudge> {
    let t = snap.latest_t_end;
    if t < MONO_WINDOW || !(counterpart_captured || snap.has_prospect_ever) || !st.armed {
        return None;
    }
    if st.last_fired_t.is_some_and(|last| t - last < MONO_MIN_GAP) {
        return None;
    }
    let from = t - MONO_WINDOW;
    if speech_secs(&snap.recent, SpeakerId::Founder, from) >= MONO_USER_MIN
        && speech_secs(&snap.recent, SpeakerId::Prospect, from) <= MONO_OTHER_MAX
    {
        st.last_fired_t = Some(t);
        st.armed = false;
        return Some(observation(
            "👂",
            "Talk ratio",
            "You've spoken ~4 min; they've said little.".to_string(),
            "GEN-01",
            t,
        ));
    }
    None
}

/// GEN-01b: the other party has carried the conversation for ~5 minutes
/// while the user said almost nothing.
fn check_gen01_quiet(snap: &GeneralSnapshot, st: &mut EpisodeState) -> Option<Nudge> {
    let t = snap.latest_t_end;
    if t < QUIET_WINDOW || !st.armed {
        return None;
    }
    if st.last_fired_t.is_some_and(|last| t - last < QUIET_MIN_GAP) {
        return None;
    }
    let from = t - QUIET_WINDOW;
    if speech_secs(&snap.recent, SpeakerId::Founder, from) <= QUIET_USER_MAX
        && speech_secs(&snap.recent, SpeakerId::Prospect, from) >= QUIET_OTHER_MIN
    {
        st.last_fired_t = Some(t);
        st.armed = false;
        return Some(observation(
            "👂",
            "Quiet",
            "You haven't spoken in ~5 minutes.".to_string(),
            "GEN-01",
            t,
        ));
    }
    None
}

/// GEN-04: a real back-and-forth (activity floor) with no question from
/// either side for the whole window.
fn check_gen04(snap: &GeneralSnapshot, st: &mut EpisodeState) -> Option<Nudge> {
    let t = snap.latest_t_end;
    if t < NOQ_WINDOW || !st.armed {
        return None;
    }
    let from = t - NOQ_WINDOW;
    if has_question_since(&snap.recent, from) {
        return None;
    }
    if total_speech_secs(&snap.recent, from) < NOQ_MIN_ACTIVITY {
        return None;
    }
    st.last_fired_t = Some(t);
    st.armed = false;
    Some(observation(
        "❓",
        "No questions",
        "No questions from either side in ~10 min.".to_string(),
        "GEN-04",
        t,
    ))
}

/// GEN-05: wind-down awareness. One fire per call across both variants —
/// "~5 min left" followed minutes later by "sounds like you're wrapping"
/// is exactly the double-tap the quietest mode must not do.
fn check_gen05(
    snap: &GeneralSnapshot,
    gstate: &GeneralCallState,
    st: &mut ObserverState,
) -> Option<Nudge> {
    if st.gen05_fired_t.is_some() {
        return None;
    }
    let t = snap.latest_t_end;
    if gstate.winding_down {
        st.gen05_fired_t = Some(t);
        st.gen05_via_time = false;
        return Some(observation(
            "⏱️",
            "Wind-down",
            "Sounds like you're wrapping up.".to_string(),
            "GEN-05",
            t,
        ));
    }
    if let Some(planned) = snap.planned_secs {
        if planned >= WRAP_MIN_PLANNED {
            let remaining = planned - t;
            if remaining > 0.0 && remaining <= WRAP_REMAINING {
                st.gen05_fired_t = Some(t);
                st.gen05_via_time = true;
                return Some(observation(
                    "⏱️",
                    "Wind-down",
                    format!("~5 min left of the planned {:.0} min.", planned / 60.0),
                    "GEN-05",
                    t,
                ));
            }
        }
    }
    None
}

/// GEN-06: at wind-down, surface what's still open. Outranks GEN-05 in
/// `select_observation` and consumes its slot — the composite is strictly
/// more useful than a bare "you're wrapping".
fn check_gen06(
    snap: &GeneralSnapshot,
    gstate: &GeneralCallState,
    st: &mut ObserverState,
) -> Option<Nudge> {
    if st.gen06_fired {
        return None;
    }
    let has_content = !gstate.next_step_agreed || gstate.unresolved().next().is_some();
    if !has_content {
        return None;
    }
    let t = snap.latest_t_end;
    let cue_eligible = gstate.winding_down;
    let time_eligible = st.gen05_via_time
        && st
            .gen05_fired_t
            .is_some_and(|ft| t - ft >= GEN06_TIME_PATH_DELAY);
    if !(cue_eligible || time_eligible) {
        return None;
    }
    st.gen06_fired = true;
    if st.gen05_fired_t.is_none() {
        st.gen05_fired_t = Some(t);
    }
    Some(observation(
        "📌",
        "Open loops",
        compose_gen06_text(gstate),
        "GEN-06",
        t,
    ))
}

/// Next-step clause first, then unresolved requests (what the other party
/// is waiting on), then unresolved commitments; capped with an overflow
/// count so the text stays glanceable.
fn compose_gen06_text(gstate: &GeneralCallState) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !gstate.next_step_agreed {
        parts.push("no next step set".to_string());
    }

    let requests = gstate
        .unresolved()
        .filter(|l| l.kind == OpenLoopKind::Request);
    let commitments = gstate
        .unresolved()
        .filter(|l| l.kind == OpenLoopKind::Commitment);

    let mut included = 0usize;
    for l in requests.chain(commitments) {
        if included == GEN06_MAX_ITEMS {
            break;
        }
        match l.kind {
            OpenLoopKind::Request => parts.push(format!("they asked about {} (open)", l.text)),
            OpenLoopKind::Commitment => parts.push(format!("you promised {} (open)", l.text)),
        }
        included += 1;
    }

    let leftover = gstate.unresolved().count().saturating_sub(included);
    if leftover > 0 {
        parts.push(format!("+{leftover} more open"));
    }

    format!("Before you wrap: {}.", parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coach::state::{GeneralCallStatePatch, NewOpenLoop};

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

    fn snapshot(recent: Vec<Utterance>, planned_secs: Option<f64>) -> GeneralSnapshot {
        let latest_t_end = recent.iter().map(|u| u.t_end).fold(0.0, f64::max);
        let has_founder_ever = recent.iter().any(|u| u.speaker == SpeakerId::Founder);
        let has_prospect_ever = recent.iter().any(|u| u.speaker == SpeakerId::Prospect);
        GeneralSnapshot {
            recent,
            latest_t_end,
            planned_secs,
            has_founder_ever,
            has_prospect_ever,
        }
    }

    /// Founder monologue from `from` to `to` with the prospect present
    /// earlier (so has_prospect_ever holds) plus optional backchannel.
    fn monologue_snapshot(backchannel_secs: f64) -> GeneralSnapshot {
        let mut utts = vec![utt(0.0, 5.0, SpeakerId::Prospect, "hi, good to see you")];
        // Founder speaks 20s of every 30s block from t=60 → t=300 (dense).
        let mut t = 60.0;
        while t < 300.0 {
            utts.push(utt(t, t + 25.0, SpeakerId::Founder, "so the way this works"));
            t += 30.0;
        }
        if backchannel_secs > 0.0 {
            utts.push(utt(
                200.0,
                200.0 + backchannel_secs,
                SpeakerId::Prospect,
                "mm-hmm right",
            ));
        }
        snapshot(utts, None)
    }

    fn general_state(
        loops: Vec<(OpenLoopKind, &str)>,
        next_step: bool,
        winding_down: bool,
    ) -> GeneralCallState {
        let mut s = GeneralCallState::default();
        s.merge(&GeneralCallStatePatch {
            add: loops
                .into_iter()
                .map(|(kind, text)| NewOpenLoop {
                    kind,
                    text: text.to_string(),
                })
                .collect(),
            next_step_agreed: Some(next_step),
            winding_down: Some(winding_down),
            ..Default::default()
        });
        s
    }

    // ── GEN-01a monologue ──

    #[test]
    fn gen01a_fires_on_monologue_with_backchannel_tolerance() {
        let snap = monologue_snapshot(8.0); // 8s of "mm-hmm" doesn't save it
        let mut st = EpisodeState::new();
        let n = check_gen01_monologue(&snap, &mut st, false).expect("should fire");
        assert_eq!(n.rule, "GEN-01");
        assert_eq!(n.severity, "info");
        assert!(!st.armed, "episode consumed");
    }

    #[test]
    fn gen01a_blocked_when_other_party_engaged() {
        let mut snap = monologue_snapshot(0.0);
        snap.recent
            .push(utt(250.0, 270.0, SpeakerId::Prospect, "well let me explain"));
        let mut st = EpisodeState::new();
        assert!(check_gen01_monologue(&snap, &mut st, true).is_none());
    }

    #[test]
    fn gen01a_counterpart_guard_is_layout_aware() {
        // Too early in the call — blocked regardless of layout.
        let early = snapshot(
            vec![
                utt(0.0, 5.0, SpeakerId::Prospect, "hi"),
                utt(5.0, 100.0, SpeakerId::Founder, "long intro"),
            ],
            None,
        );
        let mut st = EpisodeState::new();
        assert!(check_gen01_monologue(&early, &mut st, true).is_none());

        // A counterpart who is CAPTURED but has said nothing all call is
        // exactly what GEN-01a reports — the dogfood regression: a 5-min
        // opening monologue on a stereo call must fire even though the
        // other side hasn't produced a single utterance yet.
        let mut solo = monologue_snapshot(0.0);
        solo.recent.retain(|u| u.speaker != SpeakerId::Prospect);
        solo.has_prospect_ever = false;
        let mut st = EpisodeState::new();
        assert!(
            check_gen01_monologue(&solo, &mut st, true).is_some(),
            "stereo: silent counterpart must not suppress the monologue fact"
        );

        // Mic-only capture (counterpart never on the transcript AND not
        // capturable): structurally silent, however long the user talks —
        // a solo recording is not a monologue at anyone.
        let mut st = EpisodeState::new();
        assert!(check_gen01_monologue(&solo, &mut st, false).is_none());
    }

    #[test]
    fn gen01a_rearms_only_after_counterpart_speech_and_min_gap() {
        let snap = monologue_snapshot(0.0);
        let mut st = ObserverState::new();
        assert!(check_gen01_monologue(&snap, &mut st.mono, true).is_some());
        assert!(!st.mono.armed);

        // Counterpart speaks 25s after the fire → re-arms.
        let mut snap2 = monologue_snapshot(0.0);
        snap2
            .recent
            .push(utt(310.0, 335.0, SpeakerId::Prospect, "so from our side"));
        snap2.latest_t_end = 335.0;
        update_rearms(&snap2, &mut st);
        assert!(st.mono.armed, "20s+ of counterpart speech re-arms");

        // But the 300s min gap still blocks an immediate second fire.
        assert!(check_gen01_monologue(&snap2, &mut st.mono, true).is_none());
    }

    // ── GEN-01b quiet ──

    #[test]
    fn gen01b_fires_when_user_silent_and_other_carries() {
        let utts = vec![
            utt(0.0, 4.0, SpeakerId::Founder, "tell me everything"),
            utt(10.0, 150.0, SpeakerId::Prospect, "so it started when"),
            utt(160.0, 320.0, SpeakerId::Prospect, "and then we moved to"),
        ];
        let snap = snapshot(utts, None);
        let mut st = EpisodeState::new();
        let n = check_gen01_quiet(&snap, &mut st).expect("should fire");
        assert_eq!(n.text, "You haven't spoken in ~5 minutes.");
    }

    #[test]
    fn gen01b_blocked_on_dead_air() {
        // A long pause gap: nobody spoke in the window. "You haven't
        // spoken" is only meaningful while THEY have been speaking.
        let utts = vec![
            utt(0.0, 4.0, SpeakerId::Founder, "let me share my screen"),
            utt(5.0, 10.0, SpeakerId::Prospect, "sure"),
            utt(600.0, 605.0, SpeakerId::Prospect, "looks good"),
        ];
        let snap = snapshot(utts, None);
        let mut st = EpisodeState::new();
        assert!(check_gen01_quiet(&snap, &mut st).is_none());
    }

    // ── GEN-04 no questions ──

    fn statement_exchange(from: f64, to: f64) -> Vec<Utterance> {
        let mut utts = Vec::new();
        let mut t = from;
        let mut founder = true;
        while t < to {
            let speaker = if founder {
                SpeakerId::Founder
            } else {
                SpeakerId::Prospect
            };
            utts.push(utt(t, t + 15.0, speaker, "and that is how it went"));
            founder = !founder;
            t += 20.0;
        }
        utts
    }

    #[test]
    fn gen04_fires_on_questionless_stretch_with_activity() {
        let snap = snapshot(statement_exchange(0.0, 640.0), None);
        let mut st = EpisodeState::new();
        let n = check_gen04(&snap, &mut st).expect("should fire");
        assert_eq!(n.rule, "GEN-04");
    }

    #[test]
    fn gen04_blocked_by_any_question_or_low_activity() {
        // One question anywhere in the window blocks it.
        let mut utts = statement_exchange(0.0, 640.0);
        utts.push(utt(300.0, 303.0, SpeakerId::Prospect, "how does that work?"));
        let snap = snapshot(utts, None);
        let mut st = EpisodeState::new();
        assert!(check_gen04(&snap, &mut st).is_none());

        // A mostly-silent window (pause / screenshare) doesn't count as a
        // question-less conversation.
        let sparse = vec![
            utt(0.0, 10.0, SpeakerId::Founder, "here is the demo"),
            utt(620.0, 630.0, SpeakerId::Prospect, "nice"),
        ];
        let snap = snapshot(sparse, None);
        assert!(check_gen04(&snap, &mut st).is_none());
    }

    #[test]
    fn gen04_rearms_only_after_a_later_question() {
        let snap = snapshot(statement_exchange(0.0, 640.0), None);
        let mut st = ObserverState::new();
        assert!(check_gen04(&snap, &mut st.noq).is_some());
        assert!(!st.noq.armed);

        // More question-less talk: still disarmed — one nudge per stretch.
        let snap2 = snapshot(statement_exchange(0.0, 900.0), None);
        update_rearms(&snap2, &mut st);
        assert!(!st.noq.armed);

        // A question appears after the fire → re-arms.
        let mut utts = statement_exchange(0.0, 900.0);
        utts.push(utt(700.0, 703.0, SpeakerId::Founder, "what do you think?"));
        let snap3 = snapshot(utts, None);
        update_rearms(&snap3, &mut st);
        assert!(st.noq.armed);
    }

    // ── GEN-05 wind-down ──

    #[test]
    fn gen05_time_variant_fires_once_inside_window() {
        let utts = vec![utt(1500.0, 1520.0, SpeakerId::Prospect, "and another thing")];
        let snap = snapshot(utts, Some(1800.0));
        let mut st = ObserverState::new();
        let gstate = GeneralCallState::default();
        let n = check_gen05(&snap, &gstate, &mut st).expect("should fire");
        assert_eq!(n.text, "~5 min left of the planned 30 min.");
        assert!(st.gen05_via_time);
        // Never twice.
        assert!(check_gen05(&snap, &gstate, &mut st).is_none());
    }

    #[test]
    fn gen05_time_variant_needs_a_long_enough_plan_and_a_plan_at_all() {
        let mut st = ObserverState::new();
        let gstate = GeneralCallState::default();
        // 10-minute planned call: never a "~5 min left" at the halfway point.
        let snap = snapshot(
            vec![utt(350.0, 360.0, SpeakerId::Founder, "next topic")],
            Some(600.0),
        );
        assert!(check_gen05(&snap, &gstate, &mut st).is_none());
        // No plan (file sessions): time variant structurally silent.
        let snap = snapshot(
            vec![utt(1500.0, 1520.0, SpeakerId::Founder, "next topic")],
            None,
        );
        assert!(check_gen05(&snap, &gstate, &mut st).is_none());
        // Window already passed: the moment is gone, stay silent.
        let snap = snapshot(
            vec![utt(1900.0, 1910.0, SpeakerId::Founder, "running over")],
            Some(1800.0),
        );
        assert!(check_gen05(&snap, &gstate, &mut st).is_none());
    }

    #[test]
    fn gen05_cue_variant_fires_on_winding_down() {
        let snap = snapshot(
            vec![utt(900.0, 905.0, SpeakerId::Prospect, "this was great")],
            None,
        );
        let mut st = ObserverState::new();
        let gstate = general_state(vec![], true, true);
        let n = check_gen05(&snap, &gstate, &mut st).expect("should fire");
        assert_eq!(n.text, "Sounds like you're wrapping up.");
        assert!(!st.gen05_via_time);
    }

    // ── GEN-06 open loops ──

    #[test]
    fn gen06_composes_the_spec_example_verbatim() {
        let gstate = general_state(vec![(OpenLoopKind::Request, "pricing")], false, true);
        assert_eq!(
            compose_gen06_text(&gstate),
            "Before you wrap: no next step set · they asked about pricing (open)."
        );
    }

    #[test]
    fn gen06_caps_items_and_counts_overflow() {
        let gstate = general_state(
            vec![
                (OpenLoopKind::Commitment, "send the deck"),
                (OpenLoopKind::Request, "pricing"),
                (OpenLoopKind::Request, "case study"),
                (OpenLoopKind::Commitment, "intro to Sam"),
            ],
            true,
            true,
        );
        let text = compose_gen06_text(&gstate);
        // Requests outrank commitments; two items max; the rest counted.
        assert_eq!(
            text,
            "Before you wrap: they asked about pricing (open) · they asked about case study (open) · +2 more open."
        );
    }

    #[test]
    fn gen06_cue_path_fires_immediately_and_consumes_gen05() {
        let snap = snapshot(
            vec![utt(900.0, 905.0, SpeakerId::Prospect, "gotta run")],
            None,
        );
        let mut st = ObserverState::new();
        let gstate = general_state(vec![(OpenLoopKind::Request, "pricing")], false, true);
        let n = select_observation(&snap, &gstate, &mut st, true).expect("should fire");
        assert_eq!(n.rule, "GEN-06", "GEN-06 outranks GEN-05 on the same tick");
        assert!(st.gen06_fired);
        assert!(
            st.gen05_fired_t.is_some(),
            "GEN-05 slot consumed — no bare 'wrapping up' after the composite"
        );
        // Once per call.
        assert!(check_gen06(&snap, &gstate, &mut st).is_none());
    }

    #[test]
    fn gen06_time_path_waits_thirty_seconds() {
        let mut st = ObserverState::new();
        let gstate = general_state(vec![(OpenLoopKind::Request, "pricing")], false, false);

        // GEN-05 fires on the time path at t=1500.
        let snap = snapshot(
            vec![utt(1490.0, 1500.0, SpeakerId::Founder, "moving on")],
            Some(1800.0),
        );
        assert_eq!(
            select_observation(&snap, &gstate, &mut st, false).map(|n| n.rule),
            Some("GEN-05".to_string())
        );

        // 10s later: still inside the delay.
        let snap = snapshot(
            vec![utt(1505.0, 1510.0, SpeakerId::Founder, "one more point")],
            Some(1800.0),
        );
        assert!(check_gen06(&snap, &gstate, &mut st).is_none());

        // 35s later: fires.
        let snap = snapshot(
            vec![utt(1530.0, 1536.0, SpeakerId::Founder, "as I was saying")],
            Some(1800.0),
        );
        assert!(check_gen06(&snap, &gstate, &mut st).is_some());
    }

    #[test]
    fn gen06_silent_when_everything_is_closed() {
        let snap = snapshot(
            vec![utt(900.0, 905.0, SpeakerId::Prospect, "gotta run")],
            None,
        );
        let mut st = ObserverState::new();
        // Next step agreed, no unresolved loops → nothing to surface; the
        // bare GEN-05 cue nudge fires instead.
        let mut gstate = general_state(vec![(OpenLoopKind::Request, "pricing")], true, true);
        gstate.open_loops[0].resolved = true;
        let n =
            select_observation(&snap, &gstate, &mut st, true).expect("GEN-05 should still fire");
        assert_eq!(n.rule, "GEN-05");
    }

    // ── wrap cues ──

    #[test]
    fn wrap_cues_match_closings_not_midcall_requests() {
        for cue in [
            "Well, I should let you go.",
            "I've got a hard stop at 2.",
            "Thanks for your time today!",
            "Let's wrap up here.",
            // The dogfood miss: this exact phrasing waited out the 60s
            // state tick because the lexicon only knew "run"/"jump".
            "I kinda have to go right now.",
            "I have another meeting.",
            "I need to go in a minute.",
            "Sorry, I'm running late for my next thing.",
        ] {
            assert!(matches_wrap_cue(cue), "should match: {cue}");
        }
        for not_cue in [
            "Could you send over the deck?",
            "We spend a lot of time on this.",
            "Let me walk you through the timeline.",
            "We should go deeper on that point.",
        ] {
            assert!(!matches_wrap_cue(not_cue), "should not match: {not_cue}");
        }
    }

    #[test]
    fn newest_wrap_cue_respects_scan_cursor() {
        let utts = vec![
            utt(100.0, 103.0, SpeakerId::Prospect, "I should let you go"),
            utt(200.0, 204.0, SpeakerId::Prospect, "anyway, gotta run"),
        ];
        assert_eq!(newest_wrap_cue_t(&utts, 0.0), Some(204.0));
        assert_eq!(newest_wrap_cue_t(&utts, 150.0), Some(204.0));
        assert_eq!(newest_wrap_cue_t(&utts, 204.0), None);
    }

    // ── GEN-02/03 dwell backstop ──

    #[test]
    fn dwell_backstop_enforces_question_age() {
        // The dogfood misfire: GEN-02 emitted immediately after their
        // question — zero elapsed. Must be dropped.
        let fresh = QuestionRecency {
            latest_t_end: 302.0,
            last_counterpart_utt_t: 302.0,
            last_substantive_counterpart_t: 302.0,
            last_counterpart_question_t: Some(300.0),
            last_user_question_t: Some(100.0),
        };
        assert!(!dwell_backstop_ok("GEN-02", &fresh));
        // Just under the 30s floor: still dropped. At the floor: allowed.
        let almost = QuestionRecency {
            latest_t_end: 329.0,
            last_counterpart_utt_t: 329.0,
            last_substantive_counterpart_t: 329.0,
            last_counterpart_question_t: Some(300.0),
            last_user_question_t: Some(100.0),
        };
        assert!(!dwell_backstop_ok("GEN-02", &almost));
        let aged = QuestionRecency {
            latest_t_end: 330.0,
            last_counterpart_utt_t: 330.0,
            last_substantive_counterpart_t: 330.0,
            last_counterpart_question_t: Some(300.0),
            last_user_question_t: Some(100.0),
        };
        assert!(dwell_backstop_ok("GEN-02", &aged));

        // GEN-03 keys on the USER's newest question with a 15s floor.
        let fresh_user = QuestionRecency {
            latest_t_end: 110.0,
            last_counterpart_utt_t: 110.0,
            last_substantive_counterpart_t: 110.0,
            last_counterpart_question_t: None,
            last_user_question_t: Some(100.0),
        };
        assert!(!dwell_backstop_ok("GEN-03", &fresh_user));
        let aged_user = QuestionRecency {
            latest_t_end: 115.0,
            last_counterpart_utt_t: 115.0,
            last_substantive_counterpart_t: 115.0,
            last_counterpart_question_t: None,
            last_user_question_t: Some(100.0),
        };
        assert!(dwell_backstop_ok("GEN-03", &aged_user));
    }

    #[test]
    fn dwell_backstop_drops_unverifiable_and_ignores_other_rules() {
        let no_questions = QuestionRecency {
            latest_t_end: 500.0,
            last_counterpart_utt_t: 500.0,
            last_substantive_counterpart_t: 500.0,
            last_counterpart_question_t: None,
            last_user_question_t: None,
        };
        // No '?' on record from the relevant speaker → nothing verifiable
        // to anchor the claim to → quiet bias, drop.
        assert!(!dwell_backstop_ok("GEN-02", &no_questions));
        assert!(!dwell_backstop_ok("GEN-03", &no_questions));
        // Every other mode's rules pass through untouched.
        assert!(dwell_backstop_ok("pitching", &no_questions));
        assert!(dwell_backstop_ok("VC-01", &no_questions));
    }

    // ── observation shape ──

    #[test]
    fn observations_are_factual_info_severity_and_within_length() {
        let gstate = general_state(vec![(OpenLoopKind::Request, "pricing")], false, true);
        let samples = vec![
            observation("👂", "Talk ratio", "You've spoken ~4 min; they've said little.".into(), "GEN-01", 1.0),
            observation("👂", "Quiet", "You haven't spoken in ~5 minutes.".into(), "GEN-01", 1.0),
            observation("❓", "No questions", "No questions from either side in ~10 min.".into(), "GEN-04", 1.0),
            observation("⏱️", "Wind-down", "Sounds like you're wrapping up.".into(), "GEN-05", 1.0),
            observation("📌", "Open loops", compose_gen06_text(&gstate), "GEN-06", 1.0),
        ];
        for n in samples {
            assert_eq!(n.severity, "info");
            assert!(
                n.text.split_whitespace().count() <= 15,
                "'{}' exceeds 15 words",
                n.text
            );
            let lower = n.text.to_lowercase();
            for imperative in ["you should", "make sure", "try to", "stop ", "ask them"] {
                assert!(
                    !lower.contains(imperative),
                    "'{}' contains imperative phrasing: {imperative}",
                    n.text
                );
            }
        }
    }
}

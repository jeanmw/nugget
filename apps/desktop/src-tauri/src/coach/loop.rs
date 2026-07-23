use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};

use crate::backend;
use crate::transcribe::{SpeakerId, Utterance};

pub(crate) const COACH_TICK: Duration = Duration::from_secs(12);
/// Until the first nudge of the session fires, poll at this faster cadence so
/// an important opening moment (a pitch, an accepted compliment, a buried
/// answer) surfaces promptly instead of waiting a full 12s tick. Selectivity
/// is enforced by the prompt + the SurfaceGate — which always admits the very
/// first item — so early polls stay quiet during rapport and only a genuinely
/// flag-worthy opening produces a nudge. Once the first nudge fires we settle
/// to COACH_TICK.
const FIRST_NUDGE_TICK: Duration = Duration::from_secs(5);
/// Cap the fast cadence to roughly the opening minute (12 × 5s) so a call that
/// never earns a nudge doesn't poll fast for its whole duration.
const MAX_FIRST_NUDGE_FAST_POLLS: u32 = 12;
const ROLLING_WINDOW_SECS: f64 = 90.0;
/// Fallback when no model is provided by the caller. In practice the
/// orchestrator passes a user-configured model from settings.json, so
/// this only fires on first run before the user opens Settings.
pub const DEFAULT_COACH_MODEL: &str = "claude-haiku-4-5";

pub use crate::coach::prompts::discovery::COACH_SYSTEM_PROMPT as SYSTEM_PROMPT;

/// Nudge emitted by the coach loop when a discovery flag is detected.
///
/// `t_anchor` is the transcript timestamp (seconds) the nudge is about —
/// normally the `t_end` of the utterance whose text matches
/// `evidence_quote`, or the `t_end` of the latest utterance in the new
/// (just-scanned) section as a fallback. The UI uses it to land the
/// highlight on the right line even when model latency delays arrival.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Nudge {
    pub emoji: String,
    /// Short 1–3 word category prefix shown in front of `text` on the card
    /// (e.g. "Pitching", "Dig deeper", "Compliment"). Helps the founder
    /// classify the nudge in a glance. `#[serde(default)]` so older
    /// persisted nudges that pre-date the field still deserialize.
    #[serde(default)]
    pub label: String,
    pub text: String,
    /// Derived tier string for rendering ("critical" | "suggestion" |
    /// "warn" | "info"). No longer model-authored for typed modes — the
    /// model's self-label carried no signal (96% "critical") and
    /// `TypingPolicy::apply` overwrites it — but the JSON field still
    /// deserializes leniently for older prompts and stored rows.
    #[serde(default)]
    pub severity: String,
    pub rule: String,
    pub evidence_quote: String,
    #[serde(default)]
    pub t_anchor: f64,
    /// Typed-vocabulary slug ("pacing" | "commit" | "pin" | "unanswered"
    /// | "flag"), stamped by `TypingPolicy` / deterministic sources.
    /// `None` for General observations, lexical count-updates and legacy
    /// rows.
    #[serde(default)]
    pub nudge_type: Option<String>,
}

/// Message on the shared nudge channel. `Live` flows through the surface
/// gate and (if admitted) the UI; `Suppressed` is a loop-level state-mask
/// drop that must still PERSIST (flagged with its reason slug, never
/// emitted) — the review's post-call advice surface. Without this, the
/// "nothing evaporates" contract held for guidance cards and gate drops
/// but nudges masked during a demo/wind-down vanished without a row
/// (2026-07-23: the phase mask ate the call's best "Stop. Ask…" bodies
/// invisibly).
pub enum NudgeMsg {
    Live(Nudge),
    Suppressed(Nudge, &'static str),
}

/// Speaker ratio stats emitted alongside each coach tick.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeakerStats {
    pub founder_ratio: f64,
    pub total_seconds: f64,
}

/// Per-session context the orchestrator installs on the buffer at
/// session start. Read-only from the coach/guidance side — they just
/// inject it into the user prompt each tick. Empty/None fields are
/// silently omitted from the prompt.
#[derive(Debug, Clone, Default)]
pub struct SessionContext {
    pub call_plan: Vec<String>,
    /// Wall-clock instant the session started (for pacing math).
    /// None when the buffer hasn't been given a session context yet
    /// (pre-start, tests, file sessions without pacing).
    pub session_start: Option<std::time::Instant>,
    /// Expected call length from the pre-call dialog. When None, the
    /// coach doesn't get a `## Pacing` block — no nudging on time.
    pub planned_duration: Option<std::time::Duration>,
}

/// Shared transcript buffer that the orchestrator appends to and the coach reads from.
pub struct TranscriptBuffer {
    utterances: Vec<Utterance>,
    last_coached_len: usize,
    context: SessionContext,
    /// Display token for the user's own (mic) channel. Defaults to the
    /// historical `FOUNDER`; evaluator-seat custom modes override it.
    founder_label: String,
    /// Display token for the counterpart channel. Defaults to `PROSPECT`;
    /// fundraising uses `INVESTOR`, custom modes use their own label.
    prospect_label: String,
}

impl TranscriptBuffer {
    pub fn new() -> Self {
        Self {
            utterances: Vec::new(),
            last_coached_len: 0,
            context: SessionContext::default(),
            founder_label: "FOUNDER".to_string(),
            prospect_label: "PROSPECT".to_string(),
        }
    }

    pub fn set_founder_label(&mut self, label: impl Into<String>) {
        self.founder_label = label.into();
    }

    pub fn set_prospect_label(&mut self, label: impl Into<String>) {
        self.prospect_label = label.into();
    }

    /// Whether this transcript has ≥2 distinct remote speakers, so the
    /// counterpart lines should be numbered (PROSPECT 1 / PROSPECT 2).
    fn multi_remote(&self) -> bool {
        crate::transcribe::has_multiple_remotes(self.utterances.iter().map(|u| u.remote_label))
    }

    /// The line tag for one utterance: founder/unknown as-is, counterpart
    /// numbered only when the call has multiple remotes (see `multi_remote`).
    fn speaker_label(&self, u: &Utterance, multi_remote: bool) -> String {
        match u.speaker {
            SpeakerId::Founder => self.founder_label.clone(),
            SpeakerId::Prospect => {
                crate::transcribe::counterpart_label(&self.prospect_label, u.remote_label, multi_remote)
            }
            SpeakerId::Unknown => "UNKNOWN".to_string(),
        }
    }

    pub fn set_context(&mut self, context: SessionContext) {
        self.context = context;
    }

    pub fn push(&mut self, u: Utterance) {
        self.utterances.push(u);
    }

    /// Seed the buffer with a resumed session's prior transcript and mark all
    /// of it already-coached. The coach loop only flags utterances at indices
    /// `>= last_coached_len` (see `build_coach_prompt`'s `new_after` split), so
    /// advancing the cursor past the whole preload guarantees the earlier
    /// conversation is supplied as CONTEXT for continuity but is never re-
    /// flagged as fresh violations. Call once, before the loops spawn, on an
    /// otherwise-empty buffer.
    pub fn seed_prior(&mut self, prior: Vec<Utterance>) {
        self.utterances.extend(prior);
        self.last_coached_len = self.utterances.len();
    }

    /// Clones of all finalized utterances — the live classifier's input
    /// snapshot (only finals are ever pushed, but filter defensively so a
    /// future interim-push can't leak into classification).
    pub fn snapshot_finalized(&self) -> Vec<Utterance> {
        self.utterances
            .iter()
            .filter(|u| u.is_final)
            .cloned()
            .collect()
    }

    /// `(finalized count, last finalized t_end, counterpart has spoken)` —
    /// the live selector's attempt-gate scalars, computed without cloning
    /// the transcript. The full [`Self::snapshot_finalized`] clone happens
    /// only on the minority of ticks where an attempt actually fires.
    pub fn finalized_overview(&self) -> (usize, f64, bool) {
        let mut count = 0usize;
        let mut last_t_end = 0.0f64;
        let mut counterpart_seen = false;
        for u in &self.utterances {
            if !u.is_final {
                continue;
            }
            count += 1;
            last_t_end = u.t_end;
            if u.speaker == SpeakerId::Prospect {
                counterpart_seen = true;
            }
        }
        (count, last_t_end, counterpart_seen)
    }

    /// Render the founder's pre-call question plan as a markdown block
    /// for injection into the user prompt. Returns None when the plan
    /// is empty so the caller can skip the header entirely.
    fn plan_block(&self) -> Option<String> {
        if self.context.call_plan.is_empty() {
            return None;
        }
        let mut out = String::from(
            "## Questions the founder wants to cover in THIS call\n\
             Prefer nudging toward uncovered items over generic suggestions. \
             Do NOT treat the list as rigid — if the conversation opens a more \
             load-bearing thread, stay on it. Count a question as covered only \
             when the prospect gave a concrete past-behavior answer, not just \
             polite acknowledgement.\n",
        );
        for (i, q) in self.context.call_plan.iter().enumerate() {
            out.push_str(&format!("{}. {q}\n", i + 1));
        }
        Some(out.trim_end().to_string())
    }

    /// Render the `## Pacing` block when the founder set an expected
    /// duration. Returns None when no duration is set, so the coach
    /// never gets time context on calls where the founder didn't ask
    /// for it. Also None before the buffer has a session_start anchor.
    fn pacing_block(&self) -> Option<String> {
        let planned = self.context.planned_duration?;
        let started = self.context.session_start?;
        let elapsed = started.elapsed();
        let planned_sec = planned.as_secs() as i64;
        let elapsed_sec = elapsed.as_secs() as i64;
        let remaining_sec = (planned_sec - elapsed_sec).max(0);
        let plan_size = self.context.call_plan.len();
        let plan_line = if plan_size > 0 {
            format!("- questions on the plan: {plan_size}\n")
        } else {
            String::new()
        };
        Some(format!(
            "## Pacing\n\
             - planned: {:.0} min\n\
             - elapsed: {:.0} min\n\
             - remaining: {:.0} min\n\
             {plan_line}\
             Use this only to make sure key items get covered. Emit at most \
             ONE pacing-flavored suggestion per call: when <20% of the \
             planned time remains AND plan items look uncovered, you may \
             gently suggest wrapping the current thread to move on. Otherwise \
             do not mention time.",
            planned_sec as f64 / 60.0,
            elapsed_sec as f64 / 60.0,
            remaining_sec as f64 / 60.0,
        ))
    }

    /// True if new finalized utterances arrived since last coach tick.
    pub fn has_new_content(&self) -> bool {
        self.utterances.len() > self.last_coached_len
    }

    /// Finalized utterances within the rolling window.
    fn rolling_window(&self) -> Vec<&Utterance> {
        let latest_t = self.utterances.last().map(|u| u.t_end).unwrap_or(0.0);
        let cutoff = (latest_t - ROLLING_WINDOW_SECS).max(0.0);

        self.utterances
            .iter()
            .filter(|u| u.is_final && u.t_end >= cutoff)
            .collect()
    }

    /// Build the user prompt from the rolling window.
    fn build_user_prompt(&self) -> String {
        let window = self.rolling_window();
        if window.is_empty() {
            return String::new();
        }

        let mut lines = Vec::with_capacity(window.len() + 8);
        if let Some(plan_block) = self.plan_block() {
            lines.push(plan_block);
            lines.push(String::new());
        }
        if let Some(pacing_block) = self.pacing_block() {
            lines.push(pacing_block);
            lines.push(String::new());
        }
        lines.push("## Recent transcript (rolling ~90s window)".to_string());

        let mut founder_duration = 0.0_f64;
        let mut prospect_duration = 0.0_f64;
        let multi_remote = self.multi_remote();

        for u in &window {
            let label = self.speaker_label(u, multi_remote);
            lines.push(format!(
                "[{:.1}s-{:.1}s] {}: {}",
                u.t_start, u.t_end, label, u.text
            ));

            let dur = u.t_end - u.t_start;
            match u.speaker {
                SpeakerId::Founder => founder_duration += dur,
                SpeakerId::Prospect => prospect_duration += dur,
                SpeakerId::Unknown => {}
            }
        }

        let total = founder_duration + prospect_duration;
        let ratio = if total > 0.0 {
            founder_duration / total
        } else {
            0.0
        };

        lines.push(String::new());
        lines.push(format!(
            "## Speaker stats: founder {:.0}% | prospect {:.0}% | total {:.0}s",
            ratio * 100.0,
            (1.0 - ratio) * 100.0,
            total
        ));

        lines.join("\n")
    }

    pub(crate) fn compute_stats(&self) -> SpeakerStats {
        let window = self.rolling_window();
        let mut founder_duration = 0.0_f64;
        let mut prospect_duration = 0.0_f64;

        for u in &window {
            let dur = u.t_end - u.t_start;
            match u.speaker {
                SpeakerId::Founder => founder_duration += dur,
                SpeakerId::Prospect => prospect_duration += dur,
                SpeakerId::Unknown => {}
            }
        }

        let total = founder_duration + prospect_duration;
        SpeakerStats {
            founder_ratio: if total > 0.0 {
                founder_duration / total
            } else {
                0.0
            },
            total_seconds: total,
        }
    }

    pub(crate) fn mark_coached(&mut self) {
        self.last_coached_len = self.utterances.len();
    }

    /// Coach-specific prompt: splits the rolling window into a CONTEXT
    /// section (utterances the coach already saw on a prior tick — included
    /// so the model understands conversational continuity but must NOT flag)
    /// and a NEW section (utterances arrived since last tick — the only
    /// region the model is allowed to flag). Returns clones of the new-
    /// section utterances so the caller can match the model's returned
    /// evidence_quote back to a specific transcript timestamp.
    pub(crate) fn build_coach_prompt(&self) -> CoachPromptSplit {
        let latest_t = self.utterances.last().map(|u| u.t_end).unwrap_or(0.0);
        let cutoff = (latest_t - ROLLING_WINDOW_SECS).max(0.0);
        let new_after = self.last_coached_len;

        let mut context_lines: Vec<String> = Vec::new();
        let mut new_lines: Vec<String> = Vec::new();
        let mut new_utterances: Vec<Utterance> = Vec::new();
        let mut window_utterances: Vec<Utterance> = Vec::new();
        let mut founder_duration = 0.0_f64;
        let mut prospect_duration = 0.0_f64;
        let mut anchor = 0.0_f64;
        let multi_remote = self.multi_remote();

        for (idx, u) in self.utterances.iter().enumerate() {
            if !u.is_final || u.t_end < cutoff {
                continue;
            }
            let label = self.speaker_label(u, multi_remote);
            let line = format!("[{:.1}s-{:.1}s] {}: {}", u.t_start, u.t_end, label, u.text);

            window_utterances.push(u.clone());
            if idx < new_after {
                context_lines.push(line);
            } else {
                new_lines.push(line);
                new_utterances.push(u.clone());
                anchor = u.t_end;
            }

            let dur = u.t_end - u.t_start;
            match u.speaker {
                SpeakerId::Founder => founder_duration += dur,
                SpeakerId::Prospect => prospect_duration += dur,
                SpeakerId::Unknown => {}
            }
        }

        let mut sections: Vec<String> = Vec::new();
        if let Some(plan_block) = self.plan_block() {
            sections.push(plan_block);
            sections.push(String::new());
        }
        if let Some(pacing_block) = self.pacing_block() {
            sections.push(pacing_block);
            sections.push(String::new());
        }
        if !context_lines.is_empty() {
            sections.push("## Context (already evaluated on prior ticks — DO NOT flag, do NOT cite in evidence_quote; provided only so you understand conversational continuity)".to_string());
            sections.extend(context_lines);
            sections.push(String::new());
        }
        sections.push("## New utterances since last check — flag ONLY these".to_string());
        if new_lines.is_empty() {
            sections.push("(none)".to_string());
        } else {
            sections.extend(new_lines);
        }

        let total = founder_duration + prospect_duration;
        let ratio = if total > 0.0 {
            founder_duration / total
        } else {
            0.0
        };
        sections.push(String::new());
        sections.push(format!(
            "## Speaker stats: founder {:.0}% | prospect {:.0}% | total {:.0}s",
            ratio * 100.0,
            (1.0 - ratio) * 100.0,
            total
        ));

        CoachPromptSplit {
            user_prompt: sections.join("\n"),
            new_utterances,
            window_utterances,
            anchor_t_end: anchor,
        }
    }

    /// Non-mutating read used by the side-panel guidance loop. Returns the
    /// same rolling-window prompt block the coach sees, plus the current
    /// utterance count (for the caller's own "new content since last tick"
    /// tracking) and the anchor timestamp (t_end of the most recent
    /// utterance) so guidance cards can be pinned to the right transcript
    /// position even when API latency delays their arrival.
    pub fn snapshot_for_guidance(&self) -> GuidanceSnapshot {
        let anchor = self.utterances.last().map(|u| u.t_end).unwrap_or(0.0);
        let elapsed = self
            .context
            .session_start
            .map(|s| s.elapsed().as_secs() as f64 / 60.0)
            .unwrap_or(0.0);
        let planned = self
            .context
            .planned_duration
            .map(|d| d.as_secs() as f64 / 60.0);
        GuidanceSnapshot {
            transcript_block: self.build_user_prompt(),
            // The same window the prompt shows — the card's evidence quote
            // must verify against what the model was actually shown, and a
            // matched quote gives the card an ACCURATE anchor (cards used
            // to anchor to the snapshot tail, which poisons the gate's
            // same-anchor arbitration for anything citing an earlier line).
            window_utterances: self.rolling_window().into_iter().cloned().collect(),
            utterance_count: self.utterances.len(),
            anchor_t_end: anchor,
            elapsed_min: elapsed,
            planned_min: planned,
        }
    }

    /// Deterministic phase + secured-commitment signals (see
    /// `coach::phase`), computed under the same lock as the coach prompt
    /// build so they describe exactly what the model evaluated.
    pub(crate) fn det_signals(&self) -> crate::coach::phase::DetSignals {
        crate::coach::phase::det_signals(&self.utterances)
    }

    /// Question-age facts for the General-mode dwell backstop
    /// (`coach::general::dwell_backstop_ok`). Computed under the same lock
    /// as `build_coach_prompt` so "now" matches what the model evaluated.
    pub(crate) fn question_recency(&self) -> crate::coach::general::QuestionRecency {
        let mut latest_t_end = 0.0_f64;
        let mut counterpart_t = 0.0_f64;
        let mut counterpart_substantive_t = 0.0_f64;
        let mut counterpart_q: Option<f64> = None;
        let mut user_q: Option<f64> = None;
        for u in &self.utterances {
            if !u.is_final {
                continue;
            }
            latest_t_end = latest_t_end.max(u.t_end);
            if u.speaker == SpeakerId::Prospect {
                counterpart_t = counterpart_t.max(u.t_end);
                // ≥3s voiced reads as a real turn; shorter is backchannel
                // ("mm-hmm", "right") that must not close the grace window.
                if u.t_end - u.t_start >= 3.0 {
                    counterpart_substantive_t = counterpart_substantive_t.max(u.t_end);
                }
            }
            // Lexical detection too, not just '?' — Deepgram drops the
            // question mark often enough that a '?'-only anchor lets the
            // dwell gate measure the wrong (older) question.
            if crate::coach::general::utterance_asks_question(&u.text) {
                match u.speaker {
                    SpeakerId::Prospect => {
                        counterpart_q = Some(counterpart_q.map_or(u.t_end, |t| t.max(u.t_end)));
                    }
                    SpeakerId::Founder => {
                        user_q = Some(user_q.map_or(u.t_end, |t| t.max(u.t_end)));
                    }
                    SpeakerId::Unknown => {}
                }
            }
        }
        crate::coach::general::QuestionRecency {
            latest_t_end,
            last_counterpart_utt_t: counterpart_t,
            last_substantive_counterpart_t: counterpart_substantive_t,
            last_counterpart_question_t: counterpart_q,
            last_user_question_t: user_q,
        }
    }

    /// Snapshot for the General-mode deterministic observer. Everything is
    /// keyed to TRANSCRIPT time (`latest_t_end`), not wall clock, so a
    /// file-replay session behaves identically to a live one.
    pub fn snapshot_for_general(&self, lookback_secs: f64) -> GeneralSnapshot {
        let latest_t_end = self
            .utterances
            .iter()
            .rev()
            .find(|u| u.is_final)
            .map(|u| u.t_end)
            .unwrap_or(0.0);
        let cutoff = (latest_t_end - lookback_secs).max(0.0);

        let mut has_founder_ever = false;
        let mut has_prospect_ever = false;
        let mut recent = Vec::new();
        for u in &self.utterances {
            if !u.is_final {
                continue;
            }
            match u.speaker {
                SpeakerId::Founder => has_founder_ever = true,
                SpeakerId::Prospect => has_prospect_ever = true,
                SpeakerId::Unknown => {}
            }
            if u.t_end >= cutoff {
                recent.push(u.clone());
            }
        }

        GeneralSnapshot {
            recent,
            latest_t_end,
            planned_secs: self.context.planned_duration.map(|d| d.as_secs_f64()),
            has_founder_ever,
            has_prospect_ever,
        }
    }

    /// Snapshot for the state extraction loop. Returns formatted transcript
    /// lines for all finalized utterances from `since_index` onward, plus
    /// the current total utterance count so the caller can advance its cursor.
    pub fn snapshot_for_state(&self, since_index: usize) -> StateSnapshot {
        let mut lines = Vec::new();
        let multi_remote = self.multi_remote();
        for u in self.utterances.iter().skip(since_index) {
            if !u.is_final {
                continue;
            }
            let label = self.speaker_label(u, multi_remote);
            lines.push(format!("[{:.1}s] {}: {}", u.t_end, label, u.text));
        }
        let elapsed = self
            .context
            .session_start
            .map(|s| s.elapsed())
            .unwrap_or_default();
        let planned = self
            .context
            .planned_duration
            .map(|d| d.as_secs() as f64 / 60.0);
        StateSnapshot {
            transcript_block: lines.join("\n"),
            utterance_count: self.utterances.len(),
            elapsed_min: elapsed.as_secs() as f64 / 60.0,
            planned_min: planned,
        }
    }
}

pub struct StateSnapshot {
    pub transcript_block: String,
    pub utterance_count: usize,
    pub elapsed_min: f64,
    pub planned_min: Option<f64>,
}

/// Read-only view for the General-mode observer (`coach::general`).
pub struct GeneralSnapshot {
    /// Finalized utterances with `t_end` inside the lookback window (clones).
    pub recent: Vec<Utterance>,
    /// Transcript "now": `t_end` of the latest finalized utterance, 0.0 if none.
    pub latest_t_end: f64,
    /// From the session context's `planned_duration`, when the user set one.
    pub planned_secs: Option<f64>,
    /// Whole-call speaker presence — guards against mic-only mono sessions
    /// where the counterpart never appears on the transcript at all.
    pub has_founder_ever: bool,
    pub has_prospect_ever: bool,
}

pub struct GuidanceSnapshot {
    pub transcript_block: String,
    /// Finalized utterances of the prompt's rolling window — the quote
    /// verification / anchor-correction search space.
    pub window_utterances: Vec<Utterance>,
    pub utterance_count: usize,
    pub anchor_t_end: f64,
    pub elapsed_min: f64,
    pub planned_min: Option<f64>,
}

pub(crate) struct CoachPromptSplit {
    pub(crate) user_prompt: String,
    pub(crate) new_utterances: Vec<Utterance>,
    /// Every finalized utterance in the rolling window (Context + New) —
    /// the evidence-hygiene search space. A quote citing a Context line
    /// is a LATE catch of a real moment (keep, with an accurate anchor),
    /// not a fabrication (matches nothing anywhere).
    pub(crate) window_utterances: Vec<Utterance>,
    pub(crate) anchor_t_end: f64,
}

/// Run the coaching loop. Checks the transcript buffer every ~12 seconds and
/// calls Anthropic Haiku when new content is available.
/// Bumped from 45s to 90s so the same rule doesn't fire repeatedly across
/// a single thread of conversation — repetition was a top dogfooding
/// complaint. Distinct rules still fire freely.
pub(crate) const DEBOUNCE_SECS: f64 = 90.0;

struct RecentNudge {
    rule: String,
    text: String,
    timestamp: std::time::Instant,
}

pub async fn run_coach_loop(
    install_id: String,
    model: String,
    system_prompt: String,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    nudge_tx: mpsc::UnboundedSender<NudgeMsg>,
    stats_tx: mpsc::UnboundedSender<SpeakerStats>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    call_state: Option<Arc<tokio::sync::RwLock<crate::coach::state::AnyCallState>>>,
    precheck: Arc<crate::coach::suppress::PrecheckCfg>,
    drop_counters: Arc<crate::coach::counters::CoachDropCounters>,
) {
    use crate::coach::suppress::{self, ProbeTickOutcome};

    let client = reqwest::Client::new();
    let mut recent_nudges: Vec<RecentNudge> = Vec::new();
    // Debounce memory for SUPPRESSED persistence only (never consulted by
    // live behavior, so replay parity holds): the phase mask drops the
    // model's regenerated take on the same moment tick after tick, and
    // the review must get one row per moment, not four near-duplicates.
    let mut recent_suppressed: Vec<RecentNudge> = Vec::new();
    let mut probe_hold = suppress::ProbeHold::default();
    // Item 6: a non-Normal phase (demo / wind-down) admits exactly ONE
    // commitment-conversion nudge per segment (resets when the phase
    // clears). Consumed at FIRE time, never at mask time — a nudge the
    // debounce or probe-hold later drops must not burn the slot.
    let mut phase_commit_fired = false;
    // Poll faster until the first nudge surfaces (or the opening window closes),
    // so the first nudge isn't held back by the full tick. See FIRST_NUDGE_TICK.
    let mut first_nudge_fired = false;
    let mut fast_polls: u32 = 0;

    loop {
        let use_fast_cadence = !first_nudge_fired && fast_polls < MAX_FIRST_NUDGE_FAST_POLLS;
        if use_fast_cadence {
            fast_polls += 1;
        }
        let tick = if use_fast_cadence {
            FIRST_NUDGE_TICK
        } else {
            COACH_TICK
        };
        tokio::select! {
            _ = tokio::time::sleep(tick) => {}
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("coach loop cancelled");
                    return;
                }
            }
        }

        // Prune old nudges from the debounce lists
        let now = std::time::Instant::now();
        recent_nudges.retain(|n| now.duration_since(n.timestamp).as_secs_f64() < DEBOUNCE_SECS);
        recent_suppressed
            .retain(|n| now.duration_since(n.timestamp).as_secs_f64() < DEBOUNCE_SECS);

        // Facts first: the probe-hold matures on EVERY tick (a settled
        // thread is precisely the no-new-content case), so recency is
        // computed even when there's nothing new to coach.
        let (prompt_data, question_recency, det_signals) = {
            let mut buf = buffer.lock().await;
            let recency = buf.question_recency();
            let signals = buf.det_signals();
            if !buf.has_new_content() {
                (None, recency, signals)
            } else {
                let split = buf.build_coach_prompt();
                let mut prompt = split.user_prompt;

                if let Some(ref cs) = call_state {
                    let state = cs.read().await;
                    let elapsed = buf
                        .context
                        .session_start
                        .map(|s| s.elapsed().as_secs() as f64 / 60.0)
                        .unwrap_or(0.0);
                    let planned = buf
                        .context
                        .planned_duration
                        .map(|d| d.as_secs() as f64 / 60.0);
                    prompt.push_str("\n\n");
                    prompt.push_str(&state.format_block(elapsed, planned));
                }

                // Append recent nudges so the model knows what it already flagged
                if !recent_nudges.is_empty() {
                    prompt.push_str("\n\n## Recent nudges (DO NOT REPEAT these):\n");
                    for n in &recent_nudges {
                        prompt.push_str(&format!("- [{}] {}\n", n.rule, n.text));
                    }
                }

                let stats = buf.compute_stats();
                buf.mark_coached();
                (
                    Some((
                        prompt,
                        stats,
                        split.new_utterances,
                        split.window_utterances,
                        split.anchor_t_end,
                    )),
                    recency,
                    signals,
                )
            }
        };
        if matches!(det_signals.phase(), crate::coach::phase::CallPhase::Normal) {
            phase_commit_fired = false;
        }

        // Item 5 maturation: a held probe resolves against this tick's facts.
        match probe_hold.tick(&question_recency) {
            ProbeTickOutcome::None => {}
            ProbeTickOutcome::Emit(nudge) => {
                tracing::info!(rule = %nudge.rule, text = %nudge.text, "probe nudge released (thread settled)");
                let _ = nudge_tx.send(NudgeMsg::Live(nudge));
                first_nudge_fired = true;
            }
        }

        let Some((user_prompt, stats, new_utterances, window_utterances, fallback_anchor)) =
            prompt_data
        else {
            continue;
        };
        if user_prompt.is_empty() {
            continue;
        }

        let _ = stats_tx.send(stats);

        match call_anthropic(&client, &install_id, &model, &system_prompt, &user_prompt).await {
            Ok(Some(mut nudge)) => {
                // Stable identity FIRST: debounce, dedup, persistence and
                // analytics all key on the normalized rule id, never the
                // model's free-text spelling (the review found "VC-09" vs
                // "VC-09 variant — …" never debounced).
                nudge.rule = crate::coach::suppress::normalize_rule(&nudge.rule);
                // Typed vocabulary (Track A): type/severity/label derive
                // from the RULE, never from the model's self-assessment.
                precheck.typing.apply(&mut nudge);
                // Directive shape: the body must name the move, tightly —
                // filler openers are stripped in place, praise and
                // advice-about-advice drop. Cap sits above the prompted
                // 8/hard-14 so only real prose drift dies.
                if precheck.typing.shape_enforced {
                    match suppress::teleprompter_shape(&nudge.text, 18) {
                        Ok(clean) => nudge.text = clean,
                        Err(reason) => {
                            drop_counters
                                .exclusion
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            tracing::info!(
                                rule = %nudge.rule,
                                text = %nudge.text,
                                reason,
                                "shape: dropped malformed nudge body"
                            );
                            continue;
                        }
                    }
                }

                // General-mode dwell backstop: the prompt asks the model to
                // verify a question's age before flagging it, but it fires
                // prematurely anyway. Enforce the arithmetic here; a dropped
                // nudge is NOT recorded as recently-fired, so the model can
                // re-flag the same question once it has genuinely aged.
                if !crate::coach::general::dwell_backstop_ok(&nudge.rule, &question_recency) {
                    drop_counters
                        .dwell
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::info!(
                        rule = %nudge.rule,
                        text = %nudge.text,
                        "dwell backstop: dropped premature question nudge (may re-fire once aged)"
                    );
                    continue;
                }

                // Anchor the nudge to a specific transcript position. Prefer
                // the utterance whose text contains the evidence_quote (case-
                // insensitive); fall back to the latest new-section utterance
                // if the model's quote doesn't match any line verbatim.
                // Prefer a NEW-section anchor; fall back to the whole
                // window — a Context-cited quote is a late catch of a
                // real moment, and the window match gives it an ACCURATE
                // anchor instead of the latest-line fallback.
                let anchor_u = anchor_utterance(&nudge.evidence_quote, &new_utterances)
                    .or_else(|| anchor_utterance(&nudge.evidence_quote, &window_utterances));
                let anchored_on_counterpart =
                    anchor_u.is_some_and(|u| u.speaker == SpeakerId::Prospect);
                let quote_matched = anchor_u.is_some();
                nudge.t_anchor = anchor_u.map(|u| u.t_end).unwrap_or(fallback_anchor);

                // Exclusion enforcement + evidence hygiene: the prompt
                // states these exclusions, but the model violates them
                // under agreeability pressure — enforce lexically. Dropped
                // without being recorded (a hygiene reject isn't advice
                // the founder saw).
                if let Some(reason) = suppress::hygiene_rejection(
                    &nudge.rule,
                    &nudge.text,
                    &nudge.evidence_quote,
                    quote_matched,
                ) {
                    drop_counters
                        .exclusion
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::info!(
                        rule = %nudge.rule,
                        text = %nudge.text,
                        reason,
                        "hygiene: dropped nudge"
                    );
                    continue;
                }

                // Answer-grace: a "stop pitching"-shaped flag inside the
                // grace window after a direct counterpart question is the
                // founder ANSWERING, not violating. Dropped without being
                // recorded, so it may legitimately re-fire once the answer
                // has run long past the window.
                if precheck.answer_grace_blocked(&nudge, &question_recency) {
                    drop_counters
                        .answer_grace
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::info!(
                        rule = %nudge.rule,
                        text = %nudge.text,
                        "answer grace: dropped — founder is answering a direct question"
                    );
                    continue;
                }

                // Deterministic-state masks (items 4+6): a commit ask after
                // the follow-up is already booked is a known-answer re-ask
                // (the seven-booking-cards-after-the-debrief-was-locked
                // class); content rules are masked during Demo/WindDown
                // segments, and wind-down admits exactly one conversion.
                let mask_reason = match precheck.state_mask(&nudge, &det_signals) {
                    suppress::StateMaskVerdict::Pass => None,
                    suppress::StateMaskVerdict::DropSecured => {
                        drop_counters
                            .secured
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        tracing::info!(
                            rule = %nudge.rule,
                            text = %nudge.text,
                            "secured guard: dropped - a concrete next step is already locked"
                        );
                        Some("secured")
                    }
                    suppress::StateMaskVerdict::DropPhase => {
                        drop_counters
                            .phase_mask
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        tracing::info!(
                            rule = %nudge.rule,
                            text = %nudge.text,
                            "phase mask: dropped - demo/wind-down segment"
                        );
                        Some("phase")
                    }
                };
                if let Some(reason) = mask_reason {
                    // Persist ONE row per masked moment for the review's
                    // post-call advice surface — the model regenerates the
                    // same drop tick after tick, and rows the founder will
                    // read must not repeat. This memory never feeds live
                    // behavior (replay parity).
                    let dup = recent_suppressed.iter().chain(recent_nudges.iter()).any(|n| {
                        n.rule == nudge.rule
                            || crate::coach::suppress::text_similarity(&n.text, &nudge.text)
                                >= crate::coach::suppress::CONTENT_SIM_THRESHOLD
                    });
                    if !dup {
                        recent_suppressed.push(RecentNudge {
                            rule: nudge.rule.clone(),
                            text: nudge.text.clone(),
                            timestamp: std::time::Instant::now(),
                        });
                        let _ = nudge_tx.send(NudgeMsg::Suppressed(nudge, reason));
                    }
                    continue;
                }
                let commit_in_phase = precheck.commit_rules.contains(&nudge.rule)
                    && !matches!(
                        det_signals.phase(),
                        crate::coach::phase::CallPhase::Normal
                    );
                if commit_in_phase && phase_commit_fired {
                    drop_counters
                        .phase_mask
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::info!(
                        rule = %nudge.rule,
                        "phase mask: this segment's conversion already surfaced"
                    );
                    continue;
                }

                // Debounce: same normalized rule OR near-verbatim same advice
                // under a different rule name (cross-rule redundancy was ~35%
                // of all review noise) within the window.
                let same_rule = recent_nudges.iter().any(|n| n.rule == nudge.rule);
                let same_text = !same_rule
                    && recent_nudges.iter().any(|n| {
                        crate::coach::suppress::text_similarity(&n.text, &nudge.text)
                            >= crate::coach::suppress::CONTENT_SIM_THRESHOLD
                    });

                if !same_rule && !same_text {
                    // Recorded at OFFER time (not emit) so the model's
                    // "recent nudges" block and the debounce cover a held
                    // probe too.
                    recent_nudges.push(RecentNudge {
                        rule: nudge.rule.clone(),
                        text: nudge.text.clone(),
                        timestamp: std::time::Instant::now(),
                    });
                    match probe_hold.offer(
                        nudge,
                        anchored_on_counterpart,
                        &precheck,
                        &question_recency,
                    ) {
                        suppress::OfferOutcome::Fire(nudge) => {
                            tracing::info!(
                                rule = %nudge.rule,
                                text = %nudge.text,
                                severity = %nudge.severity,
                                t_anchor = nudge.t_anchor,
                                "coach nudge"
                            );
                            if commit_in_phase {
                                phase_commit_fired = true;
                            }
                            let _ = nudge_tx.send(NudgeMsg::Live(nudge));
                            first_nudge_fired = true;
                        }
                        suppress::OfferOutcome::Held { superseded } => {
                            // A held probe counts as the first nudge: the
                            // fast opening cadence exists to surface the
                            // first moment promptly, and it has — keeping
                            // 5s ticks would also shrink the hold budget.
                            first_nudge_fired = true;
                            if superseded {
                                drop_counters
                                    .probe_settle
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                tracing::info!(
                                    "probe hold: pending probe superseded by a newer one"
                                );
                            }
                            tracing::debug!(
                                "coach: probe held one tick for the thread to settle"
                            );
                        }
                    }
                } else {
                    drop_counters
                        .debounce
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::debug!(
                        rule = %nudge.rule,
                        same_rule,
                        "coach: debounced (same rule or same advice fired recently)"
                    );
                }
            }
            Ok(None) => {
                tracing::debug!("coach: no violation detected");
            }
            Err(e) => {
                tracing::warn!("coach anthropic call failed: {e}");
            }
        }
    }
}

/// Find the utterance whose text contains the model-returned evidence
/// quote, case-insensitively. A shortened match is tolerated (first ~40
/// chars) because models occasionally trim trailing punctuation from the
/// quote. The matched utterance also tells the pre-checks WHO the nudge
/// is anchored on (probe-hold only holds counterpart-anchored advice).
pub(crate) fn anchor_utterance<'a>(
    quote: &str,
    new_utterances: &'a [Utterance],
) -> Option<&'a Utterance> {
    let mut q = quote.trim().to_lowercase();
    // Models sometimes include the transcript's seat prefix in the quote
    // ("prospect: we just use…") — strip one leading `word[ n]:` token so
    // the quote compares against the utterance TEXT.
    if let Some((head, rest)) = q.split_once(':') {
        let head = head.trim();
        if !head.is_empty()
            && head.len() <= 14
            && head
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == ' ')
        {
            q = rest.trim_start().to_string();
        }
    }
    if q.is_empty() {
        return None;
    }
    // Slice by char count, not byte count, so non-ASCII doesn't panic.
    // 40 chars pins the anchor precisely; the 20-char fallback tolerates
    // quotes that span an utterance boundary (Deepgram splits lines finer
    // than the model perceives them) without opening the door to
    // fabrication — a Context-cited or invented quote matches neither.
    for take in [40usize, 20] {
        let needle: String = q.chars().take(take).collect();
        if let Some(u) = new_utterances
            .iter()
            .find(|u| u.text.to_lowercase().contains(&needle))
        {
            return Some(u);
        }
    }
    None
}

/// The anchored utterance's t_end, for landing the nudge on the right line.
pub(crate) fn anchor_for_quote(quote: &str, new_utterances: &[Utterance]) -> Option<f64> {
    anchor_utterance(quote, new_utterances).map(|u| u.t_end)
}

pub(crate) async fn call_anthropic(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<Option<Nudge>> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 300,
        "system": [
            {
                "type": "text",
                "text": system_prompt,
                "cache_control": { "type": "ephemeral" }
            }
        ],
        "messages": [
            { "role": "user", "content": user_prompt }
        ]
    });

    let resp = backend::proxy_post(client, "anthropic", install_id)?
        .json(&body)
        .send()
        .await
        .context("anthropic request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("anthropic API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse anthropic response")?;

    // Extract the text content from the response
    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("null");

    Ok(parse_nudge_text(content_text))
}

/// Parse the model's text response into an optional Nudge. Tolerant of
/// markdown fences and of trailing prose after the JSON value — the model
/// (especially on custom-mode prompts) sometimes emits
/// `null\n\n<explanation>` or `{…}\n\n<explanation>`. We read only the
/// first JSON value and ignore the rest rather than failing the parse,
/// which would silently drop a real nudge or the intended silence.
pub fn parse_nudge_text(content_text: &str) -> Option<Nudge> {
    let trimmed = content_text.trim();
    let cleaned = if trimmed.starts_with("```") {
        trimmed
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim()
    } else {
        trimmed
    };

    if cleaned.is_empty() {
        return None;
    }

    let mut stream = serde_json::Deserializer::from_str(cleaned).into_iter::<serde_json::Value>();
    match stream.next() {
        None | Some(Ok(serde_json::Value::Null)) => None,
        Some(Ok(value)) => match serde_json::from_value::<Nudge>(value) {
            Ok(nudge) => Some(nudge),
            Err(e) => {
                tracing::warn!(raw = trimmed, "failed to parse nudge JSON: {e}");
                None
            }
        },
        Some(Err(e)) => {
            tracing::warn!(raw = trimmed, "failed to parse nudge JSON: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_utterance(t_start: f64, t_end: f64, speaker: SpeakerId, text: &str) -> Utterance {
        Utterance {
            speaker,
            text: text.into(),
            t_start,
            t_end,
            is_final: true,
            remote_label: None,
        }
    }

    #[test]
    fn parse_nudge_null_is_none() {
        assert!(parse_nudge_text("null").is_none());
        assert!(parse_nudge_text("  null  ").is_none());
        assert!(parse_nudge_text("").is_none());
    }

    #[test]
    fn parse_nudge_null_with_trailing_prose_is_none() {
        // The exact failure case from the field: model returned `null`
        // then explained itself. Must be treated as silence, not a parse
        // error that drops the tick.
        let raw = "null\n\nThe FOUNDER is asking a clarifying, exploratory question. This is standard discovery. Return silence.";
        assert!(parse_nudge_text(raw).is_none());
    }

    #[test]
    fn parse_nudge_object_with_trailing_prose_parses() {
        let raw = "{\"emoji\":\"🎯\",\"label\":\"Pitching\",\"text\":\"Ask about their world\",\"severity\":\"critical\",\"rule\":\"pitching\",\"evidence_quote\":\"we built a platform\"}\n\nI flagged this because the founder pitched.";
        let nudge = parse_nudge_text(raw).expect("should parse the leading object");
        assert_eq!(nudge.rule, "pitching");
        assert_eq!(nudge.severity, "critical");
    }

    #[test]
    fn parse_nudge_handles_code_fences() {
        let raw = "```json\n{\"emoji\":\"🎯\",\"label\":\"Leading\",\"text\":\"Ask neutrally\",\"severity\":\"critical\",\"rule\":\"leading\",\"evidence_quote\":\"don't you think\"}\n```";
        let nudge = parse_nudge_text(raw).expect("should parse fenced object");
        assert_eq!(nudge.rule, "leading");
    }

    #[test]
    fn parse_nudge_garbage_is_none() {
        assert!(parse_nudge_text("I don't think anything is wrong here.").is_none());
    }

    #[test]
    fn question_recency_tracks_newest_question_per_speaker() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(0.0, 3.0, SpeakerId::Founder, "how are you?"));
        buf.push(sample_utterance(
            5.0,
            9.0,
            SpeakerId::Prospect,
            "good. what does it cost?",
        ));
        buf.push(sample_utterance(
            10.0,
            14.0,
            SpeakerId::Founder,
            "let me get to that later",
        ));
        buf.push(sample_utterance(
            15.0,
            19.0,
            SpeakerId::Prospect,
            "and how long is onboarding?",
        ));
        // Non-final utterances never count.
        buf.push(Utterance {
            speaker: SpeakerId::Prospect,
            text: "interim question?".into(),
            t_start: 20.0,
            t_end: 24.0,
            is_final: false,
            remote_label: None,
        });

        let r = buf.question_recency();
        assert_eq!(r.latest_t_end, 19.0);
        assert_eq!(r.last_counterpart_question_t, Some(19.0));
        assert_eq!(r.last_user_question_t, Some(3.0));

        let empty = TranscriptBuffer::new().question_recency();
        assert_eq!(empty.latest_t_end, 0.0);
        assert!(empty.last_counterpart_question_t.is_none());
        assert!(empty.last_user_question_t.is_none());
    }

    /// Dogfood regression (2026-07-08, interview rerun): a fresh question
    /// Deepgram punctuated with a PERIOD didn't move the '?'-only anchor,
    /// so the dwell backstop measured an older question and let GEN-03
    /// fire before the counterpart could answer. Unpunctuated questions
    /// must advance the anchor so the age gate measures the real question.
    #[test]
    fn question_recency_catches_unpunctuated_questions() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(0.0, 3.0, SpeakerId::Founder, "how are you?"));
        buf.push(sample_utterance(
            5.0,
            20.0,
            SpeakerId::Prospect,
            "I'm a fifteen year software engineer, mostly front end.",
        ));
        buf.push(sample_utterance(
            22.0,
            26.0,
            SpeakerId::Founder,
            "what languages, you're proficient in.",
        ));

        let r = buf.question_recency();
        assert_eq!(
            r.last_user_question_t,
            Some(26.0),
            "the unpunctuated question must be the anchor, not the old '?' one"
        );
        assert!(
            !crate::coach::general::dwell_backstop_ok("GEN-03", &r),
            "a seconds-old question must block GEN-03 regardless of punctuation"
        );
    }

    #[test]
    fn plan_block_present_only_when_plan_is_nonempty() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(
            0.0,
            3.0,
            SpeakerId::Prospect,
            "We'd probably just use a spreadsheet.",
        ));

        assert!(buf.plan_block().is_none(), "empty plan => no block");

        buf.set_context(SessionContext {
            call_plan: vec![
                "Walk me through the last time you did X.".to_string(),
                "What broke when it happened?".to_string(),
            ],
            ..SessionContext::default()
        });
        let block = buf.plan_block().expect("plan should produce a block");
        assert!(block.contains("## Questions the founder wants to cover"));
        assert!(block.contains("1. Walk me through the last time you did X."));
        assert!(block.contains("2. What broke when it happened?"));
    }

    #[test]
    fn seed_prior_marks_preload_as_context_not_flaggable() {
        // Resume path: prior transcript is seeded as already-coached context.
        // The coach must see it under "Context" (for continuity) and must NOT
        // list it under "New utterances" (which is the only region it flags).
        let mut buf = TranscriptBuffer::new();
        buf.seed_prior(vec![
            sample_utterance(0.0, 3.0, SpeakerId::Founder, "so tell me about your workflow"),
            sample_utterance(3.0, 6.0, SpeakerId::Prospect, "we just use a spreadsheet"),
        ]);

        // No fresh content yet: the coach has nothing new to flag.
        assert!(!buf.has_new_content(), "seeded lines must not read as new");
        let split = buf.build_coach_prompt();
        assert!(
            split.new_utterances.is_empty(),
            "seeded lines must not appear in the flaggable NEW section"
        );
        assert!(
            split.user_prompt.contains("## Context"),
            "seeded lines should be supplied as continuity context"
        );
        assert!(split.user_prompt.contains("we just use a spreadsheet"));

        // A genuinely new utterance after resume IS flaggable, and the
        // preloaded lines remain context (not re-flagged).
        buf.push(sample_utterance(6.0, 9.0, SpeakerId::Founder, "we built a platform"));
        assert!(buf.has_new_content());
        let split = buf.build_coach_prompt();
        assert_eq!(split.new_utterances.len(), 1, "only the post-resume line is new");
        assert_eq!(split.new_utterances[0].text, "we built a platform");
    }

    #[test]
    fn seed_prior_len_matches_guidance_and_state_snapshot_counts() {
        // Regression for the guidance/state loop resume bug: unlike the coach
        // loop's `last_coached_len` (advanced inside `seed_prior` itself), the
        // guidance and state loops keep their own independent cursors that the
        // caller must separately initialize to the preload length (see
        // `resume_cursor` in `commands.rs::run_live_recording` and the
        // `initial_cursor` param on `run_guidance_loop` / `run_state_loop`).
        // This asserts the value those callers capture — `prior_utterances.len()`
        // — is exactly what `snapshot_for_guidance`/`snapshot_for_state` report
        // as the buffer's utterance count right after seeding, so initializing
        // either loop's cursor from that captured length is correct and the
        // preload reads as "nothing new" to both loops immediately after resume.
        let mut buf = TranscriptBuffer::new();
        let prior = vec![
            sample_utterance(0.0, 3.0, SpeakerId::Founder, "so tell me about your workflow"),
            sample_utterance(3.0, 6.0, SpeakerId::Prospect, "we just use a spreadsheet"),
            sample_utterance(6.0, 9.0, SpeakerId::Founder, "how long has that been the case"),
        ];
        let resume_cursor = prior.len();
        buf.seed_prior(prior);

        let guidance_snapshot = buf.snapshot_for_guidance();
        assert_eq!(
            guidance_snapshot.utterance_count, resume_cursor,
            "guidance loop's initial_cursor must equal the preload length so it \
             doesn't treat the preload as new content on the first tick"
        );

        let state_snapshot = buf.snapshot_for_state(resume_cursor);
        assert!(
            state_snapshot.transcript_block.is_empty(),
            "state loop seeded with initial_cursor == preload length must see \
             zero new lines from the preload"
        );

        // A post-resume utterance IS new to both loops.
        buf.push(sample_utterance(9.0, 12.0, SpeakerId::Prospect, "about two years"));
        let guidance_after = buf.snapshot_for_guidance();
        assert_eq!(
            guidance_after.utterance_count,
            resume_cursor + 1,
            "post-resume utterance must advance the count the guidance loop compares against"
        );
        let state_after = buf.snapshot_for_state(resume_cursor);
        assert!(
            state_after.transcript_block.contains("about two years"),
            "post-resume utterance must appear in the state loop's new lines"
        );
    }

    #[test]
    fn coach_prompt_uses_configured_seat_labels() {
        let mut buf = TranscriptBuffer::new();
        buf.set_founder_label("YOU");
        buf.set_prospect_label("FOUNDER");
        buf.push(sample_utterance(
            0.0,
            2.0,
            SpeakerId::Founder,
            "we 3x'd revenue",
        ));
        buf.push(sample_utterance(
            2.0,
            4.0,
            SpeakerId::Prospect,
            "the market is $40B",
        ));
        let split = buf.build_coach_prompt();
        assert!(split.user_prompt.contains("YOU: we 3x'd revenue"));
        assert!(split.user_prompt.contains("FOUNDER: the market is $40B"));
        // The historical FOUNDER token must NOT be applied to the user's
        // own line once relabeled.
        assert!(!split.user_prompt.contains("FOUNDER: we 3x'd revenue"));
    }

    #[test]
    fn seat_labels_default_to_founder_prospect() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(0.0, 2.0, SpeakerId::Founder, "hi"));
        buf.push(sample_utterance(2.0, 4.0, SpeakerId::Prospect, "hey"));
        let split = buf.build_coach_prompt();
        assert!(split.user_prompt.contains("FOUNDER: hi"));
        assert!(split.user_prompt.contains("PROSPECT: hey"));
    }

    #[test]
    fn build_coach_prompt_includes_plan_when_set() {
        let mut buf = TranscriptBuffer::new();
        buf.set_context(SessionContext {
            call_plan: vec!["Ask about last Tuesday".into()],
            ..SessionContext::default()
        });
        buf.push(sample_utterance(0.0, 3.0, SpeakerId::Prospect, "Hello"));

        let split = buf.build_coach_prompt();
        assert!(split
            .user_prompt
            .contains("## Questions the founder wants to cover"));
        assert!(split.user_prompt.contains("1. Ask about last Tuesday"));
    }

    #[test]
    fn build_coach_prompt_omits_plan_when_empty() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(0.0, 3.0, SpeakerId::Prospect, "Hello"));
        let split = buf.build_coach_prompt();
        assert!(!split.user_prompt.contains("Questions the founder"));
    }

    #[test]
    fn pacing_block_appears_only_when_duration_set() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(0.0, 3.0, SpeakerId::Prospect, "Hello"));
        assert!(buf.pacing_block().is_none(), "no duration => no pacing");

        buf.set_context(SessionContext {
            call_plan: vec![],
            session_start: Some(std::time::Instant::now()),
            planned_duration: Some(std::time::Duration::from_secs(30 * 60)),
        });
        let block = buf.pacing_block().expect("pacing block");
        assert!(block.contains("## Pacing"));
        assert!(block.contains("planned: 30 min"));
    }
}

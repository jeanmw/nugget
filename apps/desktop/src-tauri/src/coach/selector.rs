//! Live coach selection policy (Pass 3 of the report-routing design).
//!
//! A General-mode session runs the SAME classifier the post-call report
//! router uses ([`crate::audit::classify`]) on the growing live transcript,
//! and — at high confidence only — silently hands the session off to the
//! right coach: a curated built-in, one of the user's own custom modes
//! (matched, never guessed), or a coach generated live from the inferred
//! call context. Below threshold the observational floor keeps running.
//!
//! This module owns the PURE policy pieces: attempt cadence, the
//! Utterance→UtteranceRow adapter, the custom-mode match prompt/parse, and
//! the generated-coach compile description. The orchestration loop
//! (`run_coach_selector`) lives in `commands.rs` next to the other
//! session-lifecycle plumbing.
//!
//! Selection is FIRST-SHOT ONLY: once a swap happens the selector exits.
//! Live re-routing after the swap was evaluated and deliberately SKIPPED
//! (see docs/DECISIONS.md 2026-07-08 — simulated revisions did net harm;
//! `nugget-eval --study 3` re-runs that evidence on new data).

use std::time::Duration;

use serde::Deserialize;

use crate::audit::classify::{Classification, CuratedKind, LiveRoute};
use crate::audit::TranscriptStats;
use crate::coach::custom_mode::CustomMode;
use crate::store::UtteranceRow;
use crate::transcribe::{SpeakerId, Utterance};

// ── Tunables ─────────────────────────────────────────────────────────
// Consts (not settings) so the eval harness references the exact values
// the runtime uses; re-tune from the eval's accuracy-by-elapsed-time
// curve, not from intuition.

/// How often the selector wakes to check the attempt gate.
pub const SELECTOR_TICK: Duration = Duration::from_secs(15);
/// Don't classify rapport — the opening minutes of most calls look alike.
pub const MIN_FIRST_ATTEMPT_ELAPSED_SEC: u64 = 90;
/// A classifier verdict on a handful of lines is noise, not signal.
pub const MIN_FINAL_UTTERANCES: usize = 12;
/// Re-attempt only when the transcript grew enough to change the verdict:
/// either this many new finalized utterances…
pub const REATTEMPT_MIN_NEW_UTTERANCES: usize = 10;
/// …or this much new transcript time since the last attempt.
pub const REATTEMPT_MIN_NEW_TRANSCRIPT_SEC: f64 = 75.0;
/// Hard cost cap per session. With the growth gates above this spreads
/// attempts across roughly the first ~15-18 minutes of a call.
pub const MAX_CLASSIFY_ATTEMPTS: u32 = 12;
/// A swap this late in a call is low-value; stop trying and let the
/// post-call router (which sees the full transcript) do its job.
pub const MAX_SELECTION_WINDOW_SEC: u64 = 20 * 60;
/// `classify_call`'s own 180s timeout is report-appropriate; live, a
/// verdict for a transcript the call has moved past is worthless.
pub const LIVE_CLASSIFY_TIMEOUT: Duration = Duration::from_secs(30);
/// Coach generation (an Opus compile, ~13K input tokens per attempt) gets
/// ONE retry per session, then the selector stops trying and General
/// holds. Dogfood showed back-to-back retries mostly re-trip the same
/// per-minute upstream rate windows — each failed attempt still sends the
/// full compile input, refilling the window it's about to hit.
pub const MAX_COMPILE_ATTEMPTS: u32 = 2;
/// The matcher's reply is one small JSON object.
pub const MODE_MATCH_MAX_TOKENS: u32 = 300;

// ── Attempt gating ───────────────────────────────────────────────────

/// Cursors from the previous classify attempt — the growth gate's state.
#[derive(Debug, Clone, Copy, Default)]
pub struct AttemptGate {
    pub last_attempt_utts: usize,
    pub last_attempt_t_end: f64,
    pub attempts: u32,
}

impl AttemptGate {
    pub fn record(&mut self, final_utts: usize, latest_t_end: f64) {
        self.last_attempt_utts = final_utts;
        self.last_attempt_t_end = latest_t_end;
        self.attempts += 1;
    }
}

/// Pure cadence policy: whether the selector should spend a classify call
/// now. `elapsed_sec` is wall time since session start; `latest_t_end` is
/// transcript time of the last finalized utterance (pause-aware: a paused
/// or silent call stops growing and therefore stops burning attempts).
/// `counterpart_seen` keeps mic-only openings from wasting the budget on
/// guaranteed `not_a_call` verdicts.
pub fn should_attempt(
    gate: &AttemptGate,
    elapsed_sec: u64,
    final_utts: usize,
    latest_t_end: f64,
    counterpart_seen: bool,
) -> bool {
    if gate.attempts >= MAX_CLASSIFY_ATTEMPTS {
        return false;
    }
    if elapsed_sec > MAX_SELECTION_WINDOW_SEC {
        return false;
    }
    if !counterpart_seen {
        return false;
    }
    if final_utts < MIN_FINAL_UTTERANCES {
        return false;
    }
    if gate.attempts == 0 {
        return elapsed_sec >= MIN_FIRST_ATTEMPT_ELAPSED_SEC;
    }
    let new_utts = final_utts.saturating_sub(gate.last_attempt_utts);
    let new_secs = latest_t_end - gate.last_attempt_t_end;
    new_utts >= REATTEMPT_MIN_NEW_UTTERANCES || new_secs >= REATTEMPT_MIN_NEW_TRANSCRIPT_SEC
}

// ── Swap confirmation ────────────────────────────────────────────────
//
// Discovery is the over-predicted class in the opening minutes: in both
// the offline eval and live dogfood, every wrong swap was INTO discovery
// (sales calls and evaluation-shaped calls open with discovery-shaped
// questions, and the misread often carries high confidence). A discovery
// swap therefore requires TWO consecutive discovery verdicts; every other
// target stays single-shot. Costs one extra attempt (~75s) only when
// discovery is the candidate.

#[derive(Debug, Default)]
pub struct SwapConfirmation {
    pending_discovery: bool,
}

impl SwapConfirmation {
    /// Feed EVERY verdict's route (including Stay). Returns whether a swap
    /// may proceed now. Any non-discovery verdict — including Stay — resets
    /// the pending confirmation: "two consecutive" is literal; an unstable
    /// read in between disqualifies the streak.
    pub fn admit(&mut self, route: &LiveRoute) -> bool {
        match route {
            LiveRoute::SwapCurated(CuratedKind::Discovery) => {
                let confirmed = self.pending_discovery;
                self.pending_discovery = true;
                confirmed
            }
            LiveRoute::Stay => {
                self.pending_discovery = false;
                false
            }
            _ => {
                self.pending_discovery = false;
                true
            }
        }
    }
}

// ── Live transcript → classifier input ───────────────────────────────

/// Adapt the live buffer's utterances to the store row shape the
/// classifier consumes. Speaker strings match the forwarder's persist
/// path exactly, so a live prefix classifies identically to how the same
/// call would classify from SQLite after it ends.
pub fn to_utterance_rows(utts: &[Utterance]) -> Vec<UtteranceRow> {
    utts.iter()
        .map(|u| UtteranceRow {
            id: 0,
            speaker: match u.speaker {
                SpeakerId::Founder => "founder".to_string(),
                SpeakerId::Prospect => "prospect".to_string(),
                SpeakerId::Unknown => "unknown".to_string(),
            },
            text: u.text.clone(),
            t_start: u.t_start,
            t_end: u.t_end,
            is_final: u.is_final,
            remote_label: u.remote_label,
        })
        .collect()
}

// ── Custom-mode matching ─────────────────────────────────────────────
//
// Fired ONLY when the classifier lands `other` at HIGH confidence (a
// confident type with no curated methodology) and the user has saved
// custom modes. The matcher never sees the transcript — it judges fit
// from the verdict the classifier already produced plus each mode's own
// metadata, the same contamination discipline the classifier itself
// follows. A wrong custom-mode match is worse than generating a fresh
// coach (it applies a real-but-wrong rulebook the user will trust because
// they built it), so the prompt is abstain-biased and only a "strong" fit
// with a verbatim-known id is accepted.

pub const MODE_MATCH_SYSTEM_PROMPT: &str = r###"You decide whether a live call, already classified by type, clearly matches ONE of the user's saved coaching modes. You do not see the transcript — only the classifier's verdict and measured stats, plus each saved mode's metadata.

A wrong match is worse than no match: a mis-matched mode coaches the user with a real but wrong rulebook they will trust because they wrote it. Match ONLY when the identified call type plainly IS the kind of call the mode was built for — not merely adjacent, thematically related, or partially overlapping. If two modes could both apply, that ambiguity itself means no match.

## Output
Return ONLY a JSON object, no markdown fences:
{"modeId":"<id copied exactly from the list, or null>","fit":"strong|weak|none","reasoning":"one sentence"}

- "strong" — a reasonable person reading the verdict and the mode would say "this mode was made for exactly this call." Anything less certain is NOT strong.
- "weak" — related but not clearly the same kind of call. Weak never swaps; report it honestly rather than inflating to strong.
- "none" — no mode applies. When unsure, answer none.
- modeId must be copied exactly from the list, or null when fit is not strong."###;

/// The metadata slice of a saved mode the matcher is allowed to see.
#[derive(Debug, Clone)]
pub struct ModeMatchCandidate {
    pub id: String,
    pub label: String,
    pub persona: String,
    pub one_liner: String,
    pub rule_names: Vec<String>,
}

/// Keep the matcher prompt bounded on pathological mode collections.
const MAX_MATCH_CANDIDATES: usize = 20;

pub fn candidates_from(modes: &[CustomMode]) -> Vec<ModeMatchCandidate> {
    modes
        .iter()
        .take(MAX_MATCH_CANDIDATES)
        .map(|m| ModeMatchCandidate {
            id: m.id.clone(),
            label: m.label.clone(),
            persona: m.persona.clone(),
            one_liner: m.one_liner.clone(),
            rule_names: m.coach_rules.iter().map(|r| r.name.clone()).collect(),
        })
        .collect()
}

/// Verdict + stats + mode metadata — never transcript lines (the function
/// does not receive utterances, so it cannot leak them).
pub fn build_mode_match_prompt(
    c: &Classification,
    stats: &TranscriptStats,
    candidates: &[ModeMatchCandidate],
) -> String {
    let selling = match c.selling_party {
        Some(sp) => format!("{sp:?}").to_lowercase(),
        None => "unknown".to_string(),
    };
    let mut out = format!(
        "## Classifier verdict (from a live partial transcript)\n\
         - call type: {} (\"{}\")\n\
         - selling party: {selling}\n\
         - rationale: {}\n\
         {}\n\n\
         ## The user's saved coaching modes\n",
        match c.call_type {
            crate::audit::classify::CallTypeSlug::Other => "other (no built-in coach)",
            _ => "(unexpected)",
        },
        c.call_type_label,
        c.reasoning,
        stats.format_block(),
    );
    for (i, m) in candidates.iter().enumerate() {
        out.push_str(&format!(
            "{}. id: {}\n   name: {}\n   persona: {}\n   one-liner: {}\n   rules: {}\n",
            i + 1,
            m.id,
            m.label,
            m.persona,
            m.one_liner,
            m.rule_names.join("; "),
        ));
    }
    out.push_str("\nWhich mode, if any, is a STRONG match for this call?");
    out
}

#[derive(Debug, Deserialize)]
struct ModeMatchResponse {
    #[serde(rename = "modeId")]
    mode_id: Option<String>,
    fit: String,
    #[serde(default)]
    #[allow(dead_code)]
    reasoning: String,
}

/// Strict accept: fit must be "strong" AND the id must exist verbatim in
/// the candidate set (a hallucinated id is an abstain, not an error worth
/// surfacing — generation is the fallback either way).
pub fn parse_mode_match(raw: &str, candidates: &[ModeMatchCandidate]) -> Option<String> {
    let cleaned = crate::audit::strip_json_fences(raw);
    let resp: ModeMatchResponse = serde_json::from_str(cleaned).ok()?;
    if resp.fit != "strong" {
        return None;
    }
    let id = resp.mode_id?;
    candidates.iter().any(|c| c.id == id).then_some(id)
}

// ── Generated-coach compile description ──────────────────────────────

/// Rewrite the classifier's YOU/THEM seat tokens into natural phrases.
/// The classifier's `reasoning` is written against the neutral transcript
/// ("YOU is a land assessor…"), but the compile description outlives the
/// call — it becomes the saved mode's visible description and future
/// re-compile input — so seat tokens read as jargon there. Whole-token
/// replacement only; "YOUR"/"THEME" etc. are untouched. YOU → "you"
/// (possessive "your") keeps verb agreement in both subject and object
/// position; THEM → "the other person" for the same reason ("they" fails
/// as an object, "them" fails as a subject).
fn naturalize_seat_tokens(text: &str) -> String {
    let replace_tok = |tok: &str| -> String {
        if let Some(rest) = tok.strip_prefix("YOU") {
            if rest.starts_with("'s") {
                return format!("your{}", &rest[2..]);
            }
            if rest.chars().next().is_none_or(|ch| !ch.is_ascii_alphanumeric()) {
                return format!("you{rest}");
            }
        }
        if let Some(rest) = tok.strip_prefix("THEM") {
            if rest.chars().next().is_none_or(|ch| !ch.is_ascii_alphanumeric()) {
                return format!("the other person{rest}");
            }
        }
        tok.to_string()
    };
    text.split(' ')
        .map(replace_tok)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The description sent to the custom-mode compiler when no curated or
/// saved mode fits. Built ONLY from the classification verdict — it never
/// receives utterances, so it structurally cannot contain transcript
/// lines. Written to OUTLIVE the call: after "Save this coach" it becomes
/// the mode's description in the editor and the input to future
/// re-compiles, so no "call in progress" framing, no seat tokens, no
/// point-in-time stats.
pub fn build_generated_mode_description(c: &Classification) -> String {
    format!(
        "A coaching mode for {label} calls, generated by Nugget when it detected this \
         call type live. Context from the call it was created on: {reasoning} \
         The person being coached is the one running the call. Compile \
         generally-applicable rules for handling a {label} call well — flag the moves \
         that typically go wrong on this kind of call. Make no company-, product-, or \
         person-specific assumptions; nothing beyond the call type is known. Because \
         this coach may run on calls with several other participants, prefer rules \
         that watch the person being coached (their own moves); when a rule reacts to \
         what someone else said, phrase the action as a question the coached person \
         can ask rather than a judgment about the speaker.",
        label = c.call_type_label,
        reasoning = naturalize_seat_tokens(&c.reasoning),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::classify::{CallTypeSlug, Confidence, SellingParty};
    use crate::audit::transcript_stats;
    use crate::coach::custom_mode::{CustomMode, MethodologyRule, ModeSource, RuleFamily, RuleTarget};

    fn other_high() -> Classification {
        Classification {
            call_type: CallTypeSlug::Other,
            call_type_label: "recruiting screen".into(),
            confidence: Confidence::High,
            real_call: true,
            reasoning: "YOU are interviewing a candidate for a role.".into(),
            selling_party: Some(SellingParty::Neither),
            overridden: false,
            user_name: None,
            counterpart_name: None,
            counterpart_role: None,
        }
    }

    fn mode(id: &str, label: &str) -> CustomMode {
        CustomMode {
            id: id.into(),
            slug: label.to_lowercase().replace(' ', "-"),
            label: label.into(),
            emoji: "🎯".into(),
            accent_color: "#123456".into(),
            persona: "A seasoned hiring manager".into(),
            one_liner: "Keeps interviews evidence-based".into(),
            coach_rules: vec![MethodologyRule {
                id: "r1".into(),
                name: "Pin claims to past episodes".into(),
                family: RuleFamily::PinToPast,
                trigger: "Candidate makes a generic capability claim".into(),
                examples: vec![],
                nudge_action: "Ask for the last specific time".into(),
                emoji_default: "📌".into(),
                target: RuleTarget::Counterpart,
                lexical_match: None,
                    timer_match: None,
            }],
            guidance_focus: vec![],
            shared_triggers: vec![],
            nudge_level: 3,
            user_label: None,
            counterpart_label: Some("CANDIDATE".into()),
            source: ModeSource {
                free_form_description: "interview mode".into(),
                ingested_urls: vec![],
                compiled_at: 0,
                compiler_model: "test".into(),
            },
            version: 1,
        }
    }

    fn utt(speaker: SpeakerId, t_start: f64, t_end: f64, text: &str, is_final: bool) -> Utterance {
        Utterance {
            speaker,
            text: text.into(),
            t_start,
            t_end,
            is_final,
            remote_label: None,
        }
    }

    // ── should_attempt gating table ──────────────────────────────────

    #[test]
    fn gating_table() {
        let fresh = AttemptGate::default();

        // Too early / too few / no counterpart → never.
        assert!(!should_attempt(&fresh, 30, 40, 30.0, true), "before first-attempt floor");
        assert!(!should_attempt(&fresh, 120, MIN_FINAL_UTTERANCES - 1, 100.0, true), "too few finals");
        assert!(!should_attempt(&fresh, 120, 40, 100.0, false), "counterpart never spoke");
        // First attempt fires at the floor.
        assert!(should_attempt(&fresh, MIN_FIRST_ATTEMPT_ELAPSED_SEC, 40, 100.0, true));

        // Re-attempts need growth: by utterance count OR transcript time.
        let mut gate = AttemptGate::default();
        gate.record(40, 100.0);
        assert!(!should_attempt(&gate, 200, 44, 130.0, true), "not enough growth");
        assert!(
            should_attempt(&gate, 200, 40 + REATTEMPT_MIN_NEW_UTTERANCES, 130.0, true),
            "utterance growth"
        );
        assert!(
            should_attempt(&gate, 200, 44, 100.0 + REATTEMPT_MIN_NEW_TRANSCRIPT_SEC, true),
            "transcript-time growth"
        );

        // Caps: attempts and the selection window.
        let mut spent = AttemptGate::default();
        spent.attempts = MAX_CLASSIFY_ATTEMPTS;
        assert!(!should_attempt(&spent, 300, 500, 400.0, true), "attempt cap");
        assert!(
            !should_attempt(&fresh, MAX_SELECTION_WINDOW_SEC + 1, 500, 400.0, true),
            "window cap"
        );
    }

    #[test]
    fn to_utterance_rows_maps_speakers_and_keeps_everything() {
        let rows = to_utterance_rows(&[
            utt(SpeakerId::Founder, 0.0, 2.0, "hi", true),
            utt(SpeakerId::Prospect, 3.0, 9.0, "hello", true),
            utt(SpeakerId::Unknown, 10.0, 11.0, "mm", false),
        ]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].speaker, "founder");
        assert_eq!(rows[1].speaker, "prospect");
        assert_eq!(rows[2].speaker, "unknown");
        assert!(!rows[2].is_final, "finality preserved for the classifier's own filter");
        assert_eq!(rows[1].t_end, 9.0);
    }

    // ── Swap confirmation ────────────────────────────────────────────

    #[test]
    fn discovery_needs_two_consecutive_verdicts_others_are_single_shot() {
        use LiveRoute::*;
        let discovery = SwapCurated(CuratedKind::Discovery);
        let sales = SwapCurated(CuratedKind::Sales);

        // Two consecutive discovery verdicts → second one proceeds.
        let mut c = SwapConfirmation::default();
        assert!(!c.admit(&discovery), "first discovery verdict must hold");
        assert!(c.admit(&discovery), "second consecutive discovery proceeds");

        // A Stay verdict between them breaks the streak.
        let mut c = SwapConfirmation::default();
        assert!(!c.admit(&discovery));
        assert!(!c.admit(&Stay));
        assert!(!c.admit(&discovery), "streak was reset by the Stay verdict");
        assert!(c.admit(&discovery));

        // A different swap target between them breaks the streak AND
        // proceeds itself (non-discovery targets are single-shot).
        let mut c = SwapConfirmation::default();
        assert!(!c.admit(&discovery));
        assert!(c.admit(&sales), "sales is single-shot");

        // Sales / fundraising / generated proceed on the first verdict.
        let mut c = SwapConfirmation::default();
        assert!(c.admit(&SwapCurated(CuratedKind::Fundraising)));
        let mut c = SwapConfirmation::default();
        assert!(c.admit(&SwapGenerated));
    }

    // ── Matcher ──────────────────────────────────────────────────────

    #[test]
    fn match_prompt_carries_verdict_and_mode_metadata_but_no_transcript() {
        let rows = to_utterance_rows(&[
            utt(SpeakerId::Founder, 0.0, 5.0, "walk me through your last role?", true),
            utt(SpeakerId::Prospect, 6.0, 40.0, "sure, I led the data team at...", true),
        ]);
        let stats = transcript_stats(&rows);
        let cands = candidates_from(&[mode("cm_1", "Interview coach")]);
        let prompt = build_mode_match_prompt(&other_high(), &stats, &cands);

        assert!(prompt.contains("recruiting screen"), "verdict label present");
        assert!(prompt.contains("Interview coach"), "mode metadata present");
        assert!(prompt.contains("Pin claims to past episodes"), "rule names present");
        assert!(prompt.contains("## Measured stats"), "stats block present");
        // The contamination guarantee: no transcript lines.
        assert!(!prompt.contains("walk me through your last role"));
        assert!(!prompt.contains("I led the data team"));
    }

    #[test]
    fn parse_mode_match_accepts_only_strong_known_ids() {
        let cands = candidates_from(&[mode("cm_1", "Interview coach")]);

        let strong = r#"{"modeId":"cm_1","fit":"strong","reasoning":"same call type"}"#;
        assert_eq!(parse_mode_match(strong, &cands), Some("cm_1".into()));

        let fenced = format!("```json\n{strong}\n```");
        assert_eq!(parse_mode_match(&fenced, &cands), Some("cm_1".into()));

        // Weak / none / hallucinated id / junk → abstain.
        let weak = r#"{"modeId":"cm_1","fit":"weak","reasoning":"related"}"#;
        assert_eq!(parse_mode_match(weak, &cands), None);
        let none = r#"{"modeId":null,"fit":"none","reasoning":"nothing applies"}"#;
        assert_eq!(parse_mode_match(none, &cands), None);
        let hallucinated = r#"{"modeId":"cm_999","fit":"strong","reasoning":"made up"}"#;
        assert_eq!(parse_mode_match(hallucinated, &cands), None);
        assert_eq!(parse_mode_match("not json", &cands), None);
        // Strong without an id is malformed → abstain.
        let strong_no_id = r#"{"modeId":null,"fit":"strong","reasoning":"?"}"#;
        assert_eq!(parse_mode_match(strong_no_id, &cands), None);
    }

    #[test]
    fn match_system_prompt_is_abstain_biased() {
        assert!(MODE_MATCH_SYSTEM_PROMPT.contains("wrong match is worse than no match"));
        assert!(MODE_MATCH_SYSTEM_PROMPT.contains("When unsure, answer none"));
    }

    // ── Generated description ────────────────────────────────────────

    #[test]
    fn generated_description_is_durable_and_seat_token_free() {
        let d = build_generated_mode_description(&other_high());

        assert!(d.contains("recruiting screen"), "label present");
        assert!(
            d.contains("you are interviewing a candidate"),
            "classifier reasoning passes through with YOU naturalized"
        );
        assert!(!d.contains("YOU "), "no raw YOU seat token in prose");
        assert!(!d.contains("THEM"), "no raw THEM seat token in prose");
        // No point-in-time framing: the description must read as a durable
        // mode description, not a snapshot of one live call.
        assert!(!d.contains("already in progress"));
        assert!(!d.contains("Measured so far"));
        assert!(!d.contains("remainder of"));
        assert!(!d.contains('%'), "no talk-ratio stats in a mode description");
    }

    #[test]
    fn naturalize_seat_tokens_handles_possessives_and_boundaries() {
        assert_eq!(
            naturalize_seat_tokens("YOU asked about THEM's budget."),
            "you asked about the other person's budget."
        );
        assert_eq!(
            naturalize_seat_tokens("THEM pushed back; YOU conceded."),
            "the other person pushed back; you conceded."
        );
        assert_eq!(naturalize_seat_tokens("YOU's product"), "your product");
        // Prefix words that merely start with a seat token are untouched.
        assert_eq!(
            naturalize_seat_tokens("YOUR THEME stays as-is"),
            "YOUR THEME stays as-is"
        );
    }
}

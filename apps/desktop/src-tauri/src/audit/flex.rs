//! The flex report — one shape for the three confidence-degraded report
//! frames (Pass 2):
//!
//! - `Typed`: the call's type is known but has no curated methodology (or
//!   has one at only medium confidence) — a reasoning-anchored debrief
//!   framed as that type, with NO rubric and NO scores.
//! - `Structural`: the type couldn't be pinned — execution mechanics only
//!   (question coverage, talk balance, open loops, next steps) plus a
//!   hedged read of intent.
//! - `NotACall`: no real counterpart engagement — the report says so
//!   honestly. That IS the correct report, not a failure.
//!
//! Two invariants, enforced by prompt + tests:
//! 1. A flex report NEVER asserts a named methodology's scoring or any
//!    numeric grade (the wrong-rubric failure this pass exists to kill).
//! 2. `FlexVitals` numbers are computed in Rust from the transcript
//!    ([`super::transcript_stats`]) — the model interprets them, never
//!    produces them (except `unansweredQuestionCount`, which needs
//!    semantic judgment).
//!
//! Deliberate input exclusions: live-coach nudges (they carry the live
//! mode's methodology framing) and the structured planCoverage grid
//! (Mom-Test-flavored). The call plan itself is injected for narrative
//! coverage.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::classify::{Classification, FlexFrame};
use super::{strip_json_fences, transcript_stats, render_transcript_neutral, AuditContext, CallSummary, TranscriptStats};
use crate::coach::providers::deepseek;
use crate::coach::state::{GeneralCallState, OpenLoopKind};
use crate::store::UtteranceRow;

/// Same class as the sales audit (narrative + observations + callSummary).
const FLEX_MAX_TOKENS: u32 = 5_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlexVitals {
    /// User's share of voiced time, 0..1. Deterministic (Rust-computed).
    #[serde(rename = "talkRatio")]
    pub talk_ratio: f32,
    #[serde(rename = "userQuestionCount")]
    pub user_question_count: u32,
    #[serde(rename = "counterpartQuestionCount")]
    pub counterpart_question_count: u32,
    #[serde(rename = "durationSec")]
    pub duration_sec: u32,
    /// Model-assessed — a '?' count can't see rhetorical or answered
    /// questions. None when the model can't judge.
    #[serde(rename = "unansweredQuestionCount", skip_serializing_if = "Option::is_none")]
    pub unanswered_question_count: Option<u32>,
}

impl FlexVitals {
    pub fn from_stats(stats: &TranscriptStats, unanswered: Option<u32>) -> Self {
        Self {
            talk_ratio: stats.talk_ratio(),
            user_question_count: stats.user_questions,
            counterpart_question_count: stats.counterpart_questions,
            duration_sec: stats.duration_sec,
            unanswered_question_count: unanswered,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlexObservation {
    /// "mm:ss", from the transcript markers.
    pub timestamp: String,
    /// "win" | "miss" | "neutral" — neutral is expected to dominate in the
    /// structural frame (observations, not grades).
    pub kind: String,
    pub headline: String,
    /// Verbatim substring of the transcript.
    pub quote: String,
    pub commentary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlexOpenLoop {
    pub text: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlexAudit {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    /// Always "flex" — the stored-audit discriminant.
    pub mode: String,
    pub frame: FlexFrame,
    /// Some for the Typed frame ("vendor evaluation"), None otherwise.
    #[serde(rename = "callTypeLabel", default, skip_serializing_if = "Option::is_none")]
    pub call_type_label: Option<String>,
    #[serde(rename = "callSummary", default, skip_serializing_if = "Option::is_none")]
    pub call_summary: Option<CallSummary>,
    pub headline: String,
    /// Markdown bullet list — same contract as the discovery `summary`.
    pub summary: String,
    pub vitals: FlexVitals,
    pub observations: Vec<FlexObservation>,
    #[serde(rename = "openLoops", default, skip_serializing_if = "Vec::is_empty")]
    pub open_loops: Vec<FlexOpenLoop>,
    /// One short paragraph: was a concrete next step set?
    #[serde(rename = "nextStepsAssessment", default, skip_serializing_if = "Option::is_none")]
    pub next_steps_assessment: Option<String>,
    #[serde(rename = "recommendedNextSteps")]
    pub recommended_next_steps: Vec<String>,
    pub classification: Classification,
}

/// LLM subset — vitals (minus unanswered count) and identity fields are
/// Rust-supplied, never model output.
#[derive(Debug, Deserialize)]
struct FlexLlmResponse {
    #[serde(rename = "callSummary", default)]
    call_summary: Option<CallSummary>,
    headline: String,
    summary: String,
    #[serde(rename = "unansweredQuestionCount", default)]
    unanswered_question_count: Option<u32>,
    #[serde(default)]
    observations: Vec<FlexObservation>,
    #[serde(rename = "openLoops", default)]
    open_loops: Vec<FlexOpenLoop>,
    #[serde(rename = "nextStepsAssessment", default)]
    next_steps_assessment: Option<String>,
    #[serde(rename = "recommendedNextSteps", default)]
    recommended_next_steps: Vec<String>,
}

// ── Prompts ──────────────────────────────────────────────────────────

const FLEX_BASE_PROMPT: &str = r###"You are a post-call analyst. You produce an honest, quote-anchored debrief of ONE call for the person being coached — address them as "you" in your prose. The transcript tags their lines YOU and the other party's lines THEM; those are LINE TAGS, not names — never use YOU or THEM as words in prose. When multiple remote speakers are present the THEM tags are numbered (THEM 1, THEM 2, …), one per distinct person — treat them as separate people and distinguish them in prose, but still never use the numbered tag as a name. When a "## Participants" section names the other party, refer to them by that name or role ("Kenneth asked about pricing"); otherwise write naturally: "they", "the other person". Do not infer or assume anyone's gender: use gender-neutral language (they/them) for any person whose gender is not explicitly established in the transcript — including people referred to by name or role — and use he/she only when the transcript makes a person's gender unambiguous.

## Hard guardrails — these override everything else
- NEVER score this call against a named sales, discovery, or fundraising methodology. No MEDDPICC, MEDDIC, SPIN, BANT, Mom Test, or any other named rubric.
- NEVER output numeric scores, percentages-as-grades, letter grades, or a scorecard of any kind. The measured stats you receive are context, not grades.
- Do not invent evaluation criteria the transcript doesn't support. Your authority comes from quotes and reasoning, not from a framework.

## Skeptical stance
Compliments, polite interest, and future-tense claims are weak signal until anchored in specifics. Before crediting any moment, consider the counter-interpretation — politeness, speculation, wishful thinking. Every claim needs a verbatim quote; if you can't find one, don't make the claim.

## Honesty rules
If the transcript is not a real two-sided conversation, say so plainly in the headline and summary. A correct "this doesn't look like a real call" report is the desired output, not a failure. Never pad a thin call into a substantial-looking report.

## Measured stats are ground truth
The "## Measured stats" section is computed from the audio, not estimated. Do not contradict those numbers; interpret them.

## Content summary (callSummary) — separate from performance
callSummary captures what was DISCUSSED, for someone who wasn't on the call: headline (one sentence, the single most important thing), keyTakeaways (bullets scaled to the call's density — don't pad a short call), nextSteps (only what was explicitly discussed or agreed; empty array if none — do NOT invent items). Never mix performance commentary into callSummary.

## Length discipline
The report renders as a scannable digest, not prose. Respect these caps exactly:
- `headline` — ONE sentence, max 25 words. It is the single big-picture takeaway read first.
- Every win/miss item's `headline` — a punchy full sentence in second person, 10-14 words. NOT a noun-phrase label: write "You accepted a hypothetical instead of asking what happened last time", never "Hypothetical accepted".
- Every `commentary` — a markdown bullet list, 1-3 lines. Every line starts with `- `, one short sentence, max 25 words. NEVER a paragraph.
- Every recommended question / next step — max 15 words, the action or question first, no trailing rationale clause.
Any field described below as prose must still come back as `- ` bullets, one sentence per line. Never emit a paragraph anywhere in this JSON.

## Output format
Return ONLY a JSON object (no markdown fences):
{
  "callSummary": {"headline": "...", "keyTakeaways": ["..."], "nextSteps": ["..."]},
  "headline": "performance read of the call. ONE sentence, max 25 words, second person.",
  "summary": "markdown bullet list, one '- ' bullet per line",
  "unansweredQuestionCount": 0,
  "observations": [{"timestamp": "mm:ss", "kind": "win|miss|neutral", "headline": "punchy second-person sentence, 10-14 words", "quote": "verbatim substring", "commentary": "- one short sentence per line\n- max 25 words each, 1-3 lines, never a paragraph"}],
  "openLoops": [{"text": "thing asked for or promised", "resolved": false}],
  "nextStepsAssessment": "one short paragraph: was a concrete next step set?",
  "recommendedNextSteps": ["next step, max 15 words", "..."]
}
2-5 observations for a real call (fewer or none for a non-call); every quote a verbatim substring; timestamps from the [mm:ss] markers."###;

fn frame_section(frame: FlexFrame, classification: &Classification) -> String {
    match frame {
        FlexFrame::Typed => format!(
            "## Frame: {label}\n\
             This call was classified as a {label}. Frame every judgment in terms of what a good {label} accomplishes — reason from first principles about THIS conversation, its purpose, and whether each side got what they came for. Do not import a sales, discovery, or fundraising rubric. \"win\"/\"miss\" on observations reflect whether the moment served the call's purpose.",
            label = classification.call_type_label
        ),
        FlexFrame::Structural => "## Frame: structural\n\
             The call's type could not be confidently determined. Report execution mechanics only: question coverage and unanswered questions, talk balance, open loops, whether a concrete next step was set, and responsiveness between the parties. You may state your best read of what each side wanted — state it as a read with your confidence in words, never as a fact. Prefer \"neutral\" observations; use \"win\"/\"miss\" only for unambiguous mechanics (a question asked and plainly ignored)."
            .to_string(),
        FlexFrame::NotACall => format!(
            "## Frame: not a real call\n\
             This does not appear to be a real two-sided call ({reason}). Say so directly in the headline. Briefly state the evidence — one side silent, test phrases, fragmentary audio. Do NOT coach and do NOT invent observations; \"observations\" may be empty. \"recommendedNextSteps\" should hold at most practical items (for example, checking that system-audio capture picked up the other side when THEM was silent on a long session).",
            reason = classification.reasoning.trim()
        ),
    }
}

/// Full system prompt for a frame. Stable per (frame, label) so the
/// cache_control marker still helps within a burst of regenerations.
pub fn build_flex_system_prompt(frame: FlexFrame, classification: &Classification) -> String {
    format!("{FLEX_BASE_PROMPT}\n\n{}", frame_section(frame, classification))
}

/// User prompt assembly. Pure for tests.
pub fn build_flex_user_prompt(
    utterances: &[UtteranceRow],
    ctx: &AuditContext,
    classification: &Classification,
    general_state: Option<&GeneralCallState>,
) -> String {
    let mut sections: Vec<String> = Vec::new();

    if let Some(block) = ctx.participants.as_ref().and_then(|p| p.prompt_block()) {
        sections.push(block);
    }

    if !ctx.call_plan.is_empty() {
        let mut s = String::from(
            "## Call plan\nQuestions YOU planned to cover — report coverage narratively where relevant; do not fabricate a per-question grade.\n",
        );
        for (i, q) in ctx.call_plan.iter().enumerate() {
            s.push_str(&format!("{}. {q}\n", i + 1));
        }
        sections.push(s);
    }

    let mut notes = String::new();
    if let Some(pc) = ctx.prospect_context.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        notes.push_str(pc);
        notes.push('\n');
    }
    if let Some(cc) = ctx.call_context.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        notes.push_str(cc);
        notes.push('\n');
    }
    if !notes.is_empty() {
        sections.push(format!(
            "## Context notes\nUnverified notes written before the call — do not treat as transcript evidence.\n{notes}"
        ));
    }

    if let Some(cross) = ctx
        .cross_call
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sections.push(format!(
            "## Previous calls with this company\nFacts and commitments from earlier calls with the same counterpart, most recent first. Flag anything said today that contradicts them, and note any agreed next step that never came up. Today's call is the source of truth for whatever changed; don't recount this history back.\n{cross}"
        ));
    }

    sections.push(format!(
        "## Full transcript\n{}",
        render_transcript_neutral(utterances)
    ));

    sections.push(transcript_stats(utterances).format_block());

    if let Some(state) = general_state {
        let mut s = String::from(
            "## Open loops tracked live\nTracked in real time during the call; verify against the transcript before asserting, and reconcile resolved-state if the transcript disagrees.\n",
        );
        for l in &state.open_loops {
            let kind = match l.kind {
                OpenLoopKind::Commitment => "commitment by YOU",
                OpenLoopKind::Request => "request from THEM",
            };
            s.push_str(&format!(
                "- [{kind}] {} — {}\n",
                l.text,
                if l.resolved { "resolved" } else { "open" }
            ));
        }
        s.push_str(&format!("- next step agreed: {}\n", state.next_step_agreed));
        sections.push(s);
    }

    sections.push(format!(
        "## Classification\ntype: {:?} (\"{}\") · confidence: {:?} · real call: {}\nreasoning: {}",
        classification.call_type,
        classification.call_type_label,
        classification.confidence,
        classification.real_call,
        classification.reasoning.trim(),
    ));

    sections.join("\n\n")
}

#[allow(clippy::too_many_arguments)]
pub async fn generate_flex_audit(
    provider: &str,
    install_id: &str,
    client: &reqwest::Client,
    model: &str,
    session_id: &str,
    utterances: &[UtteranceRow],
    ctx: &AuditContext,
    classification: &Classification,
    frame: FlexFrame,
    general_state: Option<&GeneralCallState>,
) -> Result<(FlexAudit, crate::telemetry::events::ModelUsage)> {
    tracing::info!(
        session_id = %session_id,
        ?frame,
        utterance_count = utterances.len(),
        "flex_audit.starting"
    );

    let system_prompt = build_flex_system_prompt(frame, classification);
    let user_prompt = build_flex_user_prompt(utterances, ctx, classification, general_state);

    let (raw_text, usage) = match provider {
        "anthropic" => {
            super::call_anthropic_audit(
                client,
                install_id,
                model,
                &system_prompt,
                &user_prompt,
                FLEX_MAX_TOKENS,
            )
            .await?
        }
        "deepseek" => {
            deepseek::complete_audit_text(
                install_id,
                client,
                model,
                &system_prompt,
                &user_prompt,
                FLEX_MAX_TOKENS,
            )
            .await?
        }
        other => {
            tracing::warn!(
                provider = other,
                "flex audit provider not wired, falling back to anthropic"
            );
            super::call_anthropic_audit(
                client,
                install_id,
                model,
                &system_prompt,
                &user_prompt,
                FLEX_MAX_TOKENS,
            )
            .await?
        }
    };

    let cleaned = strip_json_fences(&raw_text);
    let resp: FlexLlmResponse = serde_json::from_str(cleaned).map_err(|e| {
        tracing::error!(session_id = %session_id, error = %e, "flex_audit.parse_error");
        anyhow::anyhow!("failed to parse flex audit JSON from LLM: {e}")
    })?;

    let stats = transcript_stats(utterances);

    Ok((
        FlexAudit {
            id: format!("aud_{}", uuid::Uuid::new_v4()),
            session_id: session_id.to_string(),
            created_at: chrono::Utc::now().to_rfc3339(),
            mode: "flex".to_string(),
            frame,
            call_type_label: match frame {
                FlexFrame::Typed => Some(classification.call_type_label.clone()),
                _ => None,
            },
            call_summary: resp.call_summary,
            headline: resp.headline,
            summary: resp.summary,
            vitals: FlexVitals::from_stats(&stats, resp.unanswered_question_count),
            observations: resp.observations,
            open_loops: resp.open_loops,
            next_steps_assessment: resp.next_steps_assessment,
            recommended_next_steps: resp.recommended_next_steps,
            classification: classification.clone(),
        },
        usage,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::classify::{CallTypeSlug, Confidence};
    use crate::coach::state::{GeneralCallStatePatch, NewOpenLoop};

    fn classification(frame_hint: CallTypeSlug) -> Classification {
        Classification {
            call_type: frame_hint,
            call_type_label: "vendor evaluation".into(),
            confidence: Confidence::High,
            real_call: frame_hint != CallTypeSlug::NotACall,
            reasoning: "THEM is selling to YOU.".into(),
            selling_party: None,
            overridden: false,
            user_name: None,
            counterpart_name: None,
            counterpart_role: None,
        }
    }

    fn utt(t_start: f64, t_end: f64, speaker: &str, text: &str) -> UtteranceRow {
        UtteranceRow {
            id: 0,
            speaker: speaker.into(),
            text: text.into(),
            t_start,
            t_end,
            is_final: true,
            remote_label: None,
        }
    }

    /// The wrong-rubric failure this pass exists to kill: the guardrail
    /// sentences must survive prompt edits verbatim.
    #[test]
    fn flex_prompt_guardrails_present_in_every_frame() {
        let c = classification(CallTypeSlug::Other);
        for frame in [FlexFrame::Typed, FlexFrame::Structural, FlexFrame::NotACall] {
            let prompt = build_flex_system_prompt(frame, &c);
            assert!(
                prompt.contains("NEVER score this call against a named sales, discovery, or fundraising methodology"),
                "{frame:?}: missing methodology guardrail"
            );
            assert!(
                prompt.contains("NEVER output numeric scores"),
                "{frame:?}: missing score guardrail"
            );
            assert!(
                prompt.contains("Do not invent evaluation criteria"),
                "{frame:?}: missing criteria guardrail"
            );
            assert!(
                prompt.contains("counter-interpretation"),
                "{frame:?}: missing skeptical stance (agreeability defense)"
            );
        }
    }

    #[test]
    fn frame_sections_specialize() {
        let c = classification(CallTypeSlug::Other);
        let typed = build_flex_system_prompt(FlexFrame::Typed, &c);
        assert!(typed.contains("classified as a vendor evaluation"));

        let structural = build_flex_system_prompt(FlexFrame::Structural, &c);
        assert!(structural.contains("could not be confidently determined"));
        assert!(structural.contains("state it as a read"));

        let not_a_call = build_flex_system_prompt(FlexFrame::NotACall, &classification(CallTypeSlug::NotACall));
        assert!(not_a_call.contains("does not appear to be a real two-sided call"));
        assert!(not_a_call.contains("Do NOT coach"));
    }

    #[test]
    fn user_prompt_sections_are_conditional() {
        let utts = vec![
            utt(0.0, 5.0, "founder", "what does your rollout look like?"),
            utt(6.0, 40.0, "prospect", "we usually start with a pilot."),
        ];
        let c = classification(CallTypeSlug::Other);

        // Bare: no plan, no context, no state → only transcript/stats/classification.
        let bare = build_flex_user_prompt(&utts, &AuditContext::default(), &c, None);
        assert!(bare.contains("## Full transcript"));
        assert!(bare.contains("## Measured stats"));
        assert!(bare.contains("## Classification"));
        assert!(!bare.contains("## Call plan"));
        assert!(!bare.contains("## Context notes"));
        assert!(!bare.contains("## Open loops tracked live"));
        assert!(!bare.contains("## Coaching nudges"), "nudges must never appear");

        // With plan + context + general state.
        let ctx = AuditContext {
            prospect_context: Some("Met at a conference.".into()),
            call_context: None,
            call_plan: vec!["Ask about pricing".into()],
            planned_duration_sec: None,
            actual_duration_sec: None,
            participants: None,
            cross_call: None,
        };
        let mut state = GeneralCallState::default();
        state.merge(&GeneralCallStatePatch {
            add: vec![NewOpenLoop {
                kind: OpenLoopKind::Request,
                text: "send the security docs".into(),
            }],
            next_step_agreed: Some(true),
            ..Default::default()
        });
        let full = build_flex_user_prompt(&utts, &ctx, &c, Some(&state));
        assert!(full.contains("## Call plan"));
        assert!(full.contains("do not fabricate a per-question grade"));
        assert!(full.contains("## Context notes"));
        assert!(full.contains("Unverified notes"));
        assert!(full.contains("## Open loops tracked live"));
        assert!(full.contains("[request from THEM] send the security docs — open"));
        assert!(full.contains("next step agreed: true"));
    }

    #[test]
    fn vitals_come_from_transcript_not_model() {
        let utts = vec![
            utt(0.0, 60.0, "founder", "let me ask: how do you evaluate vendors?"),
            utt(61.0, 91.0, "prospect", "we run a bake-off. what's your SLA?"),
        ];
        let stats = transcript_stats(&utts);
        let v = FlexVitals::from_stats(&stats, Some(1));
        assert!((v.talk_ratio - (60.0 / 90.0) as f32).abs() < 0.01);
        assert_eq!(v.user_question_count, 1);
        assert_eq!(v.counterpart_question_count, 1);
        assert_eq!(v.duration_sec, 91);
        assert_eq!(v.unanswered_question_count, Some(1));
    }

    #[test]
    fn flex_audit_serde_round_trip() {
        let audit = FlexAudit {
            id: "aud_x".into(),
            session_id: "s1".into(),
            created_at: "2026-07-07T00:00:00Z".into(),
            mode: "flex".into(),
            frame: FlexFrame::Typed,
            call_type_label: Some("vendor evaluation".into()),
            call_summary: Some(CallSummary {
                headline: "Pilot terms discussed".into(),
                key_takeaways: vec!["They run bake-offs".into()],
                next_steps: vec![],
            }),
            headline: "You drove the agenda but left the SLA question hanging.".into(),
            summary: "- bullet".into(),
            vitals: FlexVitals {
                talk_ratio: 0.62,
                user_question_count: 4,
                counterpart_question_count: 2,
                duration_sec: 1800,
                unanswered_question_count: None,
            },
            observations: vec![],
            open_loops: vec![],
            next_steps_assessment: None,
            recommended_next_steps: vec!["Send the security docs".into()],
            classification: classification(CallTypeSlug::Other),
        };
        let json = serde_json::to_string(&audit).unwrap();
        assert!(json.contains("\"mode\":\"flex\""));
        assert!(json.contains("\"frame\":\"typed\""));
        assert!(json.contains("\"callTypeLabel\""));
        // Optional empties are omitted — keeps stored blobs lean.
        assert!(!json.contains("unansweredQuestionCount"));
        assert!(!json.contains("openLoops"));
        assert!(!json.contains("nextStepsAssessment"));
        let back: FlexAudit = serde_json::from_str(&json).unwrap();
        assert_eq!(back.vitals.user_question_count, 4);
        assert_eq!(back.classification.call_type, CallTypeSlug::Other);
    }

    #[test]
    fn llm_response_tolerates_sparse_output() {
        // A NotACall response may be nothing but summary + headline.
        let raw = r#"{"callSummary":{"headline":"Mic test","keyTakeaways":[],"nextSteps":[]},"headline":"This doesn't look like a real call.","summary":"- one side never spoke"}"#;
        let resp: FlexLlmResponse = serde_json::from_str(raw).unwrap();
        assert!(resp.observations.is_empty());
        assert!(resp.recommended_next_steps.is_empty());
        assert!(resp.unanswered_question_count.is_none());
    }
}

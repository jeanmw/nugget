use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

use crate::audit::{AuditHighlight, CallSummary};
use crate::coach::custom_mode::CustomMode;
use crate::coach::providers::deepseek;
use crate::store::{NudgeRow, UtteranceRow};

// Parity with the discovery audit (audit/mod.rs). The custom-audit output is
// the most verbose report surface — uncapped keyTakeaways/nextSteps plus one
// quote-carrying assessment per user-defined rule — so a low cap truncates
// even short calls. 4_500 was the lowest budget of any surface and caused
// mid-JSON truncation on dense multi-rule modes; 8_000 still truncated a dense
// 217-utterance dogfood call (2026-07-24). 12_000 is the first-try budget;
// `call_anthropic_audit` retries once at double this on a `max_tokens`
// truncation, so a runaway call completes instead of losing the whole report.
const AUDIT_MAX_TOKENS: u32 = 12_000;

/// Static framing shared by every custom-mode audit, spliced after the
/// mode-derived role line and rubric. Carries the non-negotiable
/// skeptical stance, evidence requirement, and the callSummary content
/// separation rules verbatim from the discovery audit (the latter is
/// already flexible-length and mode-agnostic). The per-rule schema and
/// output format are appended dynamically in `build_system_prompt`.
const FRAMING: &str = r###"## Skeptical stance (fight agreeability bias)
Default to skepticism. Compliments, polite interest, and future-tense claims are weak signal until anchored. Before crediting any moment as a win, consider the counter-interpretation — could this line be politeness, speculation, or wishful thinking? If yes, don't count it as evidence. Cite a specific transcript quote for every assessment; if you can't find a concrete quote, the pattern did not arise. Be honest about misses — that is exactly the feedback the user is paying you for. Don't pile on; one clear callout beats three. No flattery.

## Past behavior is the only real evidence
Pin every claimed signal to something concrete the counterpart said or did — a specific past event, a named entity, a number, a committed action. Hypotheticals and generic claims are NOT evidence unless anchored to a recent concrete episode.

## The user's live nudges are ground truth
The user prompt includes the coaching nudges that fired live during this call, each tagged with the rule that triggered it. Treat these as a strong signal when assessing rule handling: a rule whose nudges fired repeatedly and went unaddressed in the subsequent transcript was handled POORLY; a rule whose live nudge the user visibly acted on was handled WELL. Absence of a fired nudge is NOT proof the pattern never arose — judge `arose` from the transcript itself, using the nudges to sharpen, not replace, your read.

## Tone of voice
Direct and honest, not soft. The audit is the user's mirror — its value comes from telling them what they actually did, second person ('you'). Name misses plainly; pair each one with the concrete move that would have worked. Critique the user's *move*, not the counterpart's character.

## Naming people naturally
When a "## Participants" section names the other party, use that name or role in your prose — "Kenneth pushed back", not "the counterpart pushed back". Transcript seat labels are line tags, never names — do not use them as words in prose. Without a Participants section, write naturally: "they", "the other person". Do not infer or assume anyone's gender. Use gender-neutral language (they/them) for any person whose gender is not explicitly established in the transcript — including people referred to by name or role. Use he/she only when the transcript makes a person's gender unambiguous.

## Content summary (callSummary) — separate from methodology
These three fields capture *what was learned* about the counterpart's world. They are about content only — not the user's performance.

- **callSummary.headline** — one sentence. The single most important thing learned about the counterpart's situation or needs. Do not mention methodology.
- **callSummary.keyTakeaways** — array of substantive bullets, one fact or signal per bullet about the counterpart's world. No methodology observations. The number of bullets scales with the call: a brief 5-minute exchange might warrant 3 bullets, a dense 45-minute call 12 or more. Capture every substantive thing learned — don't truncate a rich call to a fixed count, and don't pad a short one. Each bullet stays to a single clear line, but there is no cap on how many.
- **callSummary.nextSteps** — array of action items as short imperative phrases. ONLY include items explicitly discussed and agreed on during the call. Include as many as were genuinely agreed — no cap. Empty array if none were explicitly discussed — do NOT invent items.

Hard separation rules:
- `callSummary.*` fields = content (what the counterpart said, did, or needs). Never use "you asked", "you accepted", "you talked" in these fields.
- All other fields (`headline`, `summary`, `ruleAssessments`, `highlights`, `recommendedNextSteps`) = methodology (how the user performed). Keep those in the methodology fields only."###;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomVitals {
    #[serde(rename = "founderTalkRatio")]
    pub founder_talk_ratio: f32,
    #[serde(rename = "questionCount")]
    pub question_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleAssessment {
    #[serde(rename = "ruleId")]
    pub rule_id: String,
    #[serde(rename = "ruleName")]
    pub rule_name: String,
    pub arose: bool,
    pub handling: String,
    pub note: String,
    #[serde(default)]
    pub quote: String,
}

/// Raw shape returned by the LLM (camelCase keys matching the prompt schema).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CustomAuditLlmResponse {
    #[serde(default, rename = "callSummary")]
    call_summary: Option<CallSummary>,
    #[serde(deserialize_with = "crate::audit::string_or_lines")]
    headline: String,
    #[serde(deserialize_with = "crate::audit::string_or_lines")]
    summary: String,
    vitals: CustomVitals,
    #[serde(rename = "ruleAssessments")]
    rule_assessments: Vec<RuleAssessment>,
    #[serde(default)]
    highlights: Vec<AuditHighlight>,
    #[serde(default, rename = "recommendedNextSteps")]
    recommended_next_steps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomAudit {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    pub mode: String,
    #[serde(rename = "modeLabel")]
    pub mode_label: String,
    #[serde(
        default,
        rename = "callSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub call_summary: Option<CallSummary>,
    pub headline: String,
    pub summary: String,
    pub vitals: CustomVitals,
    #[serde(rename = "ruleAssessments")]
    pub rule_assessments: Vec<RuleAssessment>,
    pub highlights: Vec<AuditHighlight>,
    #[serde(rename = "recommendedNextSteps")]
    pub recommended_next_steps: Vec<String>,
}

/// Build the auditor system prompt from the custom mode itself. The
/// mode's `coach_rules` ARE the rubric: each rule becomes a row the
/// auditor must assess. There is no fixed scorecard — that's the whole
/// point of a mode-aware audit.
pub fn build_system_prompt(mode: &CustomMode) -> String {
    let mut out = String::new();

    let _ = writeln!(
        out,
        "You are a post-call auditor for: {persona}. {one_liner}.",
        persona = mode.persona.trim(),
        one_liner = mode.one_liner.trim().trim_end_matches('.'),
    );
    out.push('\n');
    out.push_str("You analyze the FULL transcript of one such call and produce a structured assessment against the specific rules the user defined for this kind of conversation. You are a trusted advisor: direct, honest, sharp — but not mean. Anchor every claim in a real transcript quote.\n\n");

    out.push_str(FRAMING);
    out.push_str("\n\n");

    out.push_str("## The rubric — assess the call against each of these rules\n");
    out.push_str("These are the rules the user defined for this mode. For EACH rule, decide whether the pattern it watches for actually came up on the call, and if so, how the user handled it.\n\n");

    // Timer rules are excluded from the rubric for the same reason they
    // are excluded from the live coach prompt (coach::timers): assessing
    // "talked N+ minutes continuously" requires measuring elapsed speech,
    // which the model fabricates, and the quote-anchored rubric schema
    // has no honest quote for a duration. Their live fires still appear
    // in the audit's nudge list. A duration-aware audit row (computed
    // deterministically) is future work.
    for rule in mode.llm_coach_rules() {
        let _ = writeln!(out, "### {id} — {name}", id = rule.id, name = rule.name);
        let _ = writeln!(out, "Watches for: {}", rule.trigger.trim());
        let _ = writeln!(
            out,
            "Intended move when it fires: {}",
            rule.nudge_action.trim()
        );
        out.push('\n');
    }

    out.push_str(r###"## Per-rule assessment rules
For each rule above, emit one entry in `ruleAssessments`:
- `ruleId` / `ruleName` — copy verbatim from the rubric above.
- `arose` — `true` only if the pattern the rule watches for actually appeared in the transcript. Judge this from the transcript; the fired live nudges (in the user prompt) are corroborating signal, not the sole basis.
- `handling` — exactly one of: "well", "mixed", "poorly", or "not_applicable". Use "not_applicable" when and only when `arose` is `false`.
- `note` — one or two sentences, second person. If the pattern arose, say how the user handled it and, on a miss, the better move. If it never arose, briefly say so (e.g. "This never came up on the call.").
- `quote` — the key transcript quote that anchors the assessment, copied word-for-word. Empty string "" when `arose` is `false`.

Emit one entry per rule, in the same order as the rubric. Do not invent rules or skip any.

## Vitals
- `founderTalkRatio` — 0.0–1.0, the share of talk time taken by the user (the person running the call), computed from the speaker stats in the user prompt.
- `questionCount` — the number of questions the user asked across the whole call.

## Length discipline
The report renders as a scannable digest, not prose. Respect these caps exactly:
- `headline` — ONE sentence, max 25 words. It is the single big-picture takeaway read first.
- Every win/miss item's `headline` — a punchy full sentence in second person, 10-14 words. NOT a noun-phrase label: write "You accepted a hypothetical instead of asking what happened last time", never "Hypothetical accepted".
- Every `commentary` — a markdown bullet list, 1-3 lines. Every line starts with `- `, one short sentence, max 25 words. NEVER a paragraph.
- Every recommended question / next step — max 15 words, the action or question first, no trailing rationale clause.
Any field described below as prose must still come back as `- ` bullets, one sentence per line. Never emit a paragraph anywhere in this JSON.

## Output format
Return ONLY valid JSON (no markdown fences):
{
  "callSummary": {
    "headline": "One sentence about the most important thing learned about the counterpart.",
    "keyTakeaways": ["Bullet about the counterpart's world", "...as many as the call warrants"],
    "nextSteps": ["Imperative phrase for an agreed next step", "..."]
  },
  "headline": "The single biggest methodology takeaway. ONE sentence, max 25 words, second person.",
  "summary": "Direct, honest assessment as a markdown bullet list, second person ('you'). Each line MUST start with `- ` and be one short sentence (max ~30 words) — NO leading paragraph, NO prose intro, NO trailing paragraph. The number of bullets scales with the call: a brief exchange might need 3, a substantive call 10+. Cover every load-bearing moment tied to the rules above — what worked, what was missed — but don't pad. Cite specific quotes where they sharpen the point. Pair each miss with the move that would have worked.",
  "vitals": { "founderTalkRatio": 0.0-1.0, "questionCount": 0 },
  "ruleAssessments": [
    { "ruleId": "...", "ruleName": "...", "arose": true, "handling": "well|mixed|poorly", "note": "- One short sentence per line, never a paragraph", "quote": "exact transcript quote" }
  ],
  "highlights": [
    { "kind": "win"|"miss", "headline": "Punchy second-person sentence, 10-14 words", "quote": "Exact quote from transcript", "commentary": "- One short sentence per line\n- Max 25 words each, 1-3 lines, never a paragraph" }
  ],
  "recommendedNextSteps": ["Concrete next step or question, max 15 words", "..."]
}

Include 2-4 highlights (mix of wins and misses; at least one miss if the call had one). 3-5 recommendedNextSteps that would convert vague signal into concrete evidence or a real commitment. Every quote must be a real substring from the transcript."###);

    out
}

/// Run the custom-mode audit pipeline. Mirrors `generate_sales_audit`'s
/// signature with an extra `mode: &CustomMode` — the prompt and the
/// rule rubric are both derived from it. Routes through the backend
/// proxy exactly like the discovery/sales audits.
pub async fn generate_custom_audit(
    provider: &str,
    install_id: &str,
    client: &reqwest::Client,
    model: &str,
    session_id: &str,
    utterances: &[UtteranceRow],
    nudges: &[NudgeRow],
    ctx: &crate::audit::AuditContext,
    mode: &CustomMode,
) -> Result<(CustomAudit, crate::telemetry::events::ModelUsage)> {
    tracing::info!(
        session_id = %session_id,
        mode_id = %mode.id,
        utterance_count = utterances.len(),
        "custom_audit.starting"
    );

    let system_prompt = build_system_prompt(mode);
    let user_prompt = crate::audit::build_user_prompt_with_labels(
        utterances,
        nudges,
        ctx,
        mode.user_label_or_default(),
        mode.counterpart_label_or_default(),
    );

    let (raw_text, usage) = match provider {
        "anthropic" => {
            super::call_anthropic_audit(
                client,
                install_id,
                model,
                &system_prompt,
                &user_prompt,
                AUDIT_MAX_TOKENS,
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
                AUDIT_MAX_TOKENS,
            )
            .await?
        }
        other => {
            tracing::warn!(
                provider = other,
                "custom audit provider not wired yet, falling back to anthropic"
            );
            super::call_anthropic_audit(
                client,
                install_id,
                model,
                &system_prompt,
                &user_prompt,
                AUDIT_MAX_TOKENS,
            )
            .await?
        }
    };

    let trimmed = raw_text.trim();
    let cleaned = if trimmed.starts_with("```") {
        trimmed
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim()
    } else {
        trimmed
    };

    let llm_resp: CustomAuditLlmResponse = serde_json::from_str(cleaned).map_err(|e| {
        tracing::error!(
            session_id = %session_id,
            error = %e,
            raw = &raw_text[..raw_text.len().min(500)],
            "custom_audit.parse_error"
        );
        anyhow::anyhow!("failed to parse custom audit JSON from LLM: {e}")
    })?;

    let now = chrono::Utc::now().to_rfc3339();
    let audit_id = format!("aud_{}", uuid::Uuid::new_v4());

    Ok((
        CustomAudit {
            id: audit_id,
            session_id: session_id.to_string(),
            created_at: now,
            mode: "custom".to_string(),
            mode_label: mode.label.clone(),
            call_summary: llm_resp.call_summary,
            headline: llm_resp.headline,
            summary: llm_resp.summary,
            vitals: llm_resp.vitals,
            rule_assessments: llm_resp.rule_assessments,
            highlights: llm_resp.highlights,
            recommended_next_steps: llm_resp.recommended_next_steps,
        },
        usage,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coach::custom_mode::{
        MethodologyRule, ModeSource, RuleExample, RuleFamily, RuleTarget, SharedTrigger,
    };

    fn vc_mode() -> CustomMode {
        CustomMode {
            id: "01HK000000000000000000000".into(),
            slug: "vc-pitch-coach".into(),
            label: "VC Pitch Coach".into(),
            emoji: "💸".into(),
            accent_color: "#7c3aed".into(),
            persona: "Seed-stage VC taking founder pitches".into(),
            one_liner: "Catch hype, fuzzy TAM math, founder-market-fit handwaving".into(),
            coach_rules: vec![
                MethodologyRule {
                    id: "VC-01".into(),
                    name: "TAM handwaving".into(),
                    family: RuleFamily::PinToPast,
                    trigger: "FOUNDER cites a TAM figure without source.".into(),
                    examples: vec![RuleExample {
                        utterance: "the market is $40B".into(),
                        why_flagged: "No source, no method.".into(),
                    }],
                    nudge_action: "Ask where the number comes from.".into(),
                    emoji_default: "🔍".into(),
                    target: RuleTarget::User,
                    lexical_match: None,
                    timer_match: None,
                },
                MethodologyRule {
                    id: "VC-02".into(),
                    name: "Traction without comparable".into(),
                    family: RuleFamily::TestTheSignal,
                    trigger: "FOUNDER cites growth without a starting base.".into(),
                    examples: vec![],
                    nudge_action: "Ask the starting base.".into(),
                    emoji_default: "🔔".into(),
                    target: RuleTarget::User,
                    lexical_match: None,
                    timer_match: None,
                },
            ],
            guidance_focus: vec!["traction".into(), "team".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
            nudge_level: 3,
            user_label: None,
            counterpart_label: None,
            source: ModeSource {
                free_form_description: "I'm a seed VC...".into(),
                ingested_urls: vec![],
                compiled_at: 1_700_000_000_000,
                compiler_model: "claude-sonnet-4-6".into(),
            },
            version: 1,
        }
    }

    #[test]
    fn prompt_enumerates_all_rule_ids_and_names() {
        let prompt = build_system_prompt(&vc_mode());
        for id in ["VC-01", "VC-02"] {
            assert!(prompt.contains(id), "prompt missing rule id {id}");
        }
        for name in ["TAM handwaving", "Traction without comparable"] {
            assert!(prompt.contains(name), "prompt missing rule name {name}");
        }
    }

    #[test]
    fn prompt_carries_mode_role_from_persona() {
        let prompt = build_system_prompt(&vc_mode());
        assert!(
            prompt.contains("Seed-stage VC taking founder pitches"),
            "prompt must set auditor role from the mode persona"
        );
    }

    #[test]
    fn prompt_has_skeptical_framing_and_evidence_requirement() {
        let prompt = build_system_prompt(&vc_mode());
        assert!(
            prompt.contains("Skeptical stance"),
            "missing skeptical stance"
        );
        assert!(
            prompt.contains("cite a specific transcript quote")
                || prompt.contains("Cite a specific transcript quote"),
            "missing evidence (quote) requirement"
        );
        assert!(
            prompt.contains("nudges") && prompt.contains("ground truth"),
            "prompt must instruct that fired nudges are ground-truth signal"
        );
    }

    #[test]
    fn prompt_has_handling_bands_and_arose_gate() {
        let prompt = build_system_prompt(&vc_mode());
        for band in ["\"well\"", "\"mixed\"", "\"poorly\"", "\"not_applicable\""] {
            assert!(prompt.contains(band), "prompt missing handling band {band}");
        }
        assert!(prompt.contains("arose"), "prompt missing arose gate");
    }

    #[test]
    fn prompt_has_no_mom_test_scorecard() {
        let prompt = build_system_prompt(&vc_mode());
        for field in [
            "specificityScore",
            "pastEvidenceScore",
            "leadingQuestionRate",
            "hypotheticalAcceptanceRate",
        ] {
            assert!(
                !prompt.contains(field),
                "custom audit prompt must NOT contain Mom Test scorecard field {field}"
            );
        }
    }

    #[test]
    fn prompt_has_output_schema_fields() {
        let prompt = build_system_prompt(&vc_mode());
        for field in [
            "ruleAssessments",
            "founderTalkRatio",
            "questionCount",
            "recommendedNextSteps",
            "callSummary",
        ] {
            assert!(
                prompt.contains(field),
                "output schema missing field {field}"
            );
        }
    }

    #[test]
    fn parses_summary_returned_as_array() {
        // Dogfood 2026-07-24: the model emitted the `summary` bullet list as a
        // JSON array instead of a single string, failing the whole report with
        // "invalid type: sequence, expected a string at ... column 13". The
        // tolerant deserializer must accept the array and join it with newlines.
        let raw = r#"{
  "callSummary": {
    "headline": "Ellen is pre-revenue.",
    "keyTakeaways": ["Ran a food brand ~7 years.", "Exited an AI company."],
    "nextSteps": ["Send financials."]
  },
  "headline": "You let hype pass unchallenged.",
  "summary": [
    "- You accepted the TAM without a source.",
    "- You didn't pin the CIO interest to a commitment."
  ],
  "vitals": { "founderTalkRatio": 0.4, "questionCount": 10 },
  "ruleAssessments": []
}"#;

        let resp: CustomAuditLlmResponse =
            serde_json::from_str(raw).expect("summary-as-array must parse");
        assert_eq!(
            resp.summary,
            "- You accepted the TAM without a source.\n- You didn't pin the CIO interest to a commitment."
        );
        assert_eq!(resp.headline, "You let hype pass unchallenged.");
    }

    #[test]
    fn parses_summary_returned_as_string() {
        // The common, well-formed shape must still parse unchanged.
        let raw = r#"{
  "headline": "You let hype pass.",
  "summary": "- You accepted the TAM without a source.",
  "vitals": { "founderTalkRatio": 0.4, "questionCount": 10 },
  "ruleAssessments": []
}"#;
        let resp: CustomAuditLlmResponse =
            serde_json::from_str(raw).expect("summary-as-string must parse");
        assert_eq!(resp.summary, "- You accepted the TAM without a source.");
    }

    #[test]
    fn custom_audit_round_trips_json() {
        let audit = CustomAudit {
            id: "aud_1".into(),
            session_id: "sess_1".into(),
            created_at: "2026-05-28T00:00:00Z".into(),
            mode: "custom".into(),
            mode_label: "VC Pitch Coach".into(),
            call_summary: Some(CallSummary {
                headline: "Founder pitched a dev-tools seed round.".into(),
                key_takeaways: vec!["10 paying teams, no churn data yet.".into()],
                next_steps: vec!["Send cohort retention.".into()],
            }),
            headline: "You let two TAM claims pass unchallenged.".into(),
            summary: "- You accepted the $40B TAM without asking for the source.".into(),
            vitals: CustomVitals {
                founder_talk_ratio: 0.35,
                question_count: 14,
            },
            rule_assessments: vec![
                RuleAssessment {
                    rule_id: "VC-01".into(),
                    rule_name: "TAM handwaving".into(),
                    arose: true,
                    handling: "poorly".into(),
                    note: "You moved on after the founder said $40B.".into(),
                    quote: "the market is roughly $40 billion".into(),
                },
                RuleAssessment {
                    rule_id: "VC-02".into(),
                    rule_name: "Traction without comparable".into(),
                    arose: false,
                    handling: "not_applicable".into(),
                    note: "This never came up on the call.".into(),
                    quote: String::new(),
                },
            ],
            highlights: vec![AuditHighlight {
                kind: "miss".into(),
                headline: "Unchallenged TAM".into(),
                quote: "the market is roughly $40 billion".into(),
                commentary: "Pin the number to a method.".into(),
            }],
            recommended_next_steps: vec!["Ask how they derived the $40B figure.".into()],
        };

        let json = serde_json::to_string(&audit).unwrap();
        let back: CustomAudit = serde_json::from_str(&json).unwrap();

        assert_eq!(back.mode, "custom");
        assert_eq!(back.mode_label, "VC Pitch Coach");
        assert_eq!(back.rule_assessments.len(), 2);
        assert_eq!(back.rule_assessments[1].handling, "not_applicable");
        assert!(back.rule_assessments[1].quote.is_empty());
        assert_eq!(back.vitals.question_count, 14);

        // camelCase wire keys, matching the other audit variants.
        let val: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(val.get("modeLabel").is_some());
        assert!(val.get("ruleAssessments").is_some());
        assert!(val.get("recommendedNextSteps").is_some());
        assert!(val["vitals"].get("founderTalkRatio").is_some());
        assert!(val["ruleAssessments"][0].get("ruleId").is_some());
    }
}

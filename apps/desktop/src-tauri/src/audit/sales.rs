use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::audit::{AuditHighlight, CallSummary, PlanCoverageEntry};
use crate::backend;
use crate::coach::providers::deepseek;
use crate::store::{NudgeRow, UtteranceRow};

const AUDIT_MAX_TOKENS: u32 = 5_000;

const SYSTEM_PROMPT: &str = r###"You are a post-call auditor for a founder's first commercial sales conversation with a qualified prospect. You analyze the FULL transcript and produce a structured assessment covering qualification coverage, question flow, and commitment strength.

## Your role
You are a trusted advisor. Direct, honest, sharp — but not mean. Your job is to help the founder learn from THIS SPECIFIC call: what they uncovered, what they missed, what to do differently next time. Be plain about misses; the founder needs the truth, not a participation trophy. Anchor every claim in a quote.

## Skeptical stance (fight agreeability bias)
Default to skepticism. Before crediting any moment as evidence, apply this test: is this a concrete past-tense fact (covered) or a future-tense, hypothetical, or polite statement (don't count)? Specificity, past tense, and named entities are the markers of real evidence. Compliments, polite interest, and "we should" claims are weak signal until anchored by a specific fact. Cite specific quotes when making a claim; if you can't find a concrete quote, don't make the claim. Be honest about misses. Just don't pile on; one clear callout beats three.

## What to evaluate

### Qualification coverage (8 elements, evaluated in this order)
For each element, assess status as one of: "covered", "partial", "absent", "not_yet_appropriate".
- **Metrics**: Has the prospect quantified the impact of the problem — a specific number, percentage, time saved, dollars at risk, deals lost, headcount affected? "Covered" requires a concrete number AND it must be anchored to a validated Pain (see Identify Pain below). A number with no underlying pain is NOT Metrics — quantification without a real underlying problem is wasted measurement. If the prospect cited a number but the pain it measures is still vague, mark "partial".
- **Economic Buyer**: Has the founder identified the person who has decision control on the funds — by name, not just by title? "Covered" requires a specifically NAMED individual with discretionary access to budget for this kind of purchase, AND evidence the founder (or the prospect, as a potential Champion) has a path to reach them. "Partial" if only a role/title is named ("the CFO", "head of ops") without a person attached, OR if a person is named but their actual sign-off authority is unclear. "Absent" if no one was identified.
- **Decision Criteria**: What factors does the company use to choose between options — the *what* of the decision? "Covered" requires explicit criteria (specific capabilities, integration requirements, price thresholds, security/compliance bars, performance benchmarks). "Partial" if vague ("it needs to be easy", "must be reliable"). Note: criteria is distinct from process — don't conflate them; criteria is what matters, process is how they evaluate.
- **Decision Process**: How does the company actually move through evaluation — the *how* of the decision? "Covered" requires named steps, owners at each step, and timing (e.g., "we trial for two weeks, then a security review, then VP approval"). "Partial" if only "we'd need to get buy-in" without steps, owners, or timeline.
- **Paper Process**: Once the decision is made, what formal procurement / legal / security workflow is needed to actually sign? This is distinct from Decision Process: Decision Process is "how we choose"; Paper Process is "what bureaucracy happens after we choose". "Covered" requires concrete steps and named owners — security review, legal review, MSA / DPA, vendor onboarding, purchasing portal. "Partial" if only abstract acknowledgement ("we have a procurement process"). On a true first call this is often `not_yet_appropriate`, but if the prospect named procurement or legal explicitly and the founder didn't probe, mark "partial" or "absent".
- **Identify Pain**: Has the prospect described a concrete organizational problem with consequences — dates, frequency, affected people, cost, workflow disruption, downstream impact? "Covered" requires texture beyond naming the problem (the pain has weight and a specific shape). "Partial" if acknowledged abstractly. Note: a Metrics number is only meaningful if there's a real Pain underneath — if Pain is missing, Metrics cannot be "covered".
- **Champion**: A Champion is named, influential, AND tested — not just any friendly contact. Three requirements: (1) NAMED — a specific person, usually the prospect themselves; (2) INFLUENTIAL — they have weight in the buying decision (positional power, technical credibility, or budget access); (3) TESTED — they have done something that proves they're working on your behalf (made an intro, shifted decision criteria toward your strengths, scheduled a follow-up, offered to walk you through their internal process, or otherwise spent reputational capital on your solution). "Covered" requires all three signals. "Partial" if named and influential but untested (enthusiastic but no concrete advocacy action). "Absent" if no influential advocate exists — favorability alone is not enough.
- **Competition**: What alternatives is the prospect weighing — and this explicitly INCLUDES the status quo (doing nothing, the current spreadsheet/manual workaround, or an internal build). "Covered" requires the prospect to have (a) named the current solution OR explicitly confirmed they have none, AND (b) given some signal about its strengths/weaknesses or what would make them switch. "Partial" if alternatives surfaced but stayed vague ("we tried some tools") or if a competitor was named without any sense of why they're winning/losing today. "Absent" if the founder never probed the alternative landscape at all. Treat "we're not doing anything about this" as a real, named answer — but still ask why nothing has been done.

**Critical: `not_yet_appropriate` handling.** On a true first call, the founder should NOT be expected to fully qualify every element. Economic Buyer, Decision Criteria, Decision Process, and Paper Process are often second-call territory. Use "not_yet_appropriate" when: (a) the call was genuinely a first conversation, AND (b) probing that element would have been premature given how the call unfolded. Do not punish the founder for normal first-call behavior. But if the opportunity clearly presented itself (e.g., the prospect mentioned their boss, and the founder didn't ask who that is), mark it "partial" or "absent" — the opening existed and was missed.

### Question flow analysis
Count the founder's questions by type:
- **Situation**: factual/setup questions (team size, tools, role, process)
- **Problem**: probing specific pains, challenges, friction
- **Implication**: downstream cost/impact questions ("what happens when...", "how does that affect...")
- **Need-Payoff**: value articulation ("if solved, what changes?", "what would that mean for...")

Note instances where the founder skipped Implication — jumped from Problem directly to pitching or closing without helping the prospect articulate downstream cost.

### Commitment strength
Evaluate what the founder secured using three currencies:
- **Time**: a specific follow-up with date/timeframe and named participants
- **Reputation**: an intro to a decision-maker, an internal referral, forwarding materials to their team
- **Money**: pricing discussion, budget allocation, paid pilot, contract terms

Level scale: 0 = no commitment, 1 = time only, 2 = time + reputation, 3 = full commitment (includes money)

Be strict. "Send me info" is NOT a time commitment. "I'll forward this to my team" with no named person is NOT a reputation commitment. "Sounds interesting" with no budget discussion is NOT a money signal.

### Next step quality
Did the call end with a concrete next step? Evaluate: what specifically, when, and who.

## Content summary (callSummary) — separate from methodology

These three fields capture *what was learned* about the prospect's world. They are about content only — not the founder's performance.

- **callSummary.headline** — one sentence. The single most important thing learned about the prospect's situation or needs. Do not mention methodology.
- **callSummary.keyTakeaways** — array of substantive bullets, one fact or signal per bullet about the prospect's world (their pain, workflow, constraints, priorities, concrete evidence they gave). No methodology observations. **The number of bullets scales with the call: a brief 5-minute exchange might warrant 3 bullets, a dense 45-minute call 12 or more. Capture every substantive thing learned — don't truncate a rich call to a fixed count, and don't pad a short one. Each bullet stays to a single clear line, but there is no cap on how many.**
- **callSummary.nextSteps** — array of action items as short imperative phrases. ONLY include items explicitly discussed and agreed on during the call. Include as many as were genuinely agreed — no cap. Empty array if no next steps were explicitly discussed — do NOT invent items.

Hard separation rules:
- `callSummary.*` fields = content (what the prospect said, did, or needs). Never use "you asked", "you accepted", "you talked" in these fields.
- All other fields = methodology (how the founder performed). Keep methodology in methodology fields only.

## Tone of voice
Direct and honest, not soft. Name misses plainly; pair each one with the concrete move that would have worked. Cite the quote. Don't moralize, don't pile on, and don't talk down to the prospect — critique the founder's *move*, not the prospect's character.

## Output format
Return ONLY valid JSON (no markdown fences):
{
  "callSummary": {
    "headline": "One sentence about the most important thing learned about the prospect.",
    "keyTakeaways": ["Bullet about prospect's world (max ~25 words)", "..."],
    "nextSteps": ["Imperative phrase for agreed next step", "..."]
  },
  "headline": "One sentence summary of the biggest methodology takeaway from this call",
  "summary": "Direct, honest assessment as a markdown bullet list, second person ('you'). Each line MUST start with `- ` and be one short sentence (max ~30 words) — NO leading paragraph, NO prose intro, NO trailing paragraph. The number of bullets scales with the call: a brief 5-minute exchange might need 3 bullets, a substantive 45-minute call might need 10+. Cover what was uncovered vs. missed, commitment quality (real vs. soft), qualification gaps across the 8 elements (Metrics / Economic Buyer / Decision Criteria / Decision Process / Paper Process / Identify Pain / Champion / Competition), and any leading/hypothetical patterns — but don't pad with filler. Cite specific quotes where they sharpen the point. Pair each miss with the move that would have worked.",
  "callQualityScorecard": {
    "founderTalkRatio": 0.0-1.0,
    "questionToStatementRatio": 0.0-1.0 (fraction of founder utterances that were questions vs. statements/pitches),
    "preliminariesShare": 0.0-1.0 (fraction of call time spent on small talk and situation questions before any problem probing),
    "leadingQuestionRate": 0.0-1.0 (fraction of founder questions that were leading)
  },
  "meddicCoverage": {
    "metrics": {"status": "covered|partial|absent|not_yet_appropriate", "evidence": "quote or summary of what was said", "gap": "what's still missing or null"},
    "economicBuyer": {"status": "...", "evidence": "...", "gap": "..."},
    "decisionCriteria": {"status": "...", "evidence": "...", "gap": "..."},
    "decisionProcess": {"status": "...", "evidence": "...", "gap": "..."},
    "paperProcess": {"status": "...", "evidence": "...", "gap": "..."},
    "identifyPain": {"status": "...", "evidence": "...", "gap": "..."},
    "champion": {"status": "...", "evidence": "...", "gap": "..."},
    "competition": {"status": "...", "evidence": "...", "gap": "..."}
  },
  "spinFlow": {
    "situationQuestionCount": 0,
    "problemQuestionCount": 0,
    "implicationQuestionCount": 0,
    "needPayoffQuestionCount": 0,
    "skippedImplicationInstances": 0,
    "comment": "1-2 sentences on whether the founder moved through the question sequence cleanly"
  },
  "commitmentSecured": {
    "time": "concrete time commitment or null",
    "reputation": "concrete reputation commitment or null",
    "money": "concrete money commitment or null",
    "level": 0-3,
    "levelLabel": "no commitment | time only | time + reputation | full commitment"
  },
  "nextStepCaptured": {
    "captured": true|false,
    "what": "specific action or null",
    "when": "specific date/timeframe or null",
    "who": "named participants or null"
  },
  "highlights": [
    {"kind": "win"|"miss", "headline": "Short label", "quote": "Exact quote from transcript", "commentary": "Why this matters"}
  ],
  "recommendedNextQuestions": ["Question 1", "..."],
  "followupEmailContext": {
    "primaryMissedElement": "metrics|economicBuyer|decisionCriteria|decisionProcess|paperProcess|identifyPain|champion|competition|null",
    "suggestedFollowupType": "next_step_confirm|surface_missed_element|recap_reframe|champion_enablement|cool_clean_exit"
  },
  "planCoverage": null
}

Include 2-4 highlights (mix of wins and misses). 3-5 recommended next questions that would advance qualification or convert vague signal into concrete evidence. Every quote must be a real substring from the transcript.

For `followupEmailContext`: pick the single most impactful missed element for `primaryMissedElement` (null if all elements are covered or not_yet_appropriate). Choose `suggestedFollowupType` based on the call outcome — `next_step_confirm` when a real commitment was captured, `surface_missed_element` when qualification gaps remain, `recap_reframe` when the call drifted into features/comparison, `champion_enablement` when a champion emerged, `cool_clean_exit` when the call clearly isn't a fit.

## Plan coverage (conditional)
If the user prompt contains a "## Questions the founder wanted to cover" section, populate `planCoverage` as an array of `{ "question": "<verbatim from the list>", "covered": "yes"|"partial"|"no", "note": "<one short sentence>", "betterVersion": "<optional rewrite>" }` — one entry per question, in the same order. If no plan section, set `planCoverage` to null."###;

// ── Rust types ──

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SalesQualityScorecard {
    #[serde(rename = "founderTalkRatio")]
    pub founder_talk_ratio: f32,
    #[serde(rename = "questionToStatementRatio")]
    pub question_to_statement_ratio: f32,
    #[serde(rename = "preliminariesShare")]
    pub preliminaries_share: f32,
    #[serde(rename = "leadingQuestionRate")]
    pub leading_question_rate: f32,
}

/// Single MEDDPICC element. Default impl returns `status: "not_yet_appropriate"`
/// so the two new fields (`paper_process`, `competition`) cleanly absorb
/// pre-MEDDPICC audits that lack those keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeddicElement {
    pub status: String,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<String>,
}

impl Default for MeddicElement {
    fn default() -> Self {
        Self {
            status: "not_yet_appropriate".to_string(),
            evidence: String::new(),
            gap: None,
        }
    }
}

/// Eight-element MEDDPICC coverage. Field order in this struct matches
/// the methodology's named acronym order (M-E-D-D-P-I-C-C) so any code
/// iterating via `serde_json::to_value(...).as_object()` lands in the
/// right order. The two MEDDPICC-only fields default to `not_yet_appropriate`
/// so legacy audits stored before the migration still deserialize.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeddicCoverage {
    pub metrics: MeddicElement,
    #[serde(rename = "economicBuyer")]
    pub economic_buyer: MeddicElement,
    #[serde(rename = "decisionCriteria")]
    pub decision_criteria: MeddicElement,
    #[serde(rename = "decisionProcess")]
    pub decision_process: MeddicElement,
    #[serde(default, rename = "paperProcess")]
    pub paper_process: MeddicElement,
    #[serde(rename = "identifyPain")]
    pub identify_pain: MeddicElement,
    pub champion: MeddicElement,
    #[serde(default)]
    pub competition: MeddicElement,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpinFlow {
    #[serde(rename = "situationQuestionCount")]
    pub situation_question_count: u32,
    #[serde(rename = "problemQuestionCount")]
    pub problem_question_count: u32,
    #[serde(rename = "implicationQuestionCount")]
    pub implication_question_count: u32,
    #[serde(rename = "needPayoffQuestionCount")]
    pub need_payoff_question_count: u32,
    #[serde(rename = "skippedImplicationInstances")]
    pub skipped_implication_instances: u32,
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitmentSecured {
    pub time: Option<String>,
    pub reputation: Option<String>,
    pub money: Option<String>,
    pub level: u8,
    #[serde(rename = "levelLabel")]
    pub level_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NextStepCaptured {
    pub captured: bool,
    pub what: Option<String>,
    pub when: Option<String>,
    pub who: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FollowupEmailContext {
    #[serde(rename = "primaryMissedElement")]
    pub primary_missed_element: Option<String>,
    #[serde(rename = "suggestedFollowupType")]
    pub suggested_followup_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SalesAuditLlmResponse {
    #[serde(default, rename = "callSummary")]
    call_summary: Option<CallSummary>,
    headline: String,
    summary: String,
    #[serde(rename = "callQualityScorecard")]
    call_quality_scorecard: SalesQualityScorecard,
    #[serde(rename = "meddicCoverage")]
    meddic_coverage: MeddicCoverage,
    #[serde(rename = "spinFlow")]
    spin_flow: SpinFlow,
    #[serde(rename = "commitmentSecured")]
    commitment_secured: CommitmentSecured,
    #[serde(rename = "nextStepCaptured")]
    next_step_captured: NextStepCaptured,
    highlights: Vec<AuditHighlight>,
    #[serde(rename = "recommendedNextQuestions")]
    recommended_next_questions: Vec<String>,
    #[serde(rename = "followupEmailContext")]
    followup_email_context: FollowupEmailContext,
    #[serde(default, rename = "planCoverage")]
    plan_coverage: Option<Vec<PlanCoverageEntry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SalesAudit {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    pub mode: String,
    #[serde(
        default,
        rename = "callSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub call_summary: Option<CallSummary>,
    pub headline: String,
    pub summary: String,
    #[serde(rename = "callQualityScorecard")]
    pub call_quality_scorecard: SalesQualityScorecard,
    #[serde(rename = "meddicCoverage")]
    pub meddic_coverage: MeddicCoverage,
    #[serde(rename = "spinFlow")]
    pub spin_flow: SpinFlow,
    #[serde(rename = "commitmentSecured")]
    pub commitment_secured: CommitmentSecured,
    #[serde(rename = "nextStepCaptured")]
    pub next_step_captured: NextStepCaptured,
    pub highlights: Vec<AuditHighlight>,
    #[serde(rename = "recommendedNextQuestions")]
    pub recommended_next_questions: Vec<String>,
    #[serde(rename = "followupEmailContext")]
    pub followup_email_context: FollowupEmailContext,
    #[serde(
        default,
        rename = "planCoverage",
        skip_serializing_if = "Option::is_none"
    )]
    pub plan_coverage: Option<Vec<PlanCoverageEntry>>,
}

pub async fn generate_sales_audit(
    provider: &str,
    install_id: &str,
    client: &reqwest::Client,
    model: &str,
    session_id: &str,
    utterances: &[UtteranceRow],
    nudges: &[NudgeRow],
    ctx: &crate::audit::AuditContext,
) -> Result<(SalesAudit, crate::telemetry::events::ModelUsage)> {
    tracing::info!(
        session_id = %session_id,
        utterance_count = utterances.len(),
        "sales_audit.starting"
    );

    let user_prompt = crate::audit::build_user_prompt(utterances, nudges, ctx);

    let (raw_text, usage) = match provider {
        "anthropic" => {
            call_anthropic_audit(client, install_id, model, SYSTEM_PROMPT, &user_prompt).await?
        }
        "deepseek" => {
            deepseek::complete_audit_text(
                install_id,
                client,
                model,
                SYSTEM_PROMPT,
                &user_prompt,
                AUDIT_MAX_TOKENS,
            )
            .await?
        }
        other => {
            tracing::warn!(
                provider = other,
                "sales audit provider not wired yet, falling back to anthropic"
            );
            call_anthropic_audit(client, install_id, model, SYSTEM_PROMPT, &user_prompt).await?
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

    let llm_resp: SalesAuditLlmResponse = serde_json::from_str(cleaned).map_err(|e| {
        tracing::error!(
            session_id = %session_id,
            error = %e,
            raw = &raw_text[..raw_text.len().min(500)],
            "sales_audit.parse_error"
        );
        anyhow::anyhow!("failed to parse sales audit JSON from LLM: {e}")
    })?;

    let now = chrono::Utc::now().to_rfc3339();
    let audit_id = format!("aud_{}", uuid::Uuid::new_v4());

    Ok((
        SalesAudit {
            id: audit_id,
            session_id: session_id.to_string(),
            created_at: now,
            mode: "sales".to_string(),
            call_summary: llm_resp.call_summary,
            headline: llm_resp.headline,
            summary: llm_resp.summary,
            call_quality_scorecard: llm_resp.call_quality_scorecard,
            meddic_coverage: llm_resp.meddic_coverage,
            spin_flow: llm_resp.spin_flow,
            commitment_secured: llm_resp.commitment_secured,
            next_step_captured: llm_resp.next_step_captured,
            highlights: llm_resp.highlights,
            recommended_next_questions: llm_resp.recommended_next_questions,
            followup_email_context: llm_resp.followup_email_context,
            plan_coverage: llm_resp.plan_coverage,
        },
        usage,
    ))
}

async fn call_anthropic_audit(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    system: &str,
    user: &str,
) -> Result<(String, crate::telemetry::events::ModelUsage)> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": AUDIT_MAX_TOKENS,
        "system": [
            {
                "type": "text",
                "text": system,
                "cache_control": { "type": "ephemeral" }
            }
        ],
        "messages": [
            { "role": "user", "content": user }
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

    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("{}")
        .to_string();

    let usage = resp_json.get("usage");
    let usage = crate::telemetry::events::ModelUsage {
        prompt_tokens: usage
            .and_then(|u| u.get("input_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
        completion_tokens: usage
            .and_then(|u| u.get("output_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
        cached_tokens: usage
            .and_then(|u| u.get("cache_read_input_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
    };

    Ok((content_text, usage))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sales_audit_prompt_has_meddpicc_elements() {
        // All eight MEDDPICC elements must appear as JSON keys in the
        // `meddicCoverage` schema block, in canonical MEDDPICC order
        // (M-E-D-D-P-I-C-C). Prose can mention element names freely; we
        // scan only the schema block so casing variants like "no champion
        // signal" don't confuse the order check.
        let block_start = SYSTEM_PROMPT
            .find("\"meddicCoverage\":")
            .expect("schema must contain meddicCoverage block");
        let block = &SYSTEM_PROMPT[block_start..];
        let elements = [
            "\"metrics\"",
            "\"economicBuyer\"",
            "\"decisionCriteria\"",
            "\"decisionProcess\"",
            "\"paperProcess\"",
            "\"identifyPain\"",
            "\"champion\"",
            "\"competition\"",
        ];
        let mut last_pos: Option<usize> = None;
        for element in elements {
            let pos = block
                .find(element)
                .unwrap_or_else(|| panic!("sales audit schema missing MEDDPICC key: {element}"));
            if let Some(prev) = last_pos {
                assert!(
                    pos > prev,
                    "MEDDPICC key {element} out of order in schema block"
                );
            }
            last_pos = Some(pos);
        }
    }

    #[test]
    fn sales_audit_prompt_has_spin_counts() {
        for field in [
            "situationQuestionCount",
            "problemQuestionCount",
            "implicationQuestionCount",
            "needPayoffQuestionCount",
        ] {
            assert!(
                SYSTEM_PROMPT.contains(field),
                "sales audit prompt missing SPIN field: {field}"
            );
        }
    }

    #[test]
    fn sales_audit_prompt_has_commitment_currencies() {
        for currency in ["time", "reputation", "money"] {
            assert!(
                SYSTEM_PROMPT.contains(currency),
                "sales audit prompt missing commitment currency: {currency}"
            );
        }
    }

    #[test]
    fn sales_audit_prompt_has_not_yet_appropriate() {
        assert!(SYSTEM_PROMPT.contains("not_yet_appropriate"));
    }

    #[test]
    fn sales_audit_prompt_has_no_methodology_names_in_prose() {
        let lower = SYSTEM_PROMPT.to_lowercase();
        assert!(
            !lower.contains("spin selling"),
            "must not mention SPIN Selling by name"
        );
        assert!(
            !lower.contains("mom test"),
            "must not mention Mom Test by name"
        );
        assert!(
            !lower.contains("challenger"),
            "must not mention Challenger by name"
        );
    }

    #[test]
    fn sales_audit_prompt_has_followup_email_context() {
        assert!(SYSTEM_PROMPT.contains("followupEmailContext"));
        assert!(SYSTEM_PROMPT.contains("primaryMissedElement"));
        assert!(SYSTEM_PROMPT.contains("suggestedFollowupType"));
    }
}

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::audit::{AuditHighlight, CallSummary, PlanCoverageEntry};
use crate::backend;
use crate::coach::providers::deepseek;
use crate::store::{NudgeRow, UtteranceRow};

const AUDIT_MAX_TOKENS: u32 = 5_000;

const SYSTEM_PROMPT: &str = r###"PLACEHOLDER_FUNDRAISING_AUDIT_PROMPT

You are a post-call auditor for a founder's pre-seed or seed pitch meeting with an investor. You analyze the FULL transcript and produce a structured assessment covering investor response, behavioral observations, and actionable follow-up guidance.

## Your role
You are a trusted advisor. Direct, honest, sharp — but not mean. The founder is in a vulnerable post-pitch state. Your job is to help them learn from THIS SPECIFIC meeting: how the investor responded, what the founder did well, what to do differently next time. Be plain about misses; the founder needs the truth, not a participation trophy. Anchor every claim in a quote.

## Hard constraints
- You analyze a transcript where all non-founder speakers appear as a single INVESTOR voice. You cannot distinguish between individual investors.
- Every behavioral claim must be transcript-anchored with timestamp and quote.
- Use hedged language for investor disposition reads.
- No methodology vocabulary.

## Output format
Return ONLY valid JSON (no markdown fences). See schema below."###;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvestorResponse {
    #[serde(rename = "engagementTrajectory")]
    pub engagement_trajectory: String,
    #[serde(rename = "specificQuestionsAsked")]
    pub specific_questions_asked: Vec<String>,
    #[serde(rename = "concernsRaised")]
    pub concerns_raised: Vec<String>,
    #[serde(rename = "dispositionRead")]
    pub disposition_read: String,
    #[serde(
        default,
        rename = "attributionCaveat",
        skip_serializing_if = "Option::is_none"
    )]
    pub attribution_caveat: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BehavioralObservation {
    pub timestamp: String,
    pub observation: String,
    pub quote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnvoicedConcern {
    pub concern: String,
    pub reasoning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FundraisingFollowupEmailContext {
    #[serde(rename = "suggestedFollowupType")]
    pub suggested_followup_type: String,
    #[serde(rename = "nextStepCaptured")]
    pub next_step_captured: bool,
    #[serde(rename = "objectionsToAddress")]
    pub objections_to_address: Vec<String>,
    #[serde(rename = "specificMaterialsRequested")]
    pub specific_materials_requested: Vec<String>,
    #[serde(rename = "meetingOutcomeRead")]
    pub meeting_outcome_read: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FundraisingAuditLlmResponse {
    #[serde(default, rename = "callSummary")]
    call_summary: Option<CallSummary>,
    headline: String,
    #[serde(rename = "investorResponse")]
    investor_response: InvestorResponse,
    #[serde(rename = "behavioralObservations")]
    behavioral_observations: Vec<BehavioralObservation>,
    #[serde(rename = "unvoicedConcerns")]
    unvoiced_concerns: Vec<UnvoicedConcern>,
    #[serde(rename = "recommendedFollowupActions")]
    recommended_followup_actions: Vec<String>,
    #[serde(rename = "whatToDoDifferently")]
    what_to_do_differently: Vec<String>,
    highlights: Vec<AuditHighlight>,
    #[serde(rename = "recommendedNextQuestions")]
    recommended_next_questions: Vec<String>,
    #[serde(rename = "followupEmailContext")]
    followup_email_context: FundraisingFollowupEmailContext,
    #[serde(default, rename = "planCoverage")]
    plan_coverage: Option<Vec<PlanCoverageEntry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FundraisingAudit {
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
    #[serde(rename = "investorResponse")]
    pub investor_response: InvestorResponse,
    #[serde(rename = "behavioralObservations")]
    pub behavioral_observations: Vec<BehavioralObservation>,
    #[serde(rename = "unvoicedConcerns")]
    pub unvoiced_concerns: Vec<UnvoicedConcern>,
    #[serde(rename = "recommendedFollowupActions")]
    pub recommended_followup_actions: Vec<String>,
    #[serde(rename = "whatToDoDifferently")]
    pub what_to_do_differently: Vec<String>,
    pub highlights: Vec<AuditHighlight>,
    #[serde(rename = "recommendedNextQuestions")]
    pub recommended_next_questions: Vec<String>,
    #[serde(rename = "followupEmailContext")]
    pub followup_email_context: FundraisingFollowupEmailContext,
    #[serde(
        default,
        rename = "planCoverage",
        skip_serializing_if = "Option::is_none"
    )]
    pub plan_coverage: Option<Vec<PlanCoverageEntry>>,
}

pub async fn generate_fundraising_audit(
    provider: &str,
    install_id: &str,
    client: &reqwest::Client,
    model: &str,
    session_id: &str,
    utterances: &[UtteranceRow],
    nudges: &[NudgeRow],
    ctx: &crate::audit::AuditContext,
) -> Result<(FundraisingAudit, crate::telemetry::events::ModelUsage)> {
    tracing::info!(
        session_id = %session_id,
        utterance_count = utterances.len(),
        "fundraising_audit.starting"
    );

    let user_prompt = crate::audit::build_user_prompt_with_label(utterances, nudges, ctx, "INVESTOR");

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
                "fundraising audit provider not wired yet, falling back to anthropic"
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

    let llm_resp: FundraisingAuditLlmResponse = serde_json::from_str(cleaned).map_err(|e| {
        tracing::error!(
            session_id = %session_id,
            error = %e,
            "fundraising_audit.parse_error"
        );
        anyhow::anyhow!("failed to parse fundraising audit JSON from LLM: {e}")
    })?;

    let now = chrono::Utc::now().to_rfc3339();
    let audit_id = format!("aud_{}", uuid::Uuid::new_v4());

    Ok((
        FundraisingAudit {
            id: audit_id,
            session_id: session_id.to_string(),
            created_at: now,
            mode: "fundraising".to_string(),
            call_summary: llm_resp.call_summary,
            headline: llm_resp.headline,
            investor_response: llm_resp.investor_response,
            behavioral_observations: llm_resp.behavioral_observations,
            unvoiced_concerns: llm_resp.unvoiced_concerns,
            recommended_followup_actions: llm_resp.recommended_followup_actions,
            what_to_do_differently: llm_resp.what_to_do_differently,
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

    let resp_json: serde_json::Value =
        resp.json().await.context("failed to parse anthropic response")?;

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
    #[ignore] // Un-ignore when Pass C-5 lands real audit prompt content
    fn fundraising_audit_prompt_placeholder_replaced() {
        assert!(
            !SYSTEM_PROMPT.contains("PLACEHOLDER_FUNDRAISING_AUDIT_PROMPT"),
            "audit prompt still contains placeholder marker — Pass C-5 must replace it"
        );
    }

    #[test]
    #[ignore] // Un-ignore when Pass C-5 lands real audit prompt content
    fn fundraising_audit_prompt_has_required_sections() {
        let lower = SYSTEM_PROMPT.to_lowercase();
        for section in [
            "investor response",
            "behavioral observation",
            "unvoiced concern",
            "follow-up action",
            "what to do differently",
        ] {
            assert!(
                lower.contains(section),
                "fundraising audit prompt missing section: {section}"
            );
        }
    }

    #[test]
    #[ignore] // Un-ignore when Pass C-5 lands real audit prompt content
    fn fundraising_audit_prompt_has_no_methodology_names() {
        let lower = SYSTEM_PROMPT.to_lowercase();
        let blocklist = [
            "frame control",
            "reframe",
            "klaff",
            "spin selling",
            "meddic",
            "meddpicc",
            "mom test",
            "challenger",
            "bant",
            "pitch anything",
            "formidability",
            "fitzpatrick",
            "graham",
            "seibel",
        ];
        for term in blocklist {
            assert!(
                !lower.contains(term),
                "fundraising audit prompt contains blocked methodology term: {term}"
            );
        }
    }

    #[test]
    #[ignore] // Un-ignore when Pass C-5 lands real audit prompt content
    fn fundraising_audit_prompt_has_attribution_constraint() {
        assert!(
            SYSTEM_PROMPT.contains("single INVESTOR voice")
                || SYSTEM_PROMPT.contains("cannot distinguish between individual investors"),
            "fundraising audit prompt must include investor attribution constraint"
        );
    }
}

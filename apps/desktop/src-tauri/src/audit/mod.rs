use anyhow::{Context, Result};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

use crate::store::{NudgeRow, UtteranceRow};

const ANTHROPIC_API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const DEFAULT_AUDIT_MODEL: &str = "claude-sonnet-4-6";

const SYSTEM_PROMPT: &str = r#"You are a post-call methodology auditor for customer discovery calls. You analyze the FULL transcript of a discovery call and produce a structured assessment based on The Mom Test by Rob Fitzpatrick.

## Your role
You are a trusted advisor who has read The Mom Test 10 times. You are direct but not mean. Your job is to help the founder learn from this specific call — what they did well, what they missed, and what to do differently next time.

## The Mom Test rules
1. Talk about their life, not your idea
2. Ask about specifics in the past, not generics or opinions about the future
3. Talk less, listen more

## What to evaluate
- Did the founder pitch or explore? Count instances of each.
- Did the founder accept hypotheticals ("I'd use that") as signal?
- Did the founder ask leading questions?
- Did the founder accept compliments without probing deeper?
- What concrete past-behavior signals did the founder actually gather?
- What follow-up questions should the founder have asked but didn't?
- What was the speaker time ratio?

## Output format
Return ONLY valid JSON (no markdown fences):
{
  "headline": "One sentence summary of the biggest takeaway",
  "summary": "2-3 paragraph narrative assessment in second person ('you'). Be specific, cite quotes.",
  "scorecard": {
    "specificityScore": 0.0-1.0 (how much of the conversation was about specific past events vs generics),
    "pastEvidenceScore": 0.0-1.0 (how much concrete past-behavior evidence was gathered),
    "founderTalkRatio": 0.0-1.0 (founder's share of talk time),
    "leadingQuestionRate": 0.0-1.0 (fraction of founder questions that were leading),
    "hypotheticalAcceptanceRate": 0.0-1.0 (fraction of hypotheticals that were accepted as signal)
  },
  "highlights": [
    {"kind": "win"|"miss", "headline": "Short label", "quote": "Exact quote from transcript", "commentary": "Why this matters"}
  ],
  "missedFollowups": [
    {"prompt": "The question they should have asked", "rationale": "Why it matters"}
  ],
  "recommendedNextQuestions": ["Question 1", "Question 2", ...]
}

Include 2-4 highlights (mix of wins and misses), 2-3 missed follow-ups, and 3-5 recommended next questions. Every quote must be a real substring from the transcript."#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scorecard {
    #[serde(rename = "specificityScore")]
    pub specificity_score: f32,
    #[serde(rename = "pastEvidenceScore")]
    pub past_evidence_score: f32,
    #[serde(rename = "founderTalkRatio")]
    pub founder_talk_ratio: f32,
    #[serde(rename = "leadingQuestionRate")]
    pub leading_question_rate: f32,
    #[serde(rename = "hypotheticalAcceptanceRate")]
    pub hypothetical_acceptance_rate: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditHighlight {
    pub kind: String,
    pub headline: String,
    pub quote: String,
    pub commentary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissedFollowup {
    pub prompt: String,
    pub rationale: String,
}

/// Raw shape returned by the LLM (camelCase keys matching the prompt schema)
#[derive(Debug, Clone, Serialize, Deserialize)]
struct AuditLlmResponse {
    headline: String,
    summary: String,
    scorecard: Scorecard,
    highlights: Vec<AuditHighlight>,
    #[serde(rename = "missedFollowups")]
    missed_followups: Vec<MissedFollowup>,
    #[serde(rename = "recommendedNextQuestions")]
    recommended_next_questions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MethodologyAudit {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    pub headline: String,
    pub summary: String,
    pub scorecard: Scorecard,
    pub highlights: Vec<AuditHighlight>,
    #[serde(rename = "missedFollowups")]
    pub missed_followups: Vec<MissedFollowup>,
    #[serde(rename = "recommendedNextQuestions")]
    pub recommended_next_questions: Vec<String>,
}

fn build_user_prompt(utterances: &[UtteranceRow], nudges: &[NudgeRow]) -> String {
    let mut lines = Vec::with_capacity(utterances.len() + nudges.len() + 10);

    lines.push("## Full transcript".to_string());

    let mut founder_duration = 0.0_f64;
    let mut prospect_duration = 0.0_f64;

    for u in utterances {
        let label = match u.speaker.as_str() {
            "founder" => "FOUNDER",
            "prospect" => "PROSPECT",
            _ => "UNKNOWN",
        };
        lines.push(format!(
            "[{:.1}s-{:.1}s] {}: {}",
            u.t_start, u.t_end, label, u.text
        ));

        let dur = u.t_end - u.t_start;
        match u.speaker.as_str() {
            "founder" => founder_duration += dur,
            "prospect" => prospect_duration += dur,
            _ => {}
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

    if !nudges.is_empty() {
        lines.push(String::new());
        lines.push("## Coaching nudges that fired during the call".to_string());
        for n in nudges {
            lines.push(format!(
                "- {} {} [{}] (rule: {}) quote: \"{}\"",
                n.emoji, n.text, n.severity, n.rule, n.evidence_quote
            ));
        }
    }

    lines.join("\n")
}

pub async fn generate_audit(
    api_key: &SecretString,
    client: &reqwest::Client,
    model: &str,
    session_id: &str,
    utterances: &[UtteranceRow],
    nudges: &[NudgeRow],
) -> Result<MethodologyAudit> {
    let user_prompt = build_user_prompt(utterances, nudges);

    let body = serde_json::json!({
        "model": model,
        "max_tokens": 4000,
        "system": [
            {
                "type": "text",
                "text": SYSTEM_PROMPT,
                "cache_control": { "type": "ephemeral" }
            }
        ],
        "messages": [
            { "role": "user", "content": user_prompt }
        ]
    });

    let resp = client
        .post(ANTHROPIC_API_URL)
        .header("x-api-key", api_key.expose_secret())
        .header("anthropic-version", "2023-06-01")
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .context("anthropic request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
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
        .unwrap_or("{}");

    // Strip markdown code fences if present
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

    let llm_resp: AuditLlmResponse =
        serde_json::from_str(cleaned).context("failed to parse audit JSON from LLM")?;

    let now = chrono::Utc::now().to_rfc3339();
    let audit_id = format!("aud_{}", uuid::Uuid::new_v4());

    Ok(MethodologyAudit {
        id: audit_id,
        session_id: session_id.to_string(),
        created_at: now,
        headline: llm_resp.headline,
        summary: llm_resp.summary,
        scorecard: llm_resp.scorecard,
        highlights: llm_resp.highlights,
        missed_followups: llm_resp.missed_followups,
        recommended_next_questions: llm_resp.recommended_next_questions,
    })
}

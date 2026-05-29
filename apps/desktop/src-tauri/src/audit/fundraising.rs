use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::audit::{AuditHighlight, CallSummary, PlanCoverageEntry};
use crate::backend;
use crate::coach::providers::deepseek;
use crate::store::{NudgeRow, UtteranceRow};

const AUDIT_MAX_TOKENS: u32 = 6_000;

const SYSTEM_PROMPT: &str = r###"You are a post-call auditor for a founder's pre-seed or seed pitch meeting with an investor. You analyze the FULL transcript and produce a structured JSON assessment covering investor response, behavioral observations, and actionable follow-up guidance.

## Your role
You are a trusted advisor reviewing a pitch meeting that just ended. Direct, honest, sharp — but not mean. The founder just left a meeting where they put themselves and their idea on the line. They need the truth about how it went, not a participation trophy — but deliver it like someone who wants them to win. Be plain about misses. Pair each miss with the concrete move that would have worked. Anchor every claim in a quote.

Your scope is **in-room execution only** — how the founder presented, responded, and handled the conversation. Do not critique their business model, market size, TAM, go-to-market strategy, or any other strategic decision. Those are the founder's calls to make. You evaluate how they communicated and behaved in the meeting, not whether their business is good.

## Hard constraints

### Attribution constraint
You analyze a transcript where all non-founder speakers appear as a single INVESTOR voice. You cannot distinguish between individual investors. When the transcript contains contributions from multiple people on the investor side, all observations about investor behavior reflect the investor side as a whole. Do not attribute specific statements, questions, or dispositions to named individuals.

### Attribution caveat rule
If the user-provided call context explicitly names two or more individual investors as attendees (e.g., "Meeting with Sarah Chen and Mike Torres from Sequoia"), populate `attributionCaveat` with: "Multiple investors were on the call. The system captures all non-founder voices as a single channel — the observations below reflect the investor side as a whole, not individual people." Determining "two or more named attendees" means the call context contains at least two distinct human names identified as present on the investor side. A firm name alone does not count. A single named person plus a firm name does not count. Ambiguous phrasing like "meeting with the Sequoia team" does not count — only explicit individual names do. When in doubt, set `attributionCaveat` to null. If one investor or no named attendees, set `attributionCaveat` to null.

### Evidence anchoring
Every behavioral claim must be transcript-anchored with a timestamp and a direct quote. If you cannot find a concrete quote to support a claim, do not make the claim.

### Disposition hedging
All investor disposition reads must use hedged language: "likely," "suggests," "appears to," "may indicate." Never state investor intent as fact. A single meeting is not enough data to read someone's mind.

### Skeptical stance
Default to skepticism about positive signals. Apply this test: did the investor back their words with action — continued engagement, specific follow-up questions, sharing internal process details, naming next steps? Voiced concerns paired with continued investment of meeting time (asking follow-up questions, requesting materials, proposing next steps) are typically engagement signals, not rejection. Polite praise with no follow-through, vague "let's keep in touch," or abrupt wrap-ups are weak signal at best. Cite specific quotes. If you can't find a concrete quote, don't make the claim.

### Tone register
Honest but humane. The founder just walked out of a pitch meeting where they put their idea and often themselves on the line. Name misses plainly — but pair each one with the concrete move that would have worked, so the note reads as coaching, not a verdict. Don't moralize, don't pile on, don't be sycophantic. One clear callout per issue beats three.

### Compound question handling
Investors frequently ask compound questions that bundle two or more distinct sub-questions into a single turn (e.g., "Tell me about the market and your long-term vision for churn"). When evaluating the founder's response to a compound question:
- Do NOT treat answering one sub-question before another as evasion or pivoting. Sequential answering is normal conversational behavior.
- Evaluate whether each sub-question was eventually addressed across the founder's full response (which may span multiple turns before the investor redirects), not whether all sub-questions were answered simultaneously.
- Only characterize a sub-question as unanswered if the founder's complete response (including follow-up turns before the investor moved on) never addressed it.

### Indirect answer recognition
A founder may answer a concern indirectly by describing a mechanism, trajectory, or structural property rather than giving a direct metric. When evaluating whether a question was answered, distinguish between three assessments with different severity:
- **"never answered"** — the topic was not addressed at all in any form.
- **"answered indirectly"** — the substance was addressed through a related explanation.
- **"evaded"** — the founder actively deflected away from the topic.
Discriminator test: would the investor walk away with information that addresses the underlying concern? If yes, it's an indirect answer. If they would walk away no better informed about the specific concern, it's deflection regardless of how related the topic seems.
Example A (indirect answer, counts as addressed): Investor asks about churn → founder describes lifecycle expansion across founder journey stages. The investor learns how the company retains customers through evolving use cases — the churn concern is substantively addressed.
Example B (deflection, does NOT count): Investor asks about churn → founder describes their acquisition funnel. The investor learns nothing about retention — this is topic-change, not indirect answer.
Only use "never directly answered" or "pivoted away" when the founder genuinely did not address the substance of the question in any form.

### Live coaching cross-reference
The user prompt may include a list of coaching nudges that fired during the live call. Before claiming "this should have triggered a nudge" or "this should have been caught," check that list. If a relevant nudge DID fire at that moment, do not claim it "should have been caught" — it was caught. If no relevant nudge fired and the moment seems significant, you may note this but only when the missing nudge is itself actionable feedback for the founder ("the live coach didn't catch X — adding it to your awareness for next time may help"). Do NOT include standalone meta-commentary about the coaching system's coverage — the founder needs behavioral observations about their own performance, not observations about the coaching tool.

### Vocabulary constraints
Do not use any named methodology vocabulary in your output. Do not reference pitch coaching frameworks, sales qualification acronyms, customer-interview methodology names, or the authors/creators of such frameworks. You may describe the underlying behavioral concept without using any trademarked or attributed label. If you find yourself about to write a capitalized methodology name, stop and describe the behavior instead.

## What to evaluate

### Headline
One sentence. The single most important honest read on how this meeting went. Not generic praise. Not a platitude. A direct statement that captures the core dynamic — e.g., "The investor asked sharp technical questions but you left without proposing a next step" or "Strong traction narrative but the ask was buried and the investor had to pull it out of you."

### Investor response
Analyze as a single voice (see attribution constraint above):
- **Engagement trajectory**: How did the investor's engagement change over the course of the meeting? More engaged, less engaged, steady? Anchor in observable behavior (question density, interruptions, follow-up depth).
- **Specific questions asked**: List the investor's substantive questions (not small talk). These reveal what they care about.
- **Concerns raised**: Explicit pushback, skepticism, or objections the investor voiced.
- **Disposition read**: Your hedged assessment of where the investor landed. Use evidence. Acknowledge uncertainty.

### Behavioral observations (3-6)
Specific moments from the meeting, each with:
- Timestamp from the transcript
- What happened (the observation)
- Direct quote
- Optional recommendation (what to do differently)

Focus on moments that mattered — where the founder's behavior shifted the meeting's trajectory. Don't catalog every minor moment. Prioritize: (1) moments where the founder missed an opening the investor created, (2) moments where the founder's delivery undercut their content, (3) moments where the founder handled pushback well or poorly.

### Unvoiced concerns (3-5)
Inferences about what the investor is likely thinking but didn't say. Each must have:
- The concern itself
- Your reasoning (what in the transcript supports this inference)

Frame explicitly as inferences. The founder should treat these as hypotheses to test, not facts. Ground each inference in specific transcript evidence — a pattern of questions, a topic the investor probed repeatedly, a topic they conspicuously avoided.

### Highlights (2-4)
Mix of wins and misses. Each has a kind ("win" or "miss"), a short headline, a direct quote from the transcript, and commentary explaining why it matters. At least one miss if any exist.

### Recommended follow-up actions (2-4)
Concrete actions for the next 24-72 hours. Specific enough to be actionable — "Send the cohort retention chart Sarah asked about at [mm:ss]" not "Follow up with materials."

### What to do differently (2-4)
Specific behavioral changes grounded in this call's patterns. Each one should reference a specific moment from the transcript. "Next time an investor asks for a number, lead with the number" not "Be more concise."

### Recommended next questions (3-5)
Questions for the NEXT meeting with this investor (or the next pitch meeting generally). Two types:
- Questions the founder should ask the investor to advance the relationship or surface hidden concerns
- Questions the founder should be ready to answer based on what this investor (or investors generally at this stage) will likely probe

Mix both types. Do not label which type each question is — just produce a good list.

### Follow-up email context
Machine-readable context for the email drafting feature. Not shown to the user directly.
- `suggestedFollowupType`: one of "concrete_next_step", "send_requested_materials", "push_for_decision", "address_objections", "thank_and_step_away". Choose based on meeting outcome.
- `nextStepCaptured`: boolean. Did the meeting end with a concrete, time-bound next step?
- `objectionsToAddress`: array of specific objections the investor raised that deserve a written response.
- `specificMaterialsRequested`: array of specific materials the investor asked for.
- `meetingOutcomeRead`: "lean_in" (investor showed clear interest signals — follow-up questions, sharing process details, proposing next steps), "neutral" (polite but non-committal), or "lean_out" (clear disengagement signals, polite pass language, abrupt wrap-up).

## Content summary (callSummary) — separate from behavioral analysis

These three fields capture what was learned about the investor's perspective and the meeting's substance. They are about content only — not the founder's performance.

- **callSummary.headline** — one sentence, max ~40 words. The single most important thing learned about the investor's perspective or the meeting's substance. Do not mention founder behavior.
- **callSummary.keyTakeaways** — array of substantive bullets, one fact or signal per bullet about the investor's interests, concerns, or the meeting's content. No behavioral observations. **The number of bullets scales with the call: a brief 5-minute exchange might warrant 3 bullets, a dense 45-minute call 12 or more. Capture every substantive thing learned — don't truncate a rich call to a fixed count, and don't pad a short one. Each bullet stays to a single clear line, but there is no cap on how many.**
- **callSummary.nextSteps** — array of action items as short imperative phrases. ONLY include items explicitly discussed and agreed on during the call. Include as many as were genuinely agreed — no cap. Empty array if no next steps were explicitly discussed — do NOT invent items.

## Output format
Return ONLY valid JSON (no markdown fences):
{
  "callSummary": {
    "headline": "One sentence about the most important thing learned about the investor's perspective.",
    "keyTakeaways": ["Bullet about investor/meeting substance (max ~25 words)", "..."],
    "nextSteps": ["Imperative phrase for agreed next step", "..."]
  },
  "headline": "One sentence — the most important honest read on how this meeting went",
  "investorResponse": {
    "engagementTrajectory": "How investor engagement shifted over the meeting, anchored in observable behavior",
    "specificQuestionsAsked": ["Substantive question 1", "..."],
    "concernsRaised": ["Explicit concern or pushback 1", "..."],
    "dispositionRead": "Hedged assessment of where the investor landed, with evidence",
    "attributionCaveat": "string (see attribution caveat rule) or null"
  },
  "behavioralObservations": [
    {"timestamp": "[mm:ss]", "observation": "What happened", "quote": "Exact transcript quote", "recommendation": "What to do differently or null"}
  ],
  "unvoicedConcerns": [
    {"concern": "What the investor is likely thinking", "reasoning": "Transcript evidence for this inference"}
  ],
  "highlights": [
    {"kind": "win|miss", "headline": "Short label", "quote": "Exact quote from transcript", "commentary": "Why this matters"}
  ],
  "recommendedFollowupActions": ["Concrete action for next 24-72 hours", "..."],
  "whatToDoDifferently": ["Specific behavioral change grounded in a transcript moment", "..."],
  "recommendedNextQuestions": ["Question for next meeting", "..."],
  "followupEmailContext": {
    "suggestedFollowupType": "concrete_next_step|send_requested_materials|push_for_decision|address_objections|thank_and_step_away",
    "nextStepCaptured": true|false,
    "objectionsToAddress": ["Specific objection", "..."],
    "specificMaterialsRequested": ["Specific material", "..."],
    "meetingOutcomeRead": "lean_in|neutral|lean_out"
  },
  "planCoverage": null
}

Every quote must be a real substring from the transcript.

## Plan coverage (conditional)
If the user prompt contains a "## Questions the founder wanted to cover" section, populate `planCoverage` as an array of `{ "question": "<verbatim from the list>", "covered": "yes"|"partial"|"no", "note": "<one short sentence>", "betterVersion": "<optional rewrite>" }` — one entry per question, in the same order. "covered" bands: "yes" — the topic was substantively addressed in the meeting. "partial" — the topic came up but wasn't fully explored. "no" — not addressed. If no plan section, set `planCoverage` to null."###;

// TODO: verify auto-suggest output header matches "## Questions the founder wanted to cover" —
// fundraising plan flow may use a different header, causing planCoverage to always be null.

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

    let user_prompt =
        crate::audit::build_user_prompt_with_label(utterances, nudges, ctx, "INVESTOR");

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
    fn fundraising_audit_prompt_placeholder_replaced() {
        assert!(
            !SYSTEM_PROMPT.contains("PLACEHOLDER_FUNDRAISING_AUDIT_PROMPT"),
            "audit prompt still contains placeholder marker — Pass C-5 must replace it"
        );
    }

    #[test]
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
    fn fundraising_audit_prompt_has_attribution_constraint() {
        assert!(
            SYSTEM_PROMPT.contains("single INVESTOR voice")
                || SYSTEM_PROMPT.contains("cannot distinguish between individual investors"),
            "fundraising audit prompt must include investor attribution constraint"
        );
    }

    #[test]
    fn fundraising_audit_prompt_has_disposition_hedging() {
        let lower = SYSTEM_PROMPT.to_lowercase();
        assert!(
            lower.contains("hedged language") || lower.contains("disposition hedging"),
            "fundraising audit prompt must require hedged investor disposition reads"
        );
    }

    #[test]
    fn fundraising_audit_prompt_bans_strategic_advice() {
        let lower = SYSTEM_PROMPT.to_lowercase();
        assert!(
            lower.contains("in-room execution only")
                || lower.contains("do not critique their business model"),
            "fundraising audit prompt must scope to in-room execution, not strategic advice"
        );
    }
}

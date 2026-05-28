//! Call-level state extraction loop for Sales Mode.
//!
//! Runs every 90 seconds alongside the coach (12s) and guidance (15s) loops.
//! Reads new utterances since the last tick, asks Haiku which monotonic
//! boolean flags should flip, and merges them into the shared `CallState`.
//!
//! Discovery Mode sessions never spawn this loop.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

use crate::backend;
use crate::coach::coach_loop::TranscriptBuffer;
use crate::store::Store;

const STATE_TICK: Duration = Duration::from_secs(90);
pub const DEFAULT_STATE_MODEL: &str = "claude-haiku-4-5-20251001";
const MAX_TOKENS: u32 = 200;

pub const STATE_EXTRACTION_PROMPT: &str = r#"You are a call-state tracker for a founder's first sales conversation with a prospect. You maintain a set of boolean flags that summarize what has happened across the ENTIRE call so far. You receive the flags' current values and a batch of new transcript utterances. Your job: decide which flags (if any) should flip from false to true based on the new content.

## Flag definitions

Each flag is monotonic — once true, it stays true for the rest of the call.

1. budget_surfaced
   FLIP TO TRUE when: either party explicitly mentions budget, spend, pricing, cost allocation, procurement process, how they fund tools in this area, or a specific dollar amount related to the problem or solution category. Includes: "we have budget for this", "we spend $X on...", "our team doesn't have budget for new tools right now", "who owns the budget for..."
   STAY FALSE when: general cost complaints ("it's expensive"), ROI discussion about the problem itself ("costs us time"), or mentions of competitor pricing in passing without connecting to their own budget.

2. commitment_captured
   FLIP TO TRUE when: either party commits to a SPECIFIC next action that has at least one of: a date/timeframe, named participants, or a concrete deliverable. Examples: "let's schedule 30 minutes next Tuesday", "I'll get you in front of our VP of Sales", "send me a pilot proposal and I'll review it by Friday", "let's do a paid proof-of-concept starting next month."
   STAY FALSE when: vague follow-ups ("let's stay in touch", "send me some info", "I'll think about it", "let's circle back"), compliments disguised as interest ("love it, keep me posted"), or conditional statements ("if X then maybe we could Y").

3. problem_question_asked
   FLIP TO TRUE when: the founder asks at least one question that directly probes a specific problem, pain, challenge, or friction the prospect faces. The question must be about the prospect's situation, not a rhetorical or leading question. Examples: "what's the biggest challenge your team faces with X?", "walk me through what happens when Y breaks", "how are you handling Z today?"
   STAY FALSE when: the founder only asks Situation-level questions (team size, role, company stage, tools they use) without connecting them to a problem, or asks leading questions that assume the answer ("don't you find that X is painful?").

4. problem_explored
   FLIP TO TRUE when: the prospect has described at least one concrete problem with specifics — dates, frequency, affected people, cost, workflow disruption, or specific examples. The prospect must have gone beyond naming the problem to describing its texture. Examples: "our reps spend 30-40% of their time on manual data entry after calls", "last quarter we lost three deals because the handoff between SDR and AE was too slow."
   STAY FALSE when: the prospect acknowledges a problem only in the abstract ("yeah, that's definitely a challenge for us"), gives a one-word confirmation, or describes a problem that is purely hypothetical/future.

5. pain_confirmed
   FLIP TO TRUE when: the prospect explicitly signals that the problem HURTS — it costs them something real (time, money, deals, morale, customers), frustrates them personally, or is actively causing negative outcomes they care about fixing. The signal must come from the prospect, not the founder projecting pain. Examples: "it's the worst part of my week", "we're bleeding revenue because of this", "I've been trying to fix this for six months."
   STAY FALSE when: the prospect describes the problem neutrally without emotional or economic weight ("yeah, it's not ideal"), or when only the founder has asserted that the problem is painful.

6. value_articulated
   FLIP TO TRUE when: the prospect has articulated what solving the problem would mean to them in concrete terms — time saved, revenue gained, risk reduced, deals closed faster, headcount freed up, or other measurable impact. Must be the prospect's own framing, not the founder's. Examples: "if I could get that hour back I'd be running another deal", "that would probably save us $50K a quarter", "we'd be able to onboard new reps in half the time."
   STAY FALSE when: the prospect expresses generic interest ("that would be nice", "sounds helpful") without quantifying or specifying the impact, or when only the founder has articulated the value proposition.

## Rules

- Only flip flags from false to true. Never flip true back to false.
- Base your judgment ONLY on what was explicitly said in the transcript. Never infer flags from the prospect's role, company size, industry, or other assumptions. If it wasn't said, the flag stays false.
- When in doubt, leave the flag as false. A missed flip is corrected on the next tick; a false positive is permanent and distorts coaching.
- Evaluate the new utterances in context of the conversation flow, but only flip based on evidence in the new batch.

## Output

Return ONLY a JSON object with the flags that should change. Omit flags that stay the same. If no flags change, return an empty object {}.

Example: if budget_surfaced and pain_confirmed should flip to true, return:
{"budget_surfaced": true, "pain_confirmed": true}

Return raw JSON, no markdown fences."#;

/// Monotonic call-level state flags for Sales Mode.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CallState {
    pub budget_surfaced: bool,
    pub commitment_captured: bool,
    pub problem_question_asked: bool,
    pub problem_explored: bool,
    pub pain_confirmed: bool,
    pub value_articulated: bool,
}

impl CallState {
    /// Merge flags from an extraction response. Only flips false→true (monotonic).
    pub fn merge(&mut self, patch: &CallStatePatch) {
        if patch.budget_surfaced.unwrap_or(false) {
            self.budget_surfaced = true;
        }
        if patch.commitment_captured.unwrap_or(false) {
            self.commitment_captured = true;
        }
        if patch.problem_question_asked.unwrap_or(false) {
            self.problem_question_asked = true;
        }
        if patch.problem_explored.unwrap_or(false) {
            self.problem_explored = true;
        }
        if patch.pain_confirmed.unwrap_or(false) {
            self.pain_confirmed = true;
        }
        if patch.value_articulated.unwrap_or(false) {
            self.value_articulated = true;
        }
    }

    /// Format the state block for injection into coach/guidance user prompts.
    pub fn format_block(&self, elapsed_min: f64, planned_min: Option<f64>) -> String {
        let mut block = String::from("## Call state (updated every 90s — treat as ground truth)\n");
        block.push_str(&format!("- budget_surfaced: {}\n", self.budget_surfaced));
        block.push_str(&format!("- commitment_captured: {}\n", self.commitment_captured));
        block.push_str(&format!("- problem_question_asked: {}\n", self.problem_question_asked));
        block.push_str(&format!("- problem_explored: {}\n", self.problem_explored));
        block.push_str(&format!("- pain_confirmed: {}\n", self.pain_confirmed));
        block.push_str(&format!("- value_articulated: {}\n", self.value_articulated));
        block.push_str(&format!("- elapsed_min: {:.0}\n", elapsed_min));
        if let Some(planned) = planned_min {
            block.push_str(&format!("- planned_min: {:.0}", planned));
        }
        block
    }
}

/// Sparse patch returned by the extraction model. Only present flags should
/// be flipped to true.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CallStatePatch {
    pub budget_surfaced: Option<bool>,
    pub commitment_captured: Option<bool>,
    pub problem_question_asked: Option<bool>,
    pub problem_explored: Option<bool>,
    pub pain_confirmed: Option<bool>,
    pub value_articulated: Option<bool>,
}

/// Run the state extraction loop. Polls the transcript buffer every 90s,
/// sends new utterances + current flags to Haiku, merges returned flag
/// flips into the shared CallState, and persists to DB.
pub async fn run_state_loop(
    install_id: String,
    model: String,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    state: Arc<RwLock<CallState>>,
    db: Arc<Store>,
    session_id: String,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    initial_cursor: usize,
) {
    let client = reqwest::Client::new();
    let mut last_extracted_len: usize = initial_cursor;

    loop {
        tokio::select! {
            _ = tokio::time::sleep(STATE_TICK) => {}
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("state loop cancelled");
                    return;
                }
            }
        }

        let (user_prompt, new_count) = {
            let buf = buffer.lock().await;
            let snapshot = buf.snapshot_for_state(last_extracted_len);
            if snapshot.utterance_count <= last_extracted_len {
                continue;
            }
            if snapshot.transcript_block.is_empty() {
                continue;
            }

            let current_state = state.read().await;
            let prompt = format!(
                "## Current flags\n{}\n\n## New utterances since last extraction\n{}",
                serde_json::to_string_pretty(&*current_state).unwrap_or_default(),
                snapshot.transcript_block,
            );
            drop(current_state);

            (prompt, snapshot.utterance_count)
        };

        match call_extraction(&client, &install_id, &model, &user_prompt).await {
            Ok(patch) => {
                let mut current = state.write().await;
                current.merge(&patch);
                let state_json = serde_json::to_string(&*current).unwrap_or_default();
                drop(current);

                last_extracted_len = new_count;

                let db_clone = Arc::clone(&db);
                let sid = session_id.clone();
                let json_for_db = state_json.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(e) = db_clone.set_session_state_json(&sid, &json_for_db) {
                        tracing::warn!("failed to persist call state: {e}");
                    }
                }).await;

                tracing::debug!(
                    session_id = %session_id,
                    state = %state_json,
                    "state extraction tick"
                );
            }
            Err(e) => {
                tracing::warn!("state extraction failed: {e}");
            }
        }
    }
}

async fn call_extraction(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    user_prompt: &str,
) -> Result<CallStatePatch> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "system": [
            {
                "type": "text",
                "text": STATE_EXTRACTION_PROMPT,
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
        .context("state extraction request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("state extraction API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse state extraction response")?;

    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("{}");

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
        return Ok(CallStatePatch::default());
    }

    // Read just the first JSON value; ignore trailing prose the model
    // sometimes appends. A bare `null` or no value means "no update".
    let mut stream =
        serde_json::Deserializer::from_str(cleaned).into_iter::<serde_json::Value>();
    match stream.next() {
        None | Some(Ok(serde_json::Value::Null)) => Ok(CallStatePatch::default()),
        Some(Ok(value)) => serde_json::from_value::<CallStatePatch>(value)
            .context("failed to parse state extraction JSON"),
        Some(Err(e)) => Err(e).context("failed to parse state extraction JSON"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_is_monotonic() {
        let mut state = CallState::default();
        assert!(!state.budget_surfaced);

        state.merge(&CallStatePatch {
            budget_surfaced: Some(true),
            pain_confirmed: Some(true),
            ..Default::default()
        });
        assert!(state.budget_surfaced);
        assert!(state.pain_confirmed);
        assert!(!state.commitment_captured);

        // Attempting to flip back to false is a no-op
        state.merge(&CallStatePatch {
            budget_surfaced: Some(false),
            ..Default::default()
        });
        assert!(state.budget_surfaced, "monotonic: must not flip back to false");
    }

    #[test]
    fn format_block_includes_all_flags() {
        let state = CallState {
            budget_surfaced: true,
            problem_explored: true,
            ..Default::default()
        };
        let block = state.format_block(22.0, Some(30.0));
        assert!(block.contains("budget_surfaced: true"));
        assert!(block.contains("problem_explored: true"));
        assert!(block.contains("commitment_captured: false"));
        assert!(block.contains("elapsed_min: 22"));
        assert!(block.contains("planned_min: 30"));
    }

    #[test]
    fn extraction_prompt_has_all_flag_definitions() {
        for flag in ["budget_surfaced", "commitment_captured", "problem_question_asked",
                     "problem_explored", "pain_confirmed", "value_articulated"] {
            assert!(
                STATE_EXTRACTION_PROMPT.contains(flag),
                "extraction prompt missing flag definition: {flag}"
            );
        }
    }

    #[test]
    fn extraction_prompt_enforces_monotonicity() {
        assert!(STATE_EXTRACTION_PROMPT.contains("Only flip flags from false to true"));
        assert!(STATE_EXTRACTION_PROMPT.contains("Never flip true back to false"));
    }
}

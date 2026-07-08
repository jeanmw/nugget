//! Call-level state extraction loops for Sales and Fundraising modes.
//!
//! Runs every 90 seconds alongside the coach (12s) and guidance (15s) loops.
//! Reads new utterances since the last tick, asks Haiku which flags should
//! flip, and merges them into the shared state.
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
        block.push_str(&format!(
            "- commitment_captured: {}\n",
            self.commitment_captured
        ));
        block.push_str(&format!(
            "- problem_question_asked: {}\n",
            self.problem_question_asked
        ));
        block.push_str(&format!("- problem_explored: {}\n", self.problem_explored));
        block.push_str(&format!("- pain_confirmed: {}\n", self.pain_confirmed));
        block.push_str(&format!(
            "- value_articulated: {}\n",
            self.value_articulated
        ));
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

/// Run the Sales state extraction loop. Polls the transcript buffer every
/// 90s, sends new utterances + current flags to Haiku, merges returned flag
/// flips into the shared CallState, and persists to DB.
pub async fn run_state_loop(
    install_id: String,
    model: String,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    state: Arc<RwLock<AnyCallState>>,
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
            let state_json = match &*current_state {
                AnyCallState::Sales(s) => serde_json::to_string_pretty(s).unwrap_or_default(),
                _ => {
                    tracing::error!("sales state loop received non-sales state");
                    return;
                }
            };
            drop(current_state);

            let prompt = format!(
                "## Current flags\n{}\n\n## New utterances since last extraction\n{}",
                state_json, snapshot.transcript_block,
            );

            (prompt, snapshot.utterance_count)
        };

        match call_extraction(&client, &install_id, &model, &user_prompt).await {
            Ok(patch) => {
                let mut current = state.write().await;
                let state_json = match &mut *current {
                    AnyCallState::Sales(s) => {
                        s.merge(&patch);
                        serde_json::to_string(s).unwrap_or_default()
                    }
                    _ => {
                        tracing::error!("sales state loop received non-sales state");
                        return;
                    }
                };
                drop(current);

                last_extracted_len = new_count;

                // The extraction may have been in flight across a cancel
                // (session stop OR a live coach swap killing this
                // generation) — a dead generation must never clobber the
                // swapped-in mode's persisted state.
                if *cancel_rx.borrow() {
                    return;
                }
                let db_clone = Arc::clone(&db);
                let sid = session_id.clone();
                let json_for_db = state_json.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(e) = db_clone.set_session_state_json(&sid, &json_for_db) {
                        tracing::warn!("failed to persist call state: {e}");
                    }
                })
                .await;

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
    let mut stream = serde_json::Deserializer::from_str(cleaned).into_iter::<serde_json::Value>();
    match stream.next() {
        None | Some(Ok(serde_json::Value::Null)) => Ok(CallStatePatch::default()),
        Some(Ok(value)) => serde_json::from_value::<CallStatePatch>(value)
            .context("failed to parse state extraction JSON"),
        Some(Err(e)) => Err(e).context("failed to parse state extraction JSON"),
    }
}

// ── Fundraising Mode state ──

pub const FUNDRAISING_STATE_EXTRACTION_PROMPT: &str = r#"You are a call-state tracker for a founder's pitch meeting with an investor. You maintain four boolean flags about the current state of the conversation. You receive the flags' current values and a batch of new transcript utterances. FOUNDER lines are the founder. INVESTOR lines are the investor(s).

## Flag definitions

1. number_asked_pending (NON-MONOTONIC — can flip in either direction)
   SET TO TRUE when: the investor asked for a specific quantitative value (revenue, MRR, ARR, growth rate, users, customers, burn, runway, team size, time-to-launch, churn, CAC, LTV) in the last 20 seconds AND the founder has not yet stated an exact number in response.
   SET TO FALSE when: the founder delivers an exact number in response to the pending question.
   Example true: INVESTOR asks "What's your MRR?" — founder hasn't answered yet.
   Example false: INVESTOR asks "What's your MRR?" — FOUNDER says "$12K."

2. next_step_proposed (MONOTONIC — once true, stays true forever)
   SET TO TRUE when: the founder has proposed a concrete, time-bound next step with specificity about what happens next and when (e.g., "Can we schedule a follow-up next Tuesday to walk through the data room?").
   STAY FALSE when: only vague follow-ups like "let's stay in touch," "I'll send you some stuff," or "maybe we can chat again sometime." The investor proposing a next step also counts — any concrete next step from either side sets this to true.

3. compliment_pending_conversion (NON-MONOTONIC — can flip in either direction)
   SET TO TRUE when: the investor delivered process-deferring language ("let's stay in touch," "keep me posted," "let me think about it," "we'll discuss internally," "we'll circle back") in the last 30 seconds AND next_step_proposed is still false AND the meeting is past minute 20 or in the final 5 minutes of planned duration.
   SET TO FALSE when: a concrete next step is proposed (next_step_proposed becomes true), or the time window passes without the condition holding.

4. meeting_closing (NON-MONOTONIC — can flip in either direction)
   SET TO TRUE when: the investor uses wrap-up language indicating the meeting is ending AND any of:
   - The meeting has been running for 80% or more of the planned duration (check elapsed_min vs planned_min)
   - The investor's wrap-up language is paired with no follow-up question (the turn ends with the wrap-up, not a new question)
   - The investor explicitly references the end of the meeting ("let's wrap up," "I have to run," "I'm running out of time")
   Wrap-up language includes: "send over the deck," "I'll review with my team," "we'll get back to you with next steps," "let's stay in touch," "we'll be in touch," "thanks for your time."
   SET TO FALSE when: the conversation returns to substantive discussion after wrap-up language (e.g., investor asks a new substantive question).
   STAY FALSE when: the same phrases appear mid-meeting as in-context requests (e.g., "send over the deck" at minute 15 of a 45-minute meeting as a during-meeting request). Setting meeting_closing true prematurely will suppress nudges that should fire. When in doubt, leave false.

## Rules

- number_asked_pending, compliment_pending_conversion, and meeting_closing CAN be set to false even if previously true — they reflect current conversational state, not history.
- next_step_proposed is monotonic: once true, it stays true. Never set it back to false.
- Base your judgment ONLY on what was explicitly said in the transcript. Never infer investor intent or assume questions that weren't asked.
- When in doubt, leave the flag unchanged.

## Output

Return ONLY a JSON object with the flags that should change. Omit flags that stay the same. If no flags change, return {}.

Return raw JSON, no markdown fences."#;

/// Non-monotonic call-level state flags for Fundraising Mode.
///
/// Unlike Sales Mode's `CallState` (all monotonic), three of four flags here
/// can flip back to false when the conversational condition resolves.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FundraisingCallState {
    pub number_asked_pending: bool,
    pub next_step_proposed: bool,
    pub compliment_pending_conversion: bool,
    pub meeting_closing: bool,
}

impl FundraisingCallState {
    /// Merge flags from an extraction response.
    ///
    /// `next_step_proposed` is monotonic (once true, stays true).
    /// `number_asked_pending`, `compliment_pending_conversion`, and
    /// `meeting_closing` are non-monotonic and accept both true→false
    /// and false→true flips.
    pub fn merge(&mut self, patch: &FundraisingCallStatePatch) {
        if let Some(v) = patch.number_asked_pending {
            self.number_asked_pending = v;
        }
        if patch.next_step_proposed.unwrap_or(false) {
            self.next_step_proposed = true;
        }
        if let Some(v) = patch.compliment_pending_conversion {
            self.compliment_pending_conversion = v;
        }
        if let Some(v) = patch.meeting_closing {
            self.meeting_closing = v;
        }
    }

    pub fn format_block(&self, elapsed_min: f64, planned_min: Option<f64>) -> String {
        let mut block = String::from("## Call state (updated every 90s — treat as ground truth)\n");
        block.push_str(&format!(
            "- number_asked_pending: {}\n",
            self.number_asked_pending
        ));
        block.push_str(&format!(
            "- next_step_proposed: {}\n",
            self.next_step_proposed
        ));
        block.push_str(&format!(
            "- compliment_pending_conversion: {}\n",
            self.compliment_pending_conversion
        ));
        block.push_str(&format!("- meeting_closing: {}\n", self.meeting_closing));
        block.push_str(&format!("- elapsed_min: {:.0}\n", elapsed_min));
        if let Some(planned) = planned_min {
            block.push_str(&format!("- planned_min: {:.0}", planned));
        }
        block
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct FundraisingCallStatePatch {
    pub number_asked_pending: Option<bool>,
    pub next_step_proposed: Option<bool>,
    pub compliment_pending_conversion: Option<bool>,
    pub meeting_closing: Option<bool>,
}

/// Wrapper enum so the coach loop and guidance pipeline can accept any
/// mode's call state without trait objects.
#[derive(Debug, Clone)]
pub enum AnyCallState {
    Sales(CallState),
    Fundraising(FundraisingCallState),
    General(GeneralCallState),
}

impl AnyCallState {
    pub fn format_block(&self, elapsed_min: f64, planned_min: Option<f64>) -> String {
        match self {
            Self::Sales(s) => s.format_block(elapsed_min, planned_min),
            Self::Fundraising(f) => f.format_block(elapsed_min, planned_min),
            Self::General(g) => g.format_block(elapsed_min, planned_min),
        }
    }
}

/// Deserialize a persisted `session_state_json` blob (written verbatim by
/// `run_state_loop` / `run_fundraising_state_loop` as `serde_json::to_string`
/// of the inner state struct) back into the mode-appropriate `AnyCallState`.
///
/// Returns `None` for a missing blob, an unrecognized/non-stateful mode
/// (e.g. discovery), or a parse failure — callers should treat all three as
/// "fall back to a fresh Default state" rather than fail the resume.
pub fn parse_prior_state(mode: &str, json: Option<&str>) -> Option<AnyCallState> {
    let json = json?;
    match mode {
        "sales" => match serde_json::from_str::<CallState>(json) {
            Ok(s) => Some(AnyCallState::Sales(s)),
            Err(e) => {
                tracing::warn!("failed to parse prior sales call state: {e}");
                None
            }
        },
        "fundraising" => match serde_json::from_str::<FundraisingCallState>(json) {
            Ok(s) => Some(AnyCallState::Fundraising(s)),
            Err(e) => {
                tracing::warn!("failed to parse prior fundraising call state: {e}");
                None
            }
        },
        _ => None,
    }
}

/// Run the Fundraising state extraction loop. Same cadence as Sales (90s),
/// but uses `FundraisingCallStatePatch` and allows non-monotonic flips.
pub async fn run_fundraising_state_loop(
    install_id: String,
    model: String,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    state: Arc<RwLock<AnyCallState>>,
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
                    tracing::debug!("fundraising state loop cancelled");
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
            let state_json = match &*current_state {
                AnyCallState::Fundraising(f) => serde_json::to_string_pretty(f).unwrap_or_default(),
                _ => {
                    tracing::error!("fundraising state loop received non-fundraising state");
                    return;
                }
            };
            drop(current_state);

            let prompt = format!(
                "## Current flags\n{}\n\n## New utterances since last extraction\n{}",
                state_json, snapshot.transcript_block,
            );

            (prompt, snapshot.utterance_count)
        };

        match call_fundraising_extraction(&client, &install_id, &model, &user_prompt).await {
            Ok(patch) => {
                let mut current = state.write().await;
                let state_json = match &mut *current {
                    AnyCallState::Fundraising(f) => {
                        f.merge(&patch);
                        serde_json::to_string(f).unwrap_or_default()
                    }
                    _ => {
                        tracing::error!("fundraising state loop received non-fundraising state");
                        return;
                    }
                };
                drop(current);

                last_extracted_len = new_count;

                // See the sales loop: a cancelled generation (stop or live
                // coach swap) must not write over the successor's state.
                if *cancel_rx.borrow() {
                    return;
                }
                let db_clone = Arc::clone(&db);
                let sid = session_id.clone();
                let json_for_db = state_json.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(e) = db_clone.set_session_state_json(&sid, &json_for_db) {
                        tracing::warn!("failed to persist fundraising call state: {e}");
                    }
                })
                .await;

                tracing::debug!(
                    session_id = %session_id,
                    state = %state_json,
                    "fundraising state extraction tick"
                );
            }
            Err(e) => {
                tracing::warn!("fundraising state extraction failed: {e}");
            }
        }
    }
}

async fn call_fundraising_extraction(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    user_prompt: &str,
) -> Result<FundraisingCallStatePatch> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "system": [
            {
                "type": "text",
                "text": FUNDRAISING_STATE_EXTRACTION_PROMPT,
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
        .context("fundraising state extraction request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("fundraising state extraction API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse fundraising state extraction response")?;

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

    if cleaned.is_empty() || cleaned == "null" {
        return Ok(FundraisingCallStatePatch::default());
    }

    serde_json::from_str::<FundraisingCallStatePatch>(cleaned)
        .context("failed to parse fundraising state extraction JSON")
}

// ── General Mode state (open-loops tracker) ──

/// Faster than the sales/fundraising 90s tick: `winding_down` is the
/// trigger for GEN-06 ("open loops at close"), and calls routinely end
/// 20-40s after the first closing cue. The observer's lexical wrap-cue
/// scan additionally forces an immediate tick via the `Notify` passed to
/// `run_general_state_loop`, so the common case doesn't even wait 60s.
pub const GENERAL_STATE_TICK: Duration = Duration::from_secs(60);
/// Loops JSON is bigger than the boolean-flag patches of the other modes.
const GENERAL_STATE_MAX_TOKENS: u32 = 300;
/// Hard cap on tracked loops — bounds prompt size and the blast radius of
/// a runaway extraction. The model is told to prefer resolving over
/// adding when full.
pub const MAX_OPEN_LOOPS: usize = 8;
/// Defensive truncation on merge; loop texts re-enter prompts every tick.
const OPEN_LOOP_TEXT_CAP: usize = 40;

pub const GENERAL_STATE_EXTRACTION_PROMPT: &str = r#"You are a conversation-state tracker for a live call. YOU lines are the person on the mic; THEM lines are the other party. You track structural facts only. You never evaluate content, never infer intent or feelings, never suggest actions.

You receive the current state (with loop ids "l1", "l2", ...) and a batch of new transcript utterances. Decide what changed.

## State you maintain

1. open_loops — things said on the call that are not yet closed out:
   - kind "commitment": YOU committed to a concrete deliverable or action ("I'll send the deck", "I'll intro you to Sam"). Vague intentions ("we should talk more") are NOT loops.
   - kind "request": THEM explicitly asked YOU for something, or asked a direct question that has not been answered ("can you share the case study?", "what does onboarding look like?").
   - Mark a loop resolved when the transcript shows it was delivered, answered, or explicitly dropped ("don't worry about it").

2. next_step_agreed (MONOTONIC — once true, never back to false)
   TRUE when both parties agreed on a concrete next step with at least a timeframe or a named action ("let's meet Tuesday", "I'll send times for next week and we'll take it from there").
   STAYS FALSE for vague endings ("let's stay in touch", "great chatting").

3. winding_down (NON-MONOTONIC — flips both ways)
   TRUE when the conversation shows closing cues: "we should wrap", "I've got a hard stop", "last thing before we go", "thanks for your time", "I'll let you go".
   BACK TO FALSE if substantive discussion resumes after the cues.
   The same phrases mid-call as in-context requests do not count. When in doubt, false.

## Rules
- Loop "text" is a short NOUN PHRASE naming the thing asked for or promised — "what the device does", "document with device specs", "intro to Sam" — 6 words or fewer, no advice or judgment words, never a verb-first clause. It must read naturally after "they asked about ..." or "you promised ...".
- Add at most 2 loops per response. The list is capped — when it looks full, prefer resolving over adding.
- Never re-add a loop that already exists or was resolved.
- Base everything ONLY on what was said in the transcript. When in doubt, change nothing.

## Output
Return ONLY a sparse raw-JSON patch with the fields that changed. If nothing changed, return {}.

Example:
{"add":[{"kind":"request","text":"share the case study"}],"resolve":["l1"],"next_step_agreed":true,"winding_down":true}

Return raw JSON, no markdown fences."#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenLoopKind {
    Commitment,
    Request,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenLoop {
    pub kind: OpenLoopKind,
    pub text: String,
    pub resolved: bool,
}

/// Structural call state for General Mode. Tracks the open-loops list the
/// GEN-06 wrap nudge surfaces, plus the wind-down flag that arms it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GeneralCallState {
    pub open_loops: Vec<OpenLoop>,
    /// MONOTONIC: once a concrete next step is agreed it stays agreed.
    pub next_step_agreed: bool,
    /// NON-MONOTONIC: closing cues arm it; resumed discussion disarms it.
    pub winding_down: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewOpenLoop {
    pub kind: OpenLoopKind,
    pub text: String,
}

/// Sparse patch returned by the extraction model.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GeneralCallStatePatch {
    #[serde(default)]
    pub add: Vec<NewOpenLoop>,
    /// Loop ids ("l1", "l2", ...) to mark resolved — index+1 into `open_loops`.
    #[serde(default)]
    pub resolve: Vec<String>,
    pub next_step_agreed: Option<bool>,
    pub winding_down: Option<bool>,
}

impl GeneralCallState {
    pub fn merge(&mut self, patch: &GeneralCallStatePatch) {
        for id in &patch.resolve {
            if let Some(idx) = id
                .strip_prefix('l')
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
            {
                if let Some(l) = self.open_loops.get_mut(idx) {
                    // Monotonic per item: a resolve is never undone. A
                    // genuinely re-opened topic re-adds as a new loop.
                    l.resolved = true;
                }
            }
        }
        for new in &patch.add {
            if self.open_loops.len() >= MAX_OPEN_LOOPS {
                break;
            }
            let text: String = new.text.trim().chars().take(OPEN_LOOP_TEXT_CAP).collect();
            if text.is_empty() {
                continue;
            }
            let dup = self
                .open_loops
                .iter()
                .any(|l| l.text.eq_ignore_ascii_case(&text));
            if dup {
                continue;
            }
            self.open_loops.push(OpenLoop {
                kind: new.kind,
                text,
                resolved: false,
            });
        }
        if patch.next_step_agreed.unwrap_or(false) {
            self.next_step_agreed = true;
        }
        if let Some(v) = patch.winding_down {
            self.winding_down = v;
        }
    }

    pub fn unresolved(&self) -> impl Iterator<Item = &OpenLoop> {
        self.open_loops.iter().filter(|l| !l.resolved)
    }

    /// State JSON shown to the extraction model — same shape as the
    /// persisted one but with `id` fields ("l1"...) injected so the model
    /// can address loops in its `resolve` list.
    fn model_state_json(&self) -> String {
        let loops: Vec<serde_json::Value> = self
            .open_loops
            .iter()
            .enumerate()
            .map(|(i, l)| {
                serde_json::json!({
                    "id": format!("l{}", i + 1),
                    "kind": l.kind,
                    "text": l.text,
                    "resolved": l.resolved,
                })
            })
            .collect();
        serde_json::json!({
            "open_loops": loops,
            "next_step_agreed": self.next_step_agreed,
            "winding_down": self.winding_down,
        })
        .to_string()
    }

    /// Injected into the General coach prompt each tick — an unresolved
    /// "request" loop is exactly an unanswered question (supports GEN-02).
    pub fn format_block(&self, elapsed_min: f64, planned_min: Option<f64>) -> String {
        let mut block = String::from("## Call state (updated every 60s — treat as ground truth)\n");
        block.push_str(&format!("- next_step_agreed: {}\n", self.next_step_agreed));
        block.push_str(&format!("- winding_down: {}\n", self.winding_down));
        let open: Vec<&OpenLoop> = self.unresolved().collect();
        if open.is_empty() {
            block.push_str("- open (unresolved) loops: none\n");
        } else {
            block.push_str("- open (unresolved) loops:\n");
            for l in open {
                let kind = match l.kind {
                    OpenLoopKind::Commitment => "commitment",
                    OpenLoopKind::Request => "request",
                };
                block.push_str(&format!("  - [{kind}] {}\n", l.text));
            }
        }
        block.push_str(&format!("- elapsed_min: {:.0}\n", elapsed_min));
        if let Some(planned) = planned_min {
            block.push_str(&format!("- planned_min: {:.0}", planned));
        }
        block
    }
}

/// Run the General open-loops extraction loop. Same shape as the
/// fundraising loop, plus `wrap_cue_notify`: the deterministic observer
/// fires it when a lexical closing cue lands, forcing an immediate
/// extraction pass so `winding_down` (and any last resolves) don't wait
/// out the base tick while the call is ending.
pub async fn run_general_state_loop(
    install_id: String,
    model: String,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    state: Arc<RwLock<AnyCallState>>,
    db: Arc<Store>,
    session_id: String,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    initial_cursor: usize,
    wrap_cue_notify: Arc<tokio::sync::Notify>,
) {
    let client = reqwest::Client::new();
    let mut last_extracted_len: usize = initial_cursor;

    loop {
        tokio::select! {
            _ = tokio::time::sleep(GENERAL_STATE_TICK) => {}
            _ = wrap_cue_notify.notified() => {
                tracing::debug!("general state loop: wrap-cue fast tick");
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("general state loop cancelled");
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
            let state_json = match &*current_state {
                AnyCallState::General(g) => g.model_state_json(),
                _ => {
                    tracing::error!("general state loop received non-general state");
                    return;
                }
            };
            drop(current_state);

            let prompt = format!(
                "## Current state\n{}\n\n## New utterances since last extraction\n{}",
                state_json, snapshot.transcript_block,
            );

            (prompt, snapshot.utterance_count)
        };

        match call_general_extraction(&client, &install_id, &model, &user_prompt).await {
            Ok(patch) => {
                let mut current = state.write().await;
                let state_json = match &mut *current {
                    AnyCallState::General(g) => {
                        g.merge(&patch);
                        serde_json::to_string(g).unwrap_or_default()
                    }
                    _ => {
                        tracing::error!("general state loop received non-general state");
                        return;
                    }
                };
                drop(current);

                last_extracted_len = new_count;

                // See the sales loop: a cancelled generation (stop or live
                // coach swap) must not write over the successor's state.
                if *cancel_rx.borrow() {
                    return;
                }
                let db_clone = Arc::clone(&db);
                let sid = session_id.clone();
                let json_for_db = state_json.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(e) = db_clone.set_session_state_json(&sid, &json_for_db) {
                        tracing::warn!("failed to persist general call state: {e}");
                    }
                })
                .await;

                tracing::debug!(
                    session_id = %session_id,
                    state = %state_json,
                    "general state extraction tick"
                );
            }
            Err(e) => {
                tracing::warn!("general state extraction failed: {e}");
            }
        }
    }
}

async fn call_general_extraction(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    user_prompt: &str,
) -> Result<GeneralCallStatePatch> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": GENERAL_STATE_MAX_TOKENS,
        "system": [
            {
                "type": "text",
                "text": GENERAL_STATE_EXTRACTION_PROMPT,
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
        .context("general state extraction request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("general state extraction API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse general state extraction response")?;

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

    if cleaned.is_empty() || cleaned == "null" {
        return Ok(GeneralCallStatePatch::default());
    }

    serde_json::from_str::<GeneralCallStatePatch>(cleaned)
        .context("failed to parse general state extraction JSON")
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
        assert!(
            state.budget_surfaced,
            "monotonic: must not flip back to false"
        );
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
        for flag in [
            "budget_surfaced",
            "commitment_captured",
            "problem_question_asked",
            "problem_explored",
            "pain_confirmed",
            "value_articulated",
        ] {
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

    // ── Fundraising state tests ──

    #[test]
    fn fundraising_merge_non_monotonic() {
        let mut state = FundraisingCallState::default();
        assert!(!state.number_asked_pending);
        assert!(!state.compliment_pending_conversion);
        assert!(!state.meeting_closing);

        // Flip to true
        state.merge(&FundraisingCallStatePatch {
            number_asked_pending: Some(true),
            compliment_pending_conversion: Some(true),
            meeting_closing: Some(true),
            ..Default::default()
        });
        assert!(state.number_asked_pending);
        assert!(state.compliment_pending_conversion);
        assert!(state.meeting_closing);

        // Flip back to false — allowed for non-monotonic flags
        state.merge(&FundraisingCallStatePatch {
            number_asked_pending: Some(false),
            compliment_pending_conversion: Some(false),
            meeting_closing: Some(false),
            ..Default::default()
        });
        assert!(
            !state.number_asked_pending,
            "non-monotonic: must flip back to false"
        );
        assert!(
            !state.compliment_pending_conversion,
            "non-monotonic: must flip back to false"
        );
        assert!(
            !state.meeting_closing,
            "non-monotonic: must flip back to false"
        );
    }

    #[test]
    fn fundraising_merge_monotonic() {
        let mut state = FundraisingCallState::default();

        state.merge(&FundraisingCallStatePatch {
            next_step_proposed: Some(true),
            ..Default::default()
        });
        assert!(state.next_step_proposed);

        // Attempting to flip monotonic flag back is a no-op
        state.merge(&FundraisingCallStatePatch {
            next_step_proposed: Some(false),
            ..Default::default()
        });
        assert!(
            state.next_step_proposed,
            "monotonic: must not flip back to false"
        );
    }

    #[test]
    fn fundraising_format_block_includes_all_flags() {
        let state = FundraisingCallState {
            number_asked_pending: true,
            next_step_proposed: false,
            compliment_pending_conversion: true,
            meeting_closing: true,
        };
        let block = state.format_block(18.0, Some(30.0));
        assert!(block.contains("number_asked_pending: true"));
        assert!(block.contains("next_step_proposed: false"));
        assert!(block.contains("compliment_pending_conversion: true"));
        assert!(block.contains("meeting_closing: true"));
        assert!(block.contains("elapsed_min: 18"));
        assert!(block.contains("planned_min: 30"));
    }

    #[test]
    fn fundraising_extraction_prompt_has_all_flags() {
        for flag in [
            "number_asked_pending",
            "next_step_proposed",
            "compliment_pending_conversion",
            "meeting_closing",
        ] {
            assert!(
                FUNDRAISING_STATE_EXTRACTION_PROMPT.contains(flag),
                "fundraising extraction prompt missing flag definition: {flag}"
            );
        }
    }

    #[test]
    fn any_call_state_format_block_dispatches() {
        let sales = AnyCallState::Sales(CallState {
            budget_surfaced: true,
            ..Default::default()
        });
        assert!(sales
            .format_block(10.0, None)
            .contains("budget_surfaced: true"));

        let fundraising = AnyCallState::Fundraising(FundraisingCallState {
            number_asked_pending: true,
            ..Default::default()
        });
        assert!(fundraising
            .format_block(10.0, None)
            .contains("number_asked_pending: true"));

        let general = AnyCallState::General(GeneralCallState {
            winding_down: true,
            ..Default::default()
        });
        assert!(general
            .format_block(10.0, None)
            .contains("winding_down: true"));
    }

    // ── General state tests ──

    fn loop_of(kind: OpenLoopKind, text: &str) -> NewOpenLoop {
        NewOpenLoop {
            kind,
            text: text.to_string(),
        }
    }

    #[test]
    fn general_merge_next_step_monotonic() {
        let mut state = GeneralCallState::default();
        state.merge(&GeneralCallStatePatch {
            next_step_agreed: Some(true),
            ..Default::default()
        });
        assert!(state.next_step_agreed);

        state.merge(&GeneralCallStatePatch {
            next_step_agreed: Some(false),
            ..Default::default()
        });
        assert!(
            state.next_step_agreed,
            "monotonic: must not flip back to false"
        );
    }

    #[test]
    fn general_merge_winding_down_non_monotonic() {
        let mut state = GeneralCallState::default();
        state.merge(&GeneralCallStatePatch {
            winding_down: Some(true),
            ..Default::default()
        });
        assert!(state.winding_down);

        state.merge(&GeneralCallStatePatch {
            winding_down: Some(false),
            ..Default::default()
        });
        assert!(
            !state.winding_down,
            "non-monotonic: substantive discussion resuming must disarm"
        );
    }

    #[test]
    fn general_merge_resolve_is_monotonic_and_ignores_bad_ids() {
        let mut state = GeneralCallState::default();
        state.merge(&GeneralCallStatePatch {
            add: vec![loop_of(OpenLoopKind::Request, "share the case study")],
            ..Default::default()
        });
        assert_eq!(state.open_loops.len(), 1);

        // Garbage / out-of-range ids are ignored, valid one resolves.
        state.merge(&GeneralCallStatePatch {
            resolve: vec![
                "l9".into(),
                "loop1".into(),
                "".into(),
                "l0".into(),
                "l1".into(),
            ],
            ..Default::default()
        });
        assert!(state.open_loops[0].resolved);

        // A resolve is never undone by later patches.
        state.merge(&GeneralCallStatePatch::default());
        assert!(state.open_loops[0].resolved);
    }

    #[test]
    fn general_merge_caps_dedupes_and_truncates() {
        let mut state = GeneralCallState::default();

        // Dedupe is case-insensitive.
        state.merge(&GeneralCallStatePatch {
            add: vec![
                loop_of(OpenLoopKind::Request, "send the deck"),
                loop_of(OpenLoopKind::Request, "Send The Deck"),
            ],
            ..Default::default()
        });
        assert_eq!(state.open_loops.len(), 1);

        // Long texts are truncated defensively.
        state.merge(&GeneralCallStatePatch {
            add: vec![loop_of(OpenLoopKind::Commitment, &"x".repeat(200))],
            ..Default::default()
        });
        assert_eq!(state.open_loops[1].text.chars().count(), 40);

        // Empty/whitespace texts are dropped.
        state.merge(&GeneralCallStatePatch {
            add: vec![loop_of(OpenLoopKind::Request, "   ")],
            ..Default::default()
        });
        assert_eq!(state.open_loops.len(), 2);

        // Hard cap at MAX_OPEN_LOOPS.
        for i in 0..20 {
            state.merge(&GeneralCallStatePatch {
                add: vec![loop_of(OpenLoopKind::Request, &format!("item {i}"))],
                ..Default::default()
            });
        }
        assert_eq!(state.open_loops.len(), MAX_OPEN_LOOPS);
    }

    #[test]
    fn general_model_state_json_injects_ids() {
        let mut state = GeneralCallState::default();
        state.merge(&GeneralCallStatePatch {
            add: vec![
                loop_of(OpenLoopKind::Request, "share the case study"),
                loop_of(OpenLoopKind::Commitment, "intro to Sam"),
            ],
            ..Default::default()
        });
        let json = state.model_state_json();
        assert!(json.contains("\"l1\""));
        assert!(json.contains("\"l2\""));
        assert!(json.contains("\"request\""));
        assert!(json.contains("\"commitment\""));
        // The persisted (serde) shape stays id-free.
        let persisted = serde_json::to_string(&state).unwrap();
        assert!(!persisted.contains("\"l1\""));
    }

    #[test]
    fn general_format_block_lists_unresolved_only() {
        let mut state = GeneralCallState::default();
        state.merge(&GeneralCallStatePatch {
            add: vec![
                loop_of(OpenLoopKind::Request, "share the case study"),
                loop_of(OpenLoopKind::Commitment, "intro to Sam"),
            ],
            ..Default::default()
        });
        state.merge(&GeneralCallStatePatch {
            resolve: vec!["l1".into()],
            ..Default::default()
        });
        let block = state.format_block(22.0, Some(30.0));
        assert!(!block.contains("case study"), "resolved loop must not show");
        assert!(block.contains("[commitment] intro to Sam"));
        assert!(block.contains("elapsed_min: 22"));
        assert!(block.contains("planned_min: 30"));
    }

    #[test]
    fn general_extraction_prompt_has_fields() {
        for field in ["open_loops", "next_step_agreed", "winding_down"] {
            assert!(
                GENERAL_STATE_EXTRACTION_PROMPT.contains(field),
                "general extraction prompt missing field: {field}"
            );
        }
        assert!(GENERAL_STATE_EXTRACTION_PROMPT.contains("MONOTONIC"));
        assert!(GENERAL_STATE_EXTRACTION_PROMPT.contains("NON-MONOTONIC"));
    }

    /// Backstop only — the structural guarantee is that this prompt tracks
    /// facts (loops/next-step/wind-down) and nothing else. See the module
    /// docs in prompts/general.rs.
    #[test]
    fn general_extraction_prompt_structural_silence_backstop() {
        let lower = GENERAL_STATE_EXTRACTION_PROMPT.to_lowercase();
        for term in [
            "mom test",
            "spin",
            "meddic",
            "bant",
            "budget",
            "pitch",
            "you should",
            "sentiment",
            "founder",
            "prospect",
            "investor",
        ] {
            assert!(
                !lower.contains(term),
                "general extraction prompt contains blocked term: {term}"
            );
        }
    }

    // ── parse_prior_state ──

    #[test]
    fn sales_call_state_roundtrips_through_serde() {
        let state = CallState {
            budget_surfaced: true,
            commitment_captured: false,
            problem_question_asked: true,
            problem_explored: true,
            pain_confirmed: false,
            value_articulated: true,
        };
        let json = serde_json::to_string(&state).expect("serialize");
        let restored: CallState = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(state.budget_surfaced, restored.budget_surfaced);
        assert_eq!(state.commitment_captured, restored.commitment_captured);
        assert_eq!(
            state.problem_question_asked,
            restored.problem_question_asked
        );
        assert_eq!(state.problem_explored, restored.problem_explored);
        assert_eq!(state.pain_confirmed, restored.pain_confirmed);
        assert_eq!(state.value_articulated, restored.value_articulated);
    }

    #[test]
    fn fundraising_call_state_roundtrips_through_serde() {
        let state = FundraisingCallState {
            number_asked_pending: true,
            next_step_proposed: true,
            compliment_pending_conversion: false,
            meeting_closing: true,
        };
        let json = serde_json::to_string(&state).expect("serialize");
        let restored: FundraisingCallState = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(state.number_asked_pending, restored.number_asked_pending);
        assert_eq!(state.next_step_proposed, restored.next_step_proposed);
        assert_eq!(
            state.compliment_pending_conversion,
            restored.compliment_pending_conversion
        );
        assert_eq!(state.meeting_closing, restored.meeting_closing);
    }

    #[test]
    fn parse_prior_state_sales_wraps_in_any_call_state() {
        let state = CallState {
            budget_surfaced: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed = parse_prior_state("sales", Some(&json));
        match parsed {
            Some(AnyCallState::Sales(s)) => assert!(s.budget_surfaced),
            other => panic!("expected Some(AnyCallState::Sales(..)), got {other:?}"),
        }
    }

    #[test]
    fn parse_prior_state_fundraising_wraps_in_any_call_state() {
        let state = FundraisingCallState {
            next_step_proposed: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed = parse_prior_state("fundraising", Some(&json));
        match parsed {
            Some(AnyCallState::Fundraising(f)) => assert!(f.next_step_proposed),
            other => panic!("expected Some(AnyCallState::Fundraising(..)), got {other:?}"),
        }
    }

    #[test]
    fn parse_prior_state_discovery_is_none() {
        let json = serde_json::to_string(&CallState::default()).unwrap();
        assert!(parse_prior_state("discovery", Some(&json)).is_none());
    }

    #[test]
    fn parse_prior_state_missing_blob_is_none() {
        assert!(parse_prior_state("sales", None).is_none());
        assert!(parse_prior_state("fundraising", None).is_none());
    }

    #[test]
    fn parse_prior_state_garbage_json_falls_back_to_none() {
        assert!(parse_prior_state("sales", Some("not json")).is_none());
        assert!(parse_prior_state("fundraising", Some("{\"garbage\": [1,2,3}")).is_none());
    }
}

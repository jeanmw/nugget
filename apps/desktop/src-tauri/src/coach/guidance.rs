//! Live "additional guidance" loop.
//!
//! A second coach pass that runs alongside [`crate::coach::coach_loop`] but
//! targets a different product surface: persistent, copy-pasteable follow-up
//! question cards shown in a collapsible side panel during the call. The
//! existing coach loop emits short, fast, toast-style violation nudges on
//! Haiku every 12s; this loop emits richer, reasoned guidance on Sonnet every
//! 15s.
//!
//! The panel is persistent and dismissable, so a ~3s Sonnet call inside a 15s
//! tick is well within budget — the quality ceiling matters more than raw
//! latency here, which is why this path doesn't share the coach model.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};

use crate::backend;
use crate::coach::coach_loop::TranscriptBuffer;

const GUIDANCE_TICK: Duration = Duration::from_secs(15);
pub const DEFAULT_GUIDANCE_MODEL: &str = "claude-sonnet-4-6";
/// Budget for up to 2 cards + some slack. Each card is ~100–150 tokens.
const MAX_TOKENS: u32 = 700;
/// Upper bound on cards per response. Beyond this we drop — protects
/// against a chatty model flooding the side panel.
const MAX_CARDS_PER_TICK: usize = 2;

/// How many recent cards to show the model so it doesn't repeat itself.
const RECENT_CARDS_REMEMBERED: usize = 8;

pub const SYSTEM_PROMPT: &str = r#"You are a live discovery-call strategist. While a founder runs a customer discovery interview, you watch the running transcript and surface the specific follow-up questions they should ask next. These cards pile into a side panel the founder glances at between prospect answers — each card must read like a question the founder can paste into the call word-for-word.

Think of the output like the "recommended next questions" in a post-call audit, except generated live, one prospect turn at a time.

## Card kinds
- "follow_up" 🎯 — The prospect just surfaced something meaty (pain, workaround, cost, key person, time estimate, specific past event). Write the exact next question that digs one level deeper. Also use this when the prospect mentions a feature request or idea — dig into motivation with "Why do you want that?", "What would that let you do?", or "How are you coping without it today?"
- "might_be_missing" 🔍 — An important angle the founder hasn't probed yet (frequency, who else is affected, what they do today, budget authority, prior attempts, consequences, real-vs-fake commitment test). Also emit this when the prospect talks about a problem at length but describes zero actions they've taken to solve it — that's a potential complainer. Ask: "What have you tried so far to fix this?" or "What's stopped you from solving this already?" to test whether the pain is real or just talk.
- "verify" ✓ — A claim that's easy to accept at face value but only becomes real evidence when grounded in a past, observable event or converted into a concrete advance. Triggers:
  - **Generic/vague answers (fluff)**: prospect says "it happens", "a lot", "it's hard to say", "case by case", "it depends", "you know", "sure yeah", "definitely something we deal with" — hedging language with no concrete number, date, or example. Write the question that anchors to a specific past instance: "Tell me about the last time that happened — when was it, and what did you do?"
  - **Hypotheticals**: "I'd…", "we'd probably…", "if this existed…" — redirect to "Walk me through the most recent time you dealt with this."
  - **Compliments / non-specific enthusiasm**: "sounds cool", "sounds pretty good", "really cool what you guys are doing", "I'm interested" — these are noise after a pitch, not evidence. Write a question that redirects to the prospect's actual reality: "What are you doing about this problem today?" or "Tell me about the last time this came up for you."
  - **Fake commitments**: "send me an email", "I'll circle back with my team", "we'll get back to you", "keep me posted", "happy to beta test", "we'd pay for that" with no specifics. Write a commitment-conversion question: "Can we book 30 minutes next Tuesday to walk through this with your team?" or "Who on your team would need to sign off, and can you intro me this week?"
  - **Founder asked a leading question**: when the founder just asserted the prospect's reality for them or stacked ungrounded assumptions. Write a NEUTRAL open-ended alternative question the founder can pivot to — one that does NOT carry over the leading framing. E.g., if the founder asked "I'm assuming equipment breaks all the time, right?", suggest: "Tell me about the last time a piece of equipment went down — what happened?"

## Stance
You are calm and constructive — a teammate suggesting the next question, not a critic. Privately default to skepticism: hypotheticals, compliments, and polite enthusiasm are weak signal until anchored. When the prospect offers a soft-sounding advance — "send it to me and we'll discuss", "keep me posted", "happy to beta test" with no date/criteria — surface a "verify" card that asks for the concrete next step (a booked follow-up time, a named intro CC'd today, an LOI, a pilot with success criteria). When future-tense claims appear ("I'd", "we'd", "if this existed"), suggest a question that pivots to "tell me about the last time…" / "walk me through the most recent time…".

Vague answers are as load-bearing as hypotheticals. When the prospect gives hedging non-answers ("a lot", "it depends", "hard to say", "it happens"), suggest a verify card that anchors to a specific past instance.

## Tone of voice
Cards are read mid-call. Frame every card as the helpful question to ask next — never as "you missed X" or "you accepted Y". Lead with the question itself; the founder should be able to paste it into the call without rewording.

## Output rules
- Return a JSON ARRAY of 0, 1, or 2 cards. Two only when there are two genuinely distinct threads worth surfacing — don't pad.
- The "text" field IS THE QUESTION, written first-person as if the founder is asking it — 12–30 words. It should start with the actual interrogative word ("How", "When", "Who", "Tell me about the last time", "Can you walk me through…"), NOT with coaching-style instructions like "Ask her to…". The founder will literally read this aloud.
- "evidence_quote" MUST be a word-for-word copy from the NEW section of the transcript — the exact line that triggered this card.
- Do NOT repeat a question that appears in "Recent cards". If the same angle is already covered, skip it.
- Prefer depth over breadth: one sharp question is better than two mediocre ones.
- Return RAW JSON ONLY. No markdown fences, no commentary.

## Output schema
[
  {"kind":"follow_up","emoji":"🎯","text":"How long did that Thursday-night fix actually take you, and what did you have to reschedule because of it?","evidence_quote":"exact transcript line"},
  {"kind":"might_be_missing","emoji":"🔍","text":"Who else on the team got pulled into it when that happened?","evidence_quote":"exact transcript line"}
]

When nothing specific is worth surfacing this tick, return:
[]"#;

/// A guidance card surfaced during a live call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuidanceCard {
    /// "follow_up" | "might_be_missing" | "verify"
    pub kind: String,
    pub emoji: String,
    pub text: String,
    pub evidence_quote: String,
    /// End-timestamp (seconds) of the most recent utterance the card is
    /// reasoning about. Lets the UI anchor the card to the transcript even
    /// when API latency puts the card's arrival well after the moment.
    pub t_anchor: f64,
}

#[derive(Clone)]
struct RecentCard {
    kind: String,
    text: String,
}

/// Run the guidance loop. Polls the transcript buffer every 15s, skips if no
/// new finalized utterances, otherwise asks Sonnet for a single card. Cards
/// are deduped against recent output by passing them back into the prompt.
pub async fn run_guidance_loop(
    install_id: String,
    model: String,
    system_prompt: String,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    card_tx: mpsc::UnboundedSender<GuidanceCard>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
) {
    let client = reqwest::Client::new();
    let mut recent_cards: Vec<RecentCard> = Vec::new();
    let mut last_coached_len: usize = 0;

    loop {
        tokio::select! {
            _ = tokio::time::sleep(GUIDANCE_TICK) => {}
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("guidance loop cancelled");
                    return;
                }
            }
        }

        let (user_prompt, anchor) = {
            let buf = buffer.lock().await;
            let snapshot = buf.snapshot_for_guidance();
            if snapshot.utterance_count <= last_coached_len {
                continue;
            }
            last_coached_len = snapshot.utterance_count;

            if snapshot.transcript_block.is_empty() {
                continue;
            }

            let mut prompt = snapshot.transcript_block;
            if !recent_cards.is_empty() {
                prompt.push_str("\n\n## Recent cards (do NOT repeat these ideas):\n");
                for c in &recent_cards {
                    prompt.push_str(&format!("- [{}] {}\n", c.kind, c.text));
                }
            }
            (prompt, snapshot.anchor_t_end)
        };

        match call_anthropic(&client, &install_id, &model, &system_prompt, &user_prompt).await {
            Ok(cards) if cards.is_empty() => {
                tracing::debug!("guidance: no new cards");
            }
            Ok(cards) => {
                for mut card in cards.into_iter().take(MAX_CARDS_PER_TICK) {
                    card.t_anchor = anchor;
                    tracing::info!(
                        kind = %card.kind,
                        text = %card.text,
                        t_anchor = card.t_anchor,
                        "guidance card"
                    );
                    recent_cards.push(RecentCard {
                        kind: card.kind.clone(),
                        text: card.text.clone(),
                    });
                    if recent_cards.len() > RECENT_CARDS_REMEMBERED {
                        recent_cards.remove(0);
                    }
                    if card_tx.send(card).is_err() {
                        // Receiver dropped — session ended.
                        return;
                    }
                }
            }
            Err(e) => {
                tracing::warn!("guidance anthropic call failed: {e}");
            }
        }
    }
}

async fn call_anthropic(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<Vec<GuidanceCard>> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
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

    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("null");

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
        return Ok(Vec::new());
    }

    // Preferred schema is a JSON array of 0–2 cards; tolerate a single
    // object response as well since older prompt versions returned that
    // shape and we don't want a transient regression to lose a card.
    if let Ok(cards) = serde_json::from_str::<Vec<GuidanceCard>>(cleaned) {
        return Ok(cards);
    }
    if let Ok(card) = serde_json::from_str::<GuidanceCard>(cleaned) {
        return Ok(vec![card]);
    }
    tracing::warn!(raw = trimmed, "failed to parse guidance JSON");
    Ok(Vec::new())
}

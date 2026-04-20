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
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};

use crate::coach::coach_loop::TranscriptBuffer;

const GUIDANCE_TICK: Duration = Duration::from_secs(15);
const ANTHROPIC_API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const DEFAULT_GUIDANCE_MODEL: &str = "claude-sonnet-4-6";
const MAX_TOKENS: u32 = 400;

/// How many recent cards to show the model so it doesn't repeat itself.
const RECENT_CARDS_REMEMBERED: usize = 6;

const SYSTEM_PROMPT: &str = r#"You are a live discovery-call strategist. While a founder runs a customer discovery call, you watch the running transcript and propose ONE specific, grounded follow-up move they might otherwise miss. These cards pile into a side panel the founder can glance at between prospect answers, so each card must be specific enough to paste into the call verbatim.

## Card kinds
- "follow_up" 🎯 — The prospect just surfaced something meaty (a pain, a workaround, a cost, a key person, a time estimate, a specific event). Tell the founder the exact next question to ask to go one level deeper.
- "might_be_missing" 🔍 — There's an important dimension of this problem the founder hasn't probed yet (budget authority, frequency, prior attempts, who else is affected, what they do today). Surface it before the call moves on.
- "verify" ✓ — The prospect made a claim that's easy to accept at face value but would be stronger if grounded in a past, observable event. Tell the founder how to pin it down.

## Rules
- ONE card per response. No more.
- The "text" field must be 15–25 words. Write it as actionable guidance — "Ask her…", "Make sure to get…", "Verify…". It should be specific enough to paste verbatim.
- "evidence_quote" MUST be copied word-for-word from the transcript — it's the exact sentence that triggered this card.
- Do NOT repeat a card you've already emitted. Check the "Recent cards" section — if the same idea is already covered, return null.
- Do NOT write generic coaching advice. If nothing specific jumps out from the recent transcript, return null.
- Prefer depth over breadth: one great question is better than three mediocre ones.
- Return RAW JSON ONLY. No markdown fences, no commentary.

## Output schema
{"kind":"follow_up","emoji":"🎯","text":"Ask her to walk through the last Thursday-night fix — how many hours it took and what she had to reschedule.","evidence_quote":"exact transcript sentence"}

Or, if nothing specific is worth surfacing right now:
null"#;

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
    api_key: SecretString,
    model: String,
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

        match call_anthropic(&client, &api_key, &model, &user_prompt).await {
            Ok(Some(mut card)) => {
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
            Ok(None) => {
                tracing::debug!("guidance: no new card");
            }
            Err(e) => {
                tracing::warn!("guidance anthropic call failed: {e}");
            }
        }
    }
}

async fn call_anthropic(
    client: &reqwest::Client,
    api_key: &SecretString,
    model: &str,
    user_prompt: &str,
) -> Result<Option<GuidanceCard>> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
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

    if cleaned == "null" || cleaned.is_empty() {
        return Ok(None);
    }

    match serde_json::from_str::<GuidanceCard>(cleaned) {
        Ok(card) => Ok(Some(card)),
        Err(e) => {
            tracing::warn!(raw = trimmed, "failed to parse guidance JSON: {e}");
            Ok(None)
        }
    }
}

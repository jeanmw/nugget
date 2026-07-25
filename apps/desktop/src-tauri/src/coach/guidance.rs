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
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Mutex};

use crate::backend;
use crate::coach::coach_loop::TranscriptBuffer;

const GUIDANCE_TICK: Duration = Duration::from_secs(15);
pub const DEFAULT_GUIDANCE_MODEL: &str = "claude-sonnet-4-6";
/// Budget for up to 2 cards + some slack. Each card is ~100–150 tokens.
const MAX_TOKENS: u32 = 700;
/// Upper bound on cards per response. One card per tick — combined with the
/// cross-stream SurfaceGate (see `crate::coach::gate`), this keeps the
/// guidance stream from flooding the founder. The model is also told to
/// return at most one card; this is the hard backstop.
const MAX_CARDS_PER_TICK: usize = 1;

/// How many recent cards to show the model so it doesn't repeat itself.
const RECENT_CARDS_REMEMBERED: usize = 8;

pub use crate::coach::prompts::discovery::GUIDANCE_SYSTEM_PROMPT as SYSTEM_PROMPT;

/// Serde default for `GuidanceCard::priority`. A card the model emits
/// without a priority — or an older persisted row predating the field —
/// must read back as "normal", never "high", so it can't bypass the
/// surface gate's rationing. See the SurfaceGate in commands.rs.
pub(crate) fn default_normal_priority() -> String {
    "normal".to_string()
}

/// A guidance card surfaced during a live call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuidanceCard {
    /// "follow_up" | "might_be_missing" | "verify"
    pub kind: String,
    /// "high" | "normal" — model-assigned importance. High cards pin to the
    /// overlay/panel and clear a shorter gate floor; everything else is
    /// rationed by the gate. Defaults to "normal" (see `default_normal_priority`).
    #[serde(default = "default_normal_priority")]
    pub priority: String,
    /// Model-emitted glyph — but the forwarder OVERWRITES it from
    /// `nudge_type::card_family` (fixed per-family emoji, Pass-2.1), so it
    /// must DEFAULT: the model omits `emoji` on some ticks, and without a
    /// default the whole card failed `Vec<GuidanceCard>` deserialization
    /// and was silently lost (2026-07-24 guidance JSON parse warnings
    /// dropped several would-be post-call-advice cards).
    #[serde(default)]
    pub emoji: String,
    /// Family title (the same four-word vocabulary as nudges), stamped by
    /// the forwarder from `nudge_type::card_family` — the model never
    /// emits it, so it must default.
    #[serde(default)]
    pub label: String,
    pub text: String,
    pub evidence_quote: String,
    /// End-timestamp (seconds) of the most recent utterance the card is
    /// reasoning about. Lets the UI anchor the card to the transcript even
    /// when API latency puts the card's arrival well after the moment.
    /// The model never emits this — the runtime fills it from the snapshot
    /// anchor after parsing — so it must default, or every card fails to
    /// deserialize on the missing field.
    #[serde(default)]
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
    call_state: Option<Arc<tokio::sync::RwLock<crate::coach::state::AnyCallState>>>,
    initial_cursor: usize,
    drop_counters: Arc<crate::coach::counters::CoachDropCounters>,
    // Teleprompter body-shape enforcement (§8.7 — cards too). True for
    // builtin modes; false for custom (authored register) and never
    // reached for General (no guidance pipeline).
    shape_enforced: bool,
    surface_gate: Arc<std::sync::Mutex<crate::coach::gate::SurfaceGate>>,
) {
    let client = reqwest::Client::new();
    let mut recent_cards: Vec<RecentCard> = Vec::new();
    let mut last_coached_len: usize = initial_cursor;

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

        let (user_prompt, anchor, window_utterances) = {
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

            if let Some(ref cs) = call_state {
                let state = cs.read().await;
                prompt.push_str("\n\n");
                prompt.push_str(&state.format_block(snapshot.elapsed_min, snapshot.planned_min));
            }

            if !recent_cards.is_empty() {
                prompt.push_str("\n\n## Recent cards (do NOT repeat these ideas):\n");
                for c in &recent_cards {
                    prompt.push_str(&format!("- [{}] {}\n", c.kind, c.text));
                }
            }
            (prompt, snapshot.anchor_t_end, snapshot.window_utterances)
        };

        match call_anthropic(&client, &install_id, &model, &system_prompt, &user_prompt).await {
            Ok(cards) if cards.is_empty() => {
                tracing::debug!("guidance: no new cards");
            }
            Ok(cards) => {
                for mut card in cards.into_iter().take(MAX_CARDS_PER_TICK) {
                    // Anchor to the CITED moment when the quote verifies
                    // against the window the model saw; only quoteless
                    // cards fall back to the snapshot tail. An accurate
                    // anchor is what makes the gate's same-anchor
                    // arbitration meaningful for the card stream.
                    let anchor_u = crate::coach::coach_loop::anchor_utterance(
                        &card.evidence_quote,
                        &window_utterances,
                    );
                    let quote_matched = anchor_u.is_some();
                    card.t_anchor = anchor_u.map(|u| u.t_end).unwrap_or(anchor);

                    // Same hygiene as nudges (leaked internals, fabricated
                    // quotes) — kind-keyed exclusion exemptions simply
                    // never match card kinds. Rejects are not recorded:
                    // a fabricated card isn't advice the founder saw.
                    if let Some(reason) = crate::coach::suppress::hygiene_rejection(
                        &card.kind,
                        &card.text,
                        &card.evidence_quote,
                        quote_matched,
                    ) {
                        drop_counters
                            .exclusion
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        tracing::info!(
                            kind = %card.kind,
                            text = %card.text,
                            reason,
                            "hygiene: dropped guidance card"
                        );
                        continue;
                    }
                    if shape_enforced {
                        // Cards keep the question voice (they're literal
                        // asks) and a longer cap than nudges — prompted
                        // ≤20 words, drift-cap 24.
                        match crate::coach::suppress::teleprompter_shape(&card.text, 24) {
                            Ok(clean) => card.text = clean,
                            Err(reason) => {
                                drop_counters
                                    .exclusion
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                tracing::info!(
                                    kind = %card.kind,
                                    text = %card.text,
                                    reason,
                                    "shape: dropped malformed card body"
                                );
                                continue;
                            }
                        }
                    }

                    // Offer-time debounce against the gate's ADMITTED
                    // memory only: the model re-emits persistent intents
                    // despite the prompt block, and a re-offer of
                    // something the founder already SAW must die here
                    // (the 2026-07-22 "book 30 minutes" ×3 class). Keying
                    // on admitted state — not on this loop's own offers —
                    // is what preserves the retry property: an intent the
                    // gate dropped by cadence was never seen, and its
                    // re-emission is the retry mechanism, not a repeat.
                    // Verified anchors only (quoteless cards carry the
                    // snapshot tail, not a real moment).
                    let collide_anchor = if quote_matched { card.t_anchor } else { 0.0 };
                    let repeat = surface_gate
                        .lock()
                        .expect("surface gate mutex poisoned")
                        .would_collide(
                            &card.text,
                            collide_anchor,
                            &card.evidence_quote,
                            Instant::now(),
                        );
                    if repeat {
                        drop_counters
                            .debounce_guidance
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        tracing::info!(
                            kind = %card.kind,
                            t_anchor = card.t_anchor,
                            text = %card.text,
                            "debounce: re-offer of an already-surfaced intent"
                        );
                        continue;
                    }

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

    if cleaned.is_empty() {
        return Ok(Vec::new());
    }

    // Read just the first JSON value and ignore any trailing prose the
    // model appended (more common on custom-mode prompts). Preferred
    // schema is a JSON array of 0–2 cards; tolerate a single object too,
    // since older prompt versions returned that shape and we don't want a
    // transient regression to lose a card.
    let mut stream = serde_json::Deserializer::from_str(cleaned).into_iter::<serde_json::Value>();
    let value = match stream.next() {
        None | Some(Ok(serde_json::Value::Null)) => return Ok(Vec::new()),
        Some(Ok(v)) => v,
        Some(Err(_)) => {
            tracing::warn!(raw = trimmed, "failed to parse guidance JSON");
            return Ok(Vec::new());
        }
    };
    if let Ok(cards) = serde_json::from_value::<Vec<GuidanceCard>>(value.clone()) {
        return Ok(cards);
    }
    if let Ok(card) = serde_json::from_value::<GuidanceCard>(value) {
        return Ok(vec![card]);
    }
    tracing::warn!(raw = trimmed, "failed to parse guidance JSON");
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_deserializes_without_emoji() {
        // The forwarder stamps the fixed per-family emoji (Pass-2.1), so
        // the model omits `emoji` on some ticks. Before the serde default,
        // an emoji-less card failed BOTH the Vec and the object parse and
        // was silently lost (2026-07-24 "failed to parse guidance JSON"
        // warnings dropped real would-be post-call advice).
        let raw = r#"[{"kind":"anticipate","priority":"high","text":"They'll push on traction — have a number ready","evidence_quote":"all organizations stand to win"}]"#;
        let cards: Vec<GuidanceCard> =
            serde_json::from_str(raw).expect("emoji-less card must parse");
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].kind, "anticipate");
        assert_eq!(cards[0].priority, "high");
        assert_eq!(cards[0].emoji, "", "emoji defaults empty; the forwarder fills it");
    }
}

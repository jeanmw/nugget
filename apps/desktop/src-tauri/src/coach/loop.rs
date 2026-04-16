use anyhow::{Context, Result};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};

use crate::transcribe::{SpeakerId, Utterance};

const COACH_TICK: Duration = Duration::from_secs(12);
const ROLLING_WINDOW_SECS: f64 = 90.0;
const ANTHROPIC_API_URL: &str = "https://api.anthropic.com/v1/messages";
const COACH_MODEL: &str = "claude-haiku-4-5-20251001";

const SYSTEM_PROMPT: &str = r#"You are a live discovery call coach. Your job is to flag Mom Test violations IN REAL TIME. You are skeptical by default — most conversation is fine. Only flag clear, unambiguous violations.

## Three rules (The Mom Test)
1. Talk about THEIR life, not YOUR idea — any mention of "we're building", "our product", "what if we made" is pitching.
2. Ask about PAST SPECIFICS, not hypotheticals — "would you…", "do you think you'd…", "if we had…" are hypothetical traps.
3. Talk less, listen more — the founder should be <40% of total talk time. Extended monologues are a red flag.

## Anti-patterns to detect
- **Accepting hypotheticals**: prospect says "yeah I'd probably use that" and founder treats it as validation
- **Leading questions**: questions that telegraph the desired answer ("don't you think…", "wouldn't it be great if…")
- **Pitching instead of exploring**: describing features, showing demos, explaining your solution mid-interview
- **Accepting compliments as data**: "that sounds really cool" is not evidence of a real problem

## Output format
Return ONLY valid JSON. Either:
{"emoji":"🎯","text":"max 6 words","severity":"critical","rule":"name of violated rule","evidence_quote":"exact quote from transcript"}

Or if no critical violation: null

## Critical instructions
- When in doubt, return null. Silence preserves authority.
- Only flag CRITICAL violations — not minor style issues.
- The "text" field must be 6 words or fewer.
- The "evidence_quote" must be a real substring from the transcript.
- Return the raw JSON with no markdown fences or explanation."#;

/// Nudge emitted by the coach loop when a Mom Test violation is detected.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Nudge {
    pub emoji: String,
    pub text: String,
    pub severity: String,
    pub rule: String,
    pub evidence_quote: String,
}

/// Speaker ratio stats emitted alongside each coach tick.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeakerStats {
    pub founder_ratio: f64,
    pub total_seconds: f64,
}

/// Shared transcript buffer that the orchestrator appends to and the coach reads from.
pub struct TranscriptBuffer {
    utterances: Vec<Utterance>,
    last_coached_len: usize,
}

impl TranscriptBuffer {
    pub fn new() -> Self {
        Self {
            utterances: Vec::new(),
            last_coached_len: 0,
        }
    }

    pub fn push(&mut self, u: Utterance) {
        self.utterances.push(u);
    }

    /// True if new finalized utterances arrived since last coach tick.
    pub fn has_new_content(&self) -> bool {
        self.utterances.len() > self.last_coached_len
    }

    /// Finalized utterances within the rolling window.
    fn rolling_window(&self) -> Vec<&Utterance> {
        let latest_t = self
            .utterances
            .last()
            .map(|u| u.t_end)
            .unwrap_or(0.0);
        let cutoff = (latest_t - ROLLING_WINDOW_SECS).max(0.0);

        self.utterances
            .iter()
            .filter(|u| u.is_final && u.t_end >= cutoff)
            .collect()
    }

    /// Build the user prompt from the rolling window.
    fn build_user_prompt(&self) -> String {
        let window = self.rolling_window();
        if window.is_empty() {
            return String::new();
        }

        let mut lines = Vec::with_capacity(window.len() + 4);
        lines.push("## Recent transcript (rolling ~90s window)".to_string());

        let mut founder_duration = 0.0_f64;
        let mut prospect_duration = 0.0_f64;

        for u in &window {
            let label = match u.speaker {
                SpeakerId::Founder => "FOUNDER",
                SpeakerId::Prospect => "PROSPECT",
                SpeakerId::Unknown => "UNKNOWN",
            };
            lines.push(format!(
                "[{:.1}s-{:.1}s] {}: {}",
                u.t_start, u.t_end, label, u.text
            ));

            let dur = u.t_end - u.t_start;
            match u.speaker {
                SpeakerId::Founder => founder_duration += dur,
                SpeakerId::Prospect => prospect_duration += dur,
                SpeakerId::Unknown => {}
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

        lines.join("\n")
    }

    fn compute_stats(&self) -> SpeakerStats {
        let window = self.rolling_window();
        let mut founder_duration = 0.0_f64;
        let mut prospect_duration = 0.0_f64;

        for u in &window {
            let dur = u.t_end - u.t_start;
            match u.speaker {
                SpeakerId::Founder => founder_duration += dur,
                SpeakerId::Prospect => prospect_duration += dur,
                SpeakerId::Unknown => {}
            }
        }

        let total = founder_duration + prospect_duration;
        SpeakerStats {
            founder_ratio: if total > 0.0 {
                founder_duration / total
            } else {
                0.0
            },
            total_seconds: total,
        }
    }

    fn mark_coached(&mut self) {
        self.last_coached_len = self.utterances.len();
    }
}

/// Run the coaching loop. Checks the transcript buffer every ~12 seconds and
/// calls Anthropic Haiku when new content is available.
pub async fn run_coach_loop(
    api_key: SecretString,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    nudge_tx: mpsc::UnboundedSender<Nudge>,
    stats_tx: mpsc::UnboundedSender<SpeakerStats>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
) {
    let client = reqwest::Client::new();

    loop {
        tokio::select! {
            _ = tokio::time::sleep(COACH_TICK) => {}
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("coach loop cancelled");
                    return;
                }
            }
        }

        let (user_prompt, stats) = {
            let mut buf = buffer.lock().await;
            if !buf.has_new_content() {
                continue;
            }
            let prompt = buf.build_user_prompt();
            let stats = buf.compute_stats();
            buf.mark_coached();
            (prompt, stats)
        };

        if user_prompt.is_empty() {
            continue;
        }

        // Emit speaker stats on every tick
        let _ = stats_tx.send(stats);

        match call_anthropic(&client, &api_key, &user_prompt).await {
            Ok(Some(nudge)) => {
                if nudge.severity == "critical" {
                    tracing::info!(rule = %nudge.rule, text = %nudge.text, "coach nudge");
                    let _ = nudge_tx.send(nudge);
                }
            }
            Ok(None) => {
                tracing::debug!("coach: no violation detected");
            }
            Err(e) => {
                tracing::warn!("coach anthropic call failed: {e}");
            }
        }
    }
}

async fn call_anthropic(
    client: &reqwest::Client,
    api_key: &SecretString,
    user_prompt: &str,
) -> Result<Option<Nudge>> {
    let body = serde_json::json!({
        "model": COACH_MODEL,
        "max_tokens": 300,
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

    let resp_json: serde_json::Value = resp.json().await.context("failed to parse anthropic response")?;

    // Extract the text content from the response
    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("null");

    // Strip markdown code fences if present (Haiku sometimes wraps JSON in ```json ... ```)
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

    match serde_json::from_str::<Nudge>(cleaned) {
        Ok(nudge) => Ok(Some(nudge)),
        Err(e) => {
            tracing::warn!(raw = trimmed, "failed to parse nudge JSON: {e}");
            Ok(None)
        }
    }
}

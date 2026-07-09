use anyhow::{Context, Result};
use async_trait::async_trait;

use crate::backend;
use crate::coach::ModelProvider;

const ASK_MAX_TOKENS: u32 = 1_024;

pub struct AnthropicProvider {
    _model: String,
}

impl AnthropicProvider {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            _model: model.into(),
        }
    }
}

#[async_trait]
impl ModelProvider for AnthropicProvider {
    async fn complete_json(
        &self,
        _system: &str,
        _user: &str,
        _schema: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        unimplemented!("Anthropic provider not yet implemented")
    }
}

/// Non-streaming text completion used by the ad-hoc "ask a question" feature.
/// Routed through the backend proxy — desktop never sees the Anthropic key.
/// Returns the completion text plus token usage (for COGS telemetry on the
/// `ask` surface — the transcript is re-sent on every ask, so cache-hit
/// visibility matters here).
pub async fn complete_text(
    install_id: &str,
    model: &str,
    system: &str,
    user: &str,
) -> Result<(String, crate::telemetry::events::ModelUsage)> {
    let client = reqwest::Client::new();
    let body = serde_json::json!({
        "model": model,
        "max_tokens": ASK_MAX_TOKENS,
        "system": system,
        "messages": [
            { "role": "user", "content": user }
        ]
    });

    let resp = backend::proxy_post(&client, "anthropic", install_id)?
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

    // A safety refusal comes back as HTTP 200 with stop_reason="refusal" and
    // no usable text block. The old parser coerced that to "" and the caller
    // surfaced the misleading "model returned an empty answer" — so read the
    // stop reason and say what actually happened. (Mirrors the audit path's
    // stop_reason guard.)
    let stop_reason = resp_json.get("stop_reason").and_then(|s| s.as_str());
    if stop_reason == Some("refusal") {
        anyhow::bail!(
            "the model declined to answer this question (flagged by its content-safety system) — try rephrasing, or ask a more specific factual question about the call"
        );
    }

    // Concatenate every text block, skipping thinking/tool_use blocks — the
    // old `.first()` blindly took whichever block came first.
    let text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();

    if text.trim().is_empty() && stop_reason == Some("max_tokens") {
        anyhow::bail!("the answer was cut off before any text was produced (hit the token limit)");
    }

    let u = resp_json.get("usage");
    let field = |name: &str| {
        u.and_then(|u| u.get(name))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32
    };
    let usage = crate::telemetry::events::ModelUsage {
        prompt_tokens: field("input_tokens"),
        completion_tokens: field("output_tokens"),
        cached_tokens: field("cache_read_input_tokens"),
    };

    Ok((text, usage))
}

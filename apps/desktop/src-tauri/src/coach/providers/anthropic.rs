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

    let text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();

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

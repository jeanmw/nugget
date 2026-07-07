use anyhow::{Context, Result};
use async_trait::async_trait;

use crate::backend;
use crate::coach::ModelProvider;

const ASK_MAX_TOKENS: u32 = 1_024;

pub struct OpenAIProvider {
    _model: String,
}

impl OpenAIProvider {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            _model: model.into(),
        }
    }
}

#[async_trait]
impl ModelProvider for OpenAIProvider {
    async fn complete_json(
        &self,
        _system: &str,
        _user: &str,
        _schema: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        unimplemented!("OpenAI provider not yet implemented")
    }
}

/// Non-streaming text completion via OpenAI's Chat Completions API,
/// routed through the backend proxy. Returns the text plus token usage for
/// `ask`-surface COGS telemetry.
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
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ]
    });

    let resp = backend::proxy_post(&client, "openai", install_id)?
        .json(&body)
        .send()
        .await
        .context("openai request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("openai API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse openai response")?;

    let text = resp_json
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();

    let u = resp_json.get("usage");
    let field = |v: Option<&serde_json::Value>| v.and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let usage = crate::telemetry::events::ModelUsage {
        prompt_tokens: field(u.and_then(|u| u.get("prompt_tokens"))),
        completion_tokens: field(u.and_then(|u| u.get("completion_tokens"))),
        cached_tokens: field(
            u.and_then(|u| u.get("prompt_tokens_details"))
                .and_then(|d| d.get("cached_tokens")),
        ),
    };

    Ok((text, usage))
}

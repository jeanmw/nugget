use anyhow::{Context, Result};
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use crate::coach::ModelProvider;

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const ASK_MAX_TOKENS: u32 = 1_024;

pub struct AnthropicProvider {
    _api_key: SecretString,
    _model: String,
}

impl AnthropicProvider {
    pub fn new(api_key: SecretString, model: impl Into<String>) -> Self {
        Self {
            _api_key: api_key,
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
        // TODO: POST to /v1/messages with prompt caching on the system block.
        // Prompt caching is NOT optional — see CLAUDE.md "Things that will burn you".
        unimplemented!("Anthropic provider not yet implemented")
    }
}

/// Non-streaming text completion used by the ad-hoc "ask a question" feature.
/// Not in the hot live-nudge path, so prompt caching isn't wired here yet.
pub async fn complete_text(
    api_key: &SecretString,
    model: &str,
    system: &str,
    user: &str,
) -> Result<String> {
    let client = reqwest::Client::new();
    let body = serde_json::json!({
        "model": model,
        "max_tokens": ASK_MAX_TOKENS,
        "system": system,
        "messages": [
            { "role": "user", "content": user }
        ]
    });

    let resp = client
        .post(API_URL)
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

    let text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();

    Ok(text)
}

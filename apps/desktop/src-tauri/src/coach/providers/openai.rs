use anyhow::{Context, Result};
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use crate::coach::ModelProvider;

const API_URL: &str = "https://api.openai.com/v1/chat/completions";
const ASK_MAX_TOKENS: u32 = 1_024;

pub struct OpenAIProvider {
    _api_key: SecretString,
    _model: String,
}

impl OpenAIProvider {
    pub fn new(api_key: SecretString, model: impl Into<String>) -> Self {
        Self {
            _api_key: api_key,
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

/// Non-streaming text completion via OpenAI's Chat Completions API. Used
/// only by the user-driven "ask a question" feature — the live coach still
/// runs on Anthropic, so we don't need prompt caching on this path.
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
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ]
    });

    let resp = client
        .post(API_URL)
        .header("authorization", format!("Bearer {}", api_key.expose_secret()))
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .context("openai request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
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

    Ok(text)
}

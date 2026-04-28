use anyhow::{Context, Result};
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use crate::coach::ModelProvider;

const API_URL: &str = "https://api.deepseek.com/v1/chat/completions";
const ASK_MAX_TOKENS: u32 = 1_024;

pub struct DeepSeekProvider {
    _api_key: SecretString,
    _model: String,
}

impl DeepSeekProvider {
    pub fn new(api_key: SecretString, model: impl Into<String>) -> Self {
        Self {
            _api_key: api_key,
            _model: model.into(),
        }
    }
}

#[async_trait]
impl ModelProvider for DeepSeekProvider {
    async fn complete_json(
        &self,
        _system: &str,
        _user: &str,
        _schema: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        unimplemented!("DeepSeek provider not yet implemented")
    }
}

/// Non-streaming text completion via DeepSeek's OpenAI-compatible Chat
/// Completions endpoint. Wired for the post-call audit surface today;
/// not on the live-coach hot path. DeepSeek's context caching is
/// automatic at the API layer (no header / field opt-in), so common
/// prefixes — including the audit `SYSTEM_PROMPT` — are cached server
/// side without changes here. Cache hit/miss is reported via
/// `usage.prompt_cache_hit_tokens` / `prompt_cache_miss_tokens` if we
/// ever want to log it.
pub async fn complete_text(
    api_key: &SecretString,
    model: &str,
    system: &str,
    user: &str,
) -> Result<String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .context("build deepseek http client")?;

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
        .context("deepseek request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("deepseek API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse deepseek response")?;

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

/// Audit-tier JSON completion for DeepSeek. Mirrors the shape used by
/// `audit::generate_audit` for Anthropic but speaks OpenAI-compatible
/// chat-completions: `system` becomes a `system`-role message and the
/// audit user prompt becomes a single `user` message. Returns the raw
/// assistant text — the caller strips fences and parses JSON. Server-
/// side context caching means the long `SYSTEM_PROMPT` is cached
/// across calls without explicit cache_control markers.
pub async fn complete_audit_text(
    api_key: &SecretString,
    client: &reqwest::Client,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<(String, crate::telemetry::events::ModelUsage)> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": max_tokens,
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
        .context("deepseek request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("deepseek API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse deepseek response")?;

    // DeepSeek usage shape (OpenAI-compatible + cache fields):
    //   prompt_tokens, completion_tokens,
    //   prompt_cache_hit_tokens (subset of prompt_tokens that hit cache),
    //   prompt_cache_miss_tokens (the rest).
    let usage_json = resp_json.get("usage");
    let usage = crate::telemetry::events::ModelUsage {
        prompt_tokens: usage_json
            .and_then(|u| u.get("prompt_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
        completion_tokens: usage_json
            .and_then(|u| u.get("completion_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
        cached_tokens: usage_json
            .and_then(|u| u.get("prompt_cache_hit_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
    };

    if usage.prompt_tokens > 0 {
        tracing::debug!(
            prompt_tokens = usage.prompt_tokens,
            completion_tokens = usage.completion_tokens,
            cached_tokens = usage.cached_tokens,
            "deepseek audit usage"
        );
    }

    let text = resp_json
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();

    Ok((text, usage))
}

use anyhow::{Context, Result};
use async_trait::async_trait;

use crate::backend;
use crate::coach::ModelProvider;

const ASK_MAX_TOKENS: u32 = 1_024;

pub struct GoogleProvider {
    _model: String,
}

impl GoogleProvider {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            _model: model.into(),
        }
    }
}

#[async_trait]
impl ModelProvider for GoogleProvider {
    async fn complete_json(
        &self,
        _system: &str,
        _user: &str,
        _schema: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        unimplemented!("Google provider not yet implemented")
    }
}

/// Non-streaming text completion via Gemini's generateContent endpoint,
/// routed through the backend proxy. Gemini puts the model name in the
/// URL path; the proxy reads it from `X-Nugget-Model` so the request
/// body stays consistent with the other providers.
pub async fn complete_text(
    install_id: &str,
    model: &str,
    system: &str,
    user: &str,
) -> Result<(String, crate::telemetry::events::ModelUsage)> {
    let client = reqwest::Client::new();

    let body = serde_json::json!({
        "systemInstruction": {
            "parts": [{ "text": system }]
        },
        "contents": [
            {
                "role": "user",
                "parts": [{ "text": user }]
            }
        ],
        "generationConfig": {
            "maxOutputTokens": ASK_MAX_TOKENS,
            "temperature": 0.3
        }
    });

    let resp = backend::proxy_post(&client, "google", install_id)?
        .header("x-nugget-model", model)
        .json(&body)
        .send()
        .await
        .context("gemini request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("gemini API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse gemini response")?;

    let text = resp_json
        .get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|cand| cand.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();

    let u = resp_json.get("usageMetadata");
    let field = |name: &str| {
        u.and_then(|u| u.get(name))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32
    };
    let usage = crate::telemetry::events::ModelUsage {
        prompt_tokens: field("promptTokenCount"),
        completion_tokens: field("candidatesTokenCount"),
        cached_tokens: field("cachedContentTokenCount"),
    };

    Ok((text, usage))
}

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
/// URL path; the proxy reads it from `X-Discovery-Model` so the request
/// body stays consistent with the other providers.
pub async fn complete_text(
    install_id: &str,
    model: &str,
    system: &str,
    user: &str,
) -> Result<String> {
    let client = reqwest::Client::new();
    let url = backend::proxy_url("google")?;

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

    let resp = client
        .post(&url)
        .header("x-install-id", install_id)
        .header("x-discovery-model", model)
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .context("gemini request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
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

    Ok(text)
}

use anyhow::{Context, Result};
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use crate::coach::ModelProvider;

const API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";
const ASK_MAX_TOKENS: u32 = 1_024;

pub struct GoogleProvider {
    _api_key: SecretString,
    _model: String,
}

impl GoogleProvider {
    pub fn new(api_key: SecretString, model: impl Into<String>) -> Self {
        Self {
            _api_key: api_key,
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

/// Non-streaming text completion via Gemini's generateContent endpoint.
/// Uses `systemInstruction` for the system prompt (Gemini's analogue to
/// Anthropic's `system` field). No context caching on this path yet — the
/// full transcript is inlined per call; Gemini's long-context pricing
/// makes that practical for occasional user-driven asks.
pub async fn complete_text(
    api_key: &SecretString,
    model: &str,
    system: &str,
    user: &str,
) -> Result<String> {
    let client = reqwest::Client::new();
    let url = format!(
        "{}/{}:generateContent?key={}",
        API_BASE,
        model,
        api_key.expose_secret()
    );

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

    // Concatenate all text parts from the first candidate (Gemini can return
    // multiple parts, e.g. when it splits thinking/output blocks).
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

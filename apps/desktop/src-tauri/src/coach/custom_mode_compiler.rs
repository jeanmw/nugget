use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::backend;
use crate::coach::custom_mode::{MethodologyRule, SharedTrigger};
use crate::coach::prompts::custom::COMPILER_SYSTEM_PROMPT;

pub const COMPILER_MODEL: &str = "claude-sonnet-4-6";
const COMPILER_MAX_TOKENS: u32 = 6_144;

/// Subset of `CustomMode` that the compiler LLM is responsible for. The
/// caller fills in `id`, `slug`, `source`, and `version` when persisting.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompiledMode {
    pub label: String,
    pub emoji: String,
    pub accent_color: String,
    pub persona: String,
    pub one_liner: String,
    pub coach_rules: Vec<MethodologyRule>,
    #[serde(default)]
    pub guidance_focus: Vec<String>,
    #[serde(default)]
    pub shared_triggers: Vec<SharedTrigger>,
}

pub async fn compile(install_id: &str, description: &str) -> Result<CompiledMode> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(90))
        .build()
        .context("build http client")?;

    let body = serde_json::json!({
        "model": COMPILER_MODEL,
        "max_tokens": COMPILER_MAX_TOKENS,
        "system": [
            {
                "type": "text",
                "text": COMPILER_SYSTEM_PROMPT,
                "cache_control": { "type": "ephemeral" }
            }
        ],
        "messages": [
            { "role": "user", "content": description }
        ]
    });

    let resp = backend::proxy_post(&client, "anthropic", install_id)?
        .json(&body)
        .send()
        .await
        .context("compiler request failed")?;

    let status = resp.status();
    if !status.is_success() {
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("compiler API error {status}: {text}");
    }

    let payload: serde_json::Value =
        resp.json().await.context("parse anthropic compiler response")?;
    let text = payload
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .context("anthropic compiler response missing content[0].text")?;

    let trimmed = strip_optional_json_fences(text);
    let compiled: CompiledMode = serde_json::from_str(trimmed)
        .with_context(|| format!("parse compiler output as CompiledMode: {trimmed}"))?;

    Ok(compiled)
}

/// The compiler prompt forbids markdown fences, but defensive: a stray
/// ```json…``` wrapper would otherwise turn a perfectly good output into
/// a hard parse failure. Strip and retry — this only triggers on model
/// noncompliance, never on conforming output.
fn strip_optional_json_fences(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        return rest.trim().trim_end_matches("```").trim();
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        return rest.trim().trim_end_matches("```").trim();
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_json_fence() {
        let input = "```json\n{\"label\":\"x\"}\n```";
        assert_eq!(strip_optional_json_fences(input), "{\"label\":\"x\"}");
    }

    #[test]
    fn strips_bare_fence() {
        let input = "```\n{\"label\":\"x\"}\n```";
        assert_eq!(strip_optional_json_fences(input), "{\"label\":\"x\"}");
    }

    #[test]
    fn passes_through_clean_json() {
        let input = "  {\"label\":\"x\"}  ";
        assert_eq!(strip_optional_json_fences(input), "{\"label\":\"x\"}");
    }

    #[test]
    fn compiled_mode_round_trips() {
        let m = CompiledMode {
            label: "VC".into(),
            emoji: "💸".into(),
            accent_color: "#7c3aed".into(),
            persona: "VC".into(),
            one_liner: "Catch hype".into(),
            coach_rules: vec![],
            guidance_focus: vec!["traction".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
        };
        let json = serde_json::to_string(&m).unwrap();
        let back: CompiledMode = serde_json::from_str(&json).unwrap();
        assert_eq!(m, back);
    }
}

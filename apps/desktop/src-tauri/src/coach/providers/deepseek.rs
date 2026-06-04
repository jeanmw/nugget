use anyhow::{Context, Result};
use async_trait::async_trait;
use futures::StreamExt;
use serde_json::Value;

use crate::backend;
use crate::coach::ModelProvider;

const ASK_MAX_TOKENS: u32 = 1_024;

pub struct DeepSeekProvider {
    _model: String,
}

impl DeepSeekProvider {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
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
/// Completions endpoint. Routed through the backend proxy. DeepSeek's
/// context caching is automatic at the API layer (no header / field
/// opt-in), so common prefixes are cached server side without changes
/// here. Cache hit/miss is reported via `usage.prompt_cache_hit_tokens`
/// / `prompt_cache_miss_tokens` if we ever want to log it.
pub async fn complete_text(
    install_id: &str,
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

    let resp = backend::proxy_post(&client, "deepseek", install_id)?
        .json(&body)
        .send()
        .await
        .context("deepseek request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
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
/// audit user prompt becomes a single `user` message.
///
/// Streams the audit completion (`"stream": true`) and reassembles the
/// OpenAI-style SSE deltas (`choices[].delta.content`) into the same
/// flat string the non-streaming path returned — the caller strips
/// fences and parses JSON unchanged.
///
/// WHY streaming: a long audit completion can take >60s to finish, which
/// trips the backend proxy's time-to-first-byte guard and 504s.
/// Streaming makes the first byte arrive in seconds so the TTFB timer
/// never fires; total duration is no longer bounded. DeepSeek's context
/// caching is automatic at the API layer, so no cache field is needed
/// here. Usage arrives in a final chunk when `stream_options.include_usage`
/// is set.
pub async fn complete_audit_text(
    install_id: &str,
    _client: &reqwest::Client,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<(String, crate::telemetry::events::ModelUsage)> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": max_tokens,
        "stream": true,
        "stream_options": { "include_usage": true },
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ]
    });

    // reqwest::Client::new() has no timeout; give the streaming call a
    // generous total budget so a stalled upstream can't hang the audit
    // task forever.
    let stream_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .context("build deepseek streaming client")?;

    let resp = backend::proxy_post(&stream_client, "deepseek", install_id)?
        .json(&body)
        .send()
        .await
        .context("deepseek request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("deepseek API error {status}: {text}");
    }

    let mut stream = resp.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut acc = DeepSeekStreamAccumulator::default();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("deepseek stream read failed")?;
        buffer.extend_from_slice(&chunk);

        // Decode only complete lines so a multibyte UTF-8 char split across
        // TCP chunks isn't corrupted.
        while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            acc.ingest_line(line.trim_end_matches(['\r', '\n']))?;
        }
    }

    if !buffer.is_empty() {
        let line = String::from_utf8_lossy(&buffer);
        acc.ingest_line(line.trim_end_matches(['\r', '\n']))?;
    }

    if !acc.saw_text {
        anyhow::bail!("deepseek stream produced no text");
    }

    if acc.usage.prompt_tokens > 0 {
        tracing::debug!(
            prompt_tokens = acc.usage.prompt_tokens,
            completion_tokens = acc.usage.completion_tokens,
            cached_tokens = acc.usage.cached_tokens,
            "deepseek audit usage"
        );
    }

    Ok((acc.text, acc.usage))
}

/// Reassembles an OpenAI-compatible streaming (SSE) response into the
/// final text plus token usage. Text comes from `choices[].delta.content`;
/// the terminal usage chunk (enabled via `stream_options.include_usage`)
/// carries a top-level `usage` object with empty `choices`. The
/// `data: [DONE]` sentinel and blank separators are ignored.
#[derive(Default)]
struct DeepSeekStreamAccumulator {
    text: String,
    saw_text: bool,
    usage: crate::telemetry::events::ModelUsage,
}

impl DeepSeekStreamAccumulator {
    fn ingest_line(&mut self, line: &str) -> Result<()> {
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }

        let event: Value =
            serde_json::from_str(data).context("parse deepseek SSE data line")?;

        if let Some(text) = event
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.first())
            .and_then(|choice| choice.get("delta"))
            .and_then(|d| d.get("content"))
            .and_then(|t| t.as_str())
        {
            if !text.is_empty() {
                self.text.push_str(text);
                self.saw_text = true;
            }
        }

        if let Some(usage_json) = event.get("usage").filter(|u| !u.is_null()) {
            self.usage.prompt_tokens = usage_json
                .get("prompt_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            self.usage.completion_tokens = usage_json
                .get("completion_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            self.usage.cached_tokens = usage_json
                .get("prompt_cache_hit_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
        }

        Ok(())
    }
}

#[cfg(test)]
mod stream_tests {
    use super::DeepSeekStreamAccumulator;

    fn run(lines: &[&str]) -> DeepSeekStreamAccumulator {
        let mut acc = DeepSeekStreamAccumulator::default();
        for line in lines {
            acc.ingest_line(line).expect("line should parse");
        }
        acc
    }

    #[test]
    fn accumulates_delta_content_and_usage() {
        let acc = run(&[
            r#"data: {"choices":[{"delta":{"role":"assistant","content":"{\"call"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"Summary\":\"hi\"}"}}]}"#,
            r#"data: {"choices":[],"usage":{"prompt_tokens":900,"completion_tokens":30,"prompt_cache_hit_tokens":800}}"#,
            "data: [DONE]",
        ]);
        assert!(acc.saw_text);
        assert_eq!(acc.text, "{\"callSummary\":\"hi\"}");
        assert_eq!(acc.usage.prompt_tokens, 900);
        assert_eq!(acc.usage.completion_tokens, 30);
        assert_eq!(acc.usage.cached_tokens, 800);
    }

    #[test]
    fn ignores_done_and_blank_lines() {
        let acc = run(&[
            "",
            "data: [DONE]",
            r#"data: {"choices":[{"delta":{"content":"a"}}]}"#,
        ]);
        assert_eq!(acc.text, "a");
    }

    #[test]
    fn malformed_data_line_errors() {
        let mut acc = DeepSeekStreamAccumulator::default();
        assert!(acc.ingest_line("data: {nope").is_err());
    }
}

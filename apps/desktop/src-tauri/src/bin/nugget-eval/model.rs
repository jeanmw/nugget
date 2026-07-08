//! Direct Anthropic Messages API client for the eval harness. Same
//! request shape the production proxy forwards, but hitting the API
//! directly with ANTHROPIC_API_KEY — the harness must not depend on a
//! running backend for classify/replay calls.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::sync::Semaphore;

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const MAX_ATTEMPTS: u32 = 4;

pub struct CallResult {
    pub text: String,
    /// Per-call usage is parsed and kept for callers that want it; the
    /// client also accumulates run totals (see `usage_totals`).
    #[allow(dead_code)]
    pub input_tokens: u64,
    #[allow(dead_code)]
    pub output_tokens: u64,
    pub latency_ms: u64,
}

pub struct AnthropicClient {
    http: reqwest::Client,
    api_key: String,
    semaphore: Arc<Semaphore>,
    total_input: AtomicU64,
    total_output: AtomicU64,
    total_calls: AtomicU64,
    total_retries: AtomicU64,
}

impl AnthropicClient {
    pub fn new(api_key: String, concurrency: usize) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .context("build http client")?;
        Ok(Self {
            http,
            api_key,
            semaphore: Arc::new(Semaphore::new(concurrency.max(1))),
            total_input: AtomicU64::new(0),
            total_output: AtomicU64::new(0),
            total_calls: AtomicU64::new(0),
            total_retries: AtomicU64::new(0),
        })
    }

    /// (calls, input_tokens, output_tokens, retries) across the whole run.
    pub fn usage_totals(&self) -> (u64, u64, u64, u64) {
        (
            self.total_calls.load(Ordering::Relaxed),
            self.total_input.load(Ordering::Relaxed),
            self.total_output.load(Ordering::Relaxed),
            self.total_retries.load(Ordering::Relaxed),
        )
    }

    /// One non-streaming completion, gated by the shared concurrency
    /// semaphore, with retry on 429/500/529/network errors.
    pub async fn complete(
        &self,
        model: &str,
        system: &str,
        user: &str,
        max_tokens: u32,
    ) -> Result<CallResult> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .context("semaphore closed")?;

        let body = serde_json::json!({
            "model": model,
            "max_tokens": max_tokens,
            "system": system,
            "messages": [{ "role": "user", "content": user }],
        });

        let mut backoff = Duration::from_secs(2);
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 1..=MAX_ATTEMPTS {
            let started = Instant::now();
            let resp = self
                .http
                .post(API_URL)
                .header("x-api-key", &self.api_key)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json")
                .json(&body)
                .send()
                .await;

            match resp {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if matches!(status, 429 | 500 | 529) {
                        let retry_after = resp
                            .headers()
                            .get("retry-after")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.parse::<u64>().ok())
                            .map(Duration::from_secs);
                        let text = resp.text().await.unwrap_or_default();
                        last_err = Some(anyhow::anyhow!("anthropic {status}: {text}"));
                        if attempt < MAX_ATTEMPTS {
                            self.total_retries.fetch_add(1, Ordering::Relaxed);
                            tokio::time::sleep(retry_after.unwrap_or(backoff)).await;
                            backoff *= 2;
                            continue;
                        }
                        break;
                    }
                    if !resp.status().is_success() {
                        let text = resp.text().await.unwrap_or_default();
                        anyhow::bail!("anthropic API error {status}: {text}");
                    }
                    let latency_ms = started.elapsed().as_millis() as u64;
                    let json: serde_json::Value =
                        resp.json().await.context("parse anthropic response")?;
                    return self.finish(json, latency_ms);
                }
                Err(e) => {
                    last_err = Some(anyhow::Error::from(e).context("anthropic request failed"));
                    if attempt < MAX_ATTEMPTS {
                        self.total_retries.fetch_add(1, Ordering::Relaxed);
                        tokio::time::sleep(backoff).await;
                        backoff *= 2;
                        continue;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("anthropic call failed")))
    }

    fn finish(&self, json: serde_json::Value, latency_ms: u64) -> Result<CallResult> {
        // Count usage FIRST — a truncated response still costs money and
        // must show up in the run totals even though we bail on it below.
        let usage = json.get("usage");
        let input_tokens = usage
            .and_then(|u| u.get("input_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let output_tokens = usage
            .and_then(|u| u.get("output_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        self.total_calls.fetch_add(1, Ordering::Relaxed);
        self.total_input.fetch_add(input_tokens, Ordering::Relaxed);
        self.total_output
            .fetch_add(output_tokens, Ordering::Relaxed);

        let stop_reason = json
            .get("stop_reason")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if stop_reason == "max_tokens" {
            anyhow::bail!("anthropic response truncated at max_tokens");
        }
        let text = json
            .get("content")
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.first())
            .and_then(|block| block.get("text"))
            .and_then(|t| t.as_str())
            .context("anthropic response missing content[0].text")?
            .to_string();
        Ok(CallResult {
            text,
            input_tokens,
            output_tokens,
            latency_ms,
        })
    }
}

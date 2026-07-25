//! Anonymous, metrics-only telemetry. Strictly no transcript, audit,
//! nudge, or prompt content can be sent — the typed [`Event`] enum has
//! no `String` content fields, so the type system enforces it.
//!
//! Events flow into a bounded channel and are drained in the background
//! every 30 seconds (or on flush). Failures are logged and dropped; we
//! never block user-facing flows or retry past one attempt.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use serde::Serialize;
use tokio::sync::mpsc::{self, Sender};
use tokio::time::Instant;

pub mod events;
pub use events::{Event, ReportSurfaceOpenedAttrs};

/// Compile-time backend URL. Distributable builds set this via
/// `NUGGET_TELEMETRY_URL` at build time; local dev falls back to
/// the deployed Fly backend so dogfooding sessions land in the same
/// telemetry stream as released builds. To exercise a local
/// `pnpm backend:dev` instead, export
/// `NUGGET_TELEMETRY_URL=http://localhost:8787` before
/// `pnpm dev`. An empty string disables the client entirely.
const COMPILE_TIME_URL: Option<&str> = option_env!("NUGGET_TELEMETRY_URL");
const DEV_FALLBACK_URL: &str = "https://api.nugget.rocks";

const CHANNEL_CAPACITY: usize = 256;
const FLUSH_INTERVAL: Duration = Duration::from_secs(30);
const MAX_BATCH: usize = 100;

#[derive(Debug, Clone, Serialize)]
struct Envelope {
    install_id: String,
    app_version: String,
    os: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    os_version: Option<String>,
    client_ts: i64,
    #[serde(flatten)]
    event: Event,
}

pub struct TelemetryClient {
    sender: Option<Sender<Envelope>>,
    install_id: String,
    app_version: String,
    enabled: AtomicBool,
}

impl TelemetryClient {
    /// Build a client and spawn the background drainer. If `install_id`
    /// is empty or no backend URL is configured, returns a stub that
    /// drops everything on the floor (so dogfooding without telemetry
    /// configured is silent, not noisy).
    pub fn new(install_id: String, enabled: bool) -> Arc<Self> {
        let app_version = env!("CARGO_PKG_VERSION").to_string();

        // Suppress telemetry unless this binary was built by the official
        // release pipeline. Two cases get stubbed:
        //   1. Debug builds (`pnpm dev` / `tauri dev`).
        //   2. Local release builds without NUGGET_PROXY_SECRET baked in.
        //      Production CI builds set this secret to enable the HMAC
        //      envelope on /v1/proxy/* calls; its absence is a reliable
        //      "this is not an official build" signal.
        let is_official_release =
            !cfg!(debug_assertions) && option_env!("NUGGET_PROXY_SECRET").is_some();
        if !is_official_release {
            tracing::info!("telemetry: not an official release build, suppressing events");
            return Arc::new(Self::stub(install_id, app_version, enabled));
        }

        let base_url = match COMPILE_TIME_URL {
            Some(s) if !s.is_empty() => s.to_string(),
            Some(_) => return Arc::new(Self::stub(install_id, app_version, enabled)),
            None => DEV_FALLBACK_URL.to_string(),
        };
        if install_id.is_empty() {
            tracing::warn!("telemetry: empty install_id, running as stub");
            return Arc::new(Self::stub(install_id, app_version, enabled));
        }

        let (tx, mut rx) = mpsc::channel::<Envelope>(CHANNEL_CAPACITY);
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| Client::new());

        let endpoint = format!("{}/telemetry/events", base_url.trim_end_matches('/'));

        // tauri::async_runtime::spawn (not tokio::spawn) — TelemetryClient::new
        // is called from Tauri's setup() callback, which runs from inside the
        // Cocoa applicationDidFinishLaunching notification. Tauri's tokio
        // runtime is not in thread-local context there, so a bare
        // tokio::spawn panics with "must be called from the context of a Tokio
        // 1.x runtime", which can't unwind through Objective-C frames and
        // aborts the whole app. This was the macOS-26.3 startup crash from
        // 2026-04-27.
        tauri::async_runtime::spawn(async move {
            let mut buf: Vec<Envelope> = Vec::with_capacity(MAX_BATCH);
            let mut next_flush = Instant::now() + FLUSH_INTERVAL;
            loop {
                let now = Instant::now();
                let until = next_flush.saturating_duration_since(now);
                tokio::select! {
                    msg = rx.recv() => {
                        match msg {
                            Some(env) => {
                                buf.push(env);
                                if buf.len() >= MAX_BATCH {
                                    flush_batch(&http, &endpoint, &mut buf).await;
                                    next_flush = Instant::now() + FLUSH_INTERVAL;
                                }
                            }
                            None => {
                                // Sender dropped — final flush and exit.
                                flush_batch(&http, &endpoint, &mut buf).await;
                                break;
                            }
                        }
                    }
                    _ = tokio::time::sleep(until) => {
                        flush_batch(&http, &endpoint, &mut buf).await;
                        next_flush = Instant::now() + FLUSH_INTERVAL;
                    }
                }
            }
        });

        Arc::new(Self {
            sender: Some(tx),
            install_id,
            app_version,
            enabled: AtomicBool::new(enabled),
        })
    }

    fn stub(install_id: String, app_version: String, enabled: bool) -> Self {
        Self {
            sender: None,
            install_id,
            app_version,
            enabled: AtomicBool::new(enabled),
        }
    }

    /// Fire-and-forget. The `metrics_opt_out` event is special-cased —
    /// it's allowed through even when the client is "disabled" so the
    /// backend learns about the toggle flip.
    pub fn emit(&self, event: Event) {
        let allowed =
            self.enabled.load(Ordering::Relaxed) || matches!(event, Event::MetricsOptOut {});
        if !allowed {
            return;
        }
        let Some(tx) = &self.sender else { return };

        let env = Envelope {
            install_id: self.install_id.clone(),
            app_version: self.app_version.clone(),
            os: os_tag(),
            os_version: None,
            client_ts: now_ms(),
            event,
        };
        if let Err(e) = tx.try_send(env) {
            // Channel full or closed — drop. We never block.
            tracing::debug!("telemetry drop: {e}");
        }
    }

    pub fn set_enabled(&self, b: bool) {
        self.enabled.store(b, Ordering::Relaxed);
    }

    pub fn install_id(&self) -> &str {
        &self.install_id
    }
}

async fn flush_batch(http: &Client, endpoint: &str, buf: &mut Vec<Envelope>) {
    if buf.is_empty() {
        return;
    }
    let body = serde_json::json!({ "events": &buf });
    match http.post(endpoint).json(&body).send().await {
        Ok(resp) if resp.status().is_success() => {
            tracing::debug!("telemetry: posted {} events", buf.len());
        }
        Ok(resp) => {
            tracing::warn!("telemetry: backend rejected batch ({})", resp.status());
        }
        Err(e) => {
            tracing::warn!("telemetry: post failed ({e})");
        }
    }
    buf.clear();
}

fn os_tag() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

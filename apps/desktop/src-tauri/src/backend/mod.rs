//! Nugget backend client for the managed model proxy.
//!
//! All LLM and audit calls from the desktop go through the Hono backend
//! at /v1/proxy/<provider>. The backend reveals server-held API keys
//! from `provider_keys`, forwards the request body verbatim to the
//! upstream, and streams the response back. The desktop never sees
//! provider API keys.
//!
//! `NUGGET_TELEMETRY_URL` is reused as the backend URL since both
//! channels live on the same Fly app — keeping a single env var avoids
//! divergence in distributable builds. An empty string disables both;
//! unset falls back to the deployed Fly backend so dogfooding lands in
//! the same stream as released builds.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const COMPILE_TIME_URL: Option<&str> = option_env!("NUGGET_TELEMETRY_URL");
const DEV_FALLBACK_URL: &str = "https://api.nugget.rocks";

/// Resolve the backend base URL. Returns `None` when explicitly disabled
/// (compile-time empty string), in which case all proxy calls fail fast
/// — there is no local-only fallback now that desktop holds no LLM keys.
pub fn base_url() -> Option<String> {
    match COMPILE_TIME_URL {
        Some(s) if s.is_empty() => None,
        Some(s) => Some(s.trim_end_matches('/').to_string()),
        None => Some(DEV_FALLBACK_URL.to_string()),
    }
}

/// Build the full proxy URL for a provider, e.g.
/// `https://api.nugget.rocks/v1/proxy/anthropic`.
pub fn proxy_url(provider: &str) -> Result<String> {
    let base = base_url().context("backend URL disabled at build time")?;
    Ok(format!("{}/v1/proxy/{}", base, provider))
}

/// Surface name → (provider, model) returned by /v1/models/config.
/// Cached briefly per-process so we don't refetch on every coach tick.
#[derive(Debug, Clone, Deserialize)]
pub struct SurfaceAssignment {
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Deserialize)]
struct ModelsConfigResponse {
    surfaces: HashMap<String, SurfaceAssignment>,
}

/// Cached snapshot of the surface→model assignments. Refreshed on
/// session start; if the backend is unreachable, the previous snapshot
/// (or the compiled defaults) is returned so a transient outage doesn't
/// block the user from running a session.
#[derive(Default)]
struct CacheState {
    last_fetched: Option<Instant>,
    snapshot: Option<HashMap<String, SurfaceAssignment>>,
}

#[derive(Default)]
pub struct SurfaceModelsCache {
    state: Mutex<CacheState>,
}

const CACHE_TTL: Duration = Duration::from_secs(60);

impl SurfaceModelsCache {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Fetch the surface→model config from the backend, returning a
    /// fresh snapshot or the cached one if the call fails. Always
    /// returns Some — falls back to compiled defaults when both the
    /// backend and cache are unavailable.
    pub async fn refresh(&self) -> HashMap<String, SurfaceAssignment> {
        if let Some(s) = self.cached() {
            return s;
        }
        match fetch_surface_models().await {
            Ok(map) => {
                let mut state = self.state.lock().unwrap();
                state.snapshot = Some(map.clone());
                state.last_fetched = Some(Instant::now());
                map
            }
            Err(e) => {
                tracing::warn!("backend models config fetch failed: {e}");
                let cached = self
                    .state
                    .lock()
                    .unwrap()
                    .snapshot
                    .clone()
                    .unwrap_or_else(default_surface_models);
                cached
            }
        }
    }

    fn cached(&self) -> Option<HashMap<String, SurfaceAssignment>> {
        let state = self.state.lock().unwrap();
        match (state.last_fetched, state.snapshot.as_ref()) {
            (Some(t), Some(s)) if t.elapsed() < CACHE_TTL => Some(s.clone()),
            _ => None,
        }
    }
}

async fn fetch_surface_models() -> Result<HashMap<String, SurfaceAssignment>> {
    let base = base_url().context("backend URL disabled")?;
    let url = format!("{}/v1/models/config", base);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .context("build http client")?;
    let resp = client.get(&url).send().await.context("fetch models/config")?;
    if !resp.status().is_success() {
        anyhow::bail!("models/config returned {}", resp.status());
    }
    let body: ModelsConfigResponse = resp.json().await.context("parse models/config")?;
    Ok(body.surfaces)
}

/// Compile-time defaults that match the seeded backend rows. Returned
/// when both the network and the cache are empty so the app still works
/// on first launch with no internet.
pub fn default_surface_models() -> HashMap<String, SurfaceAssignment> {
    let mut m = HashMap::new();
    m.insert(
        "live".into(),
        SurfaceAssignment {
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
        },
    );
    m.insert(
        "guidance".into(),
        SurfaceAssignment {
            provider: "anthropic".into(),
            model: "claude-sonnet-4-6".into(),
        },
    );
    m.insert(
        "audit".into(),
        SurfaceAssignment {
            provider: "anthropic".into(),
            model: "claude-sonnet-4-6".into(),
        },
    );
    m.insert(
        "ask".into(),
        SurfaceAssignment {
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
        },
    );
    m
}

/// Fetch the server-managed Deepgram key. Deepgram is a streaming
/// WebSocket so we don't proxy it through the backend; the desktop
/// opens the WS directly. The key lives on the backend and rotates
/// from there. Called on app launch and cached in the local
/// `api_keys.json` store so transient backend outages don't kill
/// transcription.
pub async fn fetch_deepgram_key(install_id: &str) -> Result<String> {
    let base = base_url().context("backend URL disabled")?;
    let url = format!("{}/v1/deepgram/key", base);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .context("build http client")?;
    let resp = client
        .get(&url)
        .header("x-install-id", install_id)
        .send()
        .await
        .context("fetch deepgram/key")?;
    if !resp.status().is_success() {
        anyhow::bail!("deepgram/key returned {}", resp.status());
    }
    #[derive(Deserialize)]
    struct R {
        key: String,
    }
    let body: R = resp.json().await.context("parse deepgram/key")?;
    Ok(body.key)
}

/// Resolve a single surface from a snapshot, falling back to the
/// compiled default for that surface if it is missing from the map.
pub fn assignment_for(
    snapshot: &HashMap<String, SurfaceAssignment>,
    surface: &str,
) -> SurfaceAssignment {
    if let Some(a) = snapshot.get(surface) {
        return a.clone();
    }
    default_surface_models()
        .remove(surface)
        .unwrap_or_else(|| SurfaceAssignment {
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
        })
}

//! Nugget backend client for the managed model proxy.
//!
//! All LLM and audit calls from the desktop go through the Hono backend
//! at /v1/proxy/<provider>. The backend reveals server-held API keys
//! from `provider_keys`, forwards the request body verbatim to the
//! upstream, and streams the response back. The desktop never sees
//! provider API keys.
//!
//! The post-call audit surface sends `"stream": true` and consumes the
//! upstream SSE response incrementally (see `audit::generate_audit` and
//! the provider stream accumulators). This keeps the proxy's
//! time-to-first-byte guard (`UPSTREAM_TTFB_TIMEOUT_MS`, 60s) satisfied
//! on long transcripts: the first byte arrives in seconds, so the audit
//! no longer 504s on big calls. The proxy relays the streamed body
//! verbatim and stops the TTFB clock the instant headers land — total
//! generation time is uncapped.
//!
//! `NUGGET_TELEMETRY_URL` is reused as the backend URL since both
//! channels live on the same Fly app — keeping a single env var avoids
//! divergence in distributable builds. An empty string disables both;
//! unset falls back to a local backend, so a build never sends call
//! content to a host its builder did not choose.

use anyhow::{Context, Result};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const COMPILE_TIME_URL: Option<&str> = option_env!("NUGGET_TELEMETRY_URL");
const DEV_FALLBACK_URL: &str = "http://localhost:8787";

/// Shared HMAC secret for the /v1/proxy/* envelope. Baked into release
/// builds at compile time; absent in dev. When absent, requests go out
/// unsigned and the backend accepts them only if its NUGGET_PROXY_SECRET
/// is also unset (dogfood / pre-distribution mode). Once both sides have
/// the secret set, every request must carry a valid signature.
const COMPILE_TIME_PROXY_SECRET: Option<&str> = option_env!("NUGGET_PROXY_SECRET");

/// Current desktop version, exposed to the proxy as X-Nugget-Version.
/// The backend's min_version gate reads this header and returns 426 for
/// builds below the floor.
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

type HmacSha256 = Hmac<Sha256>;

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

/// Whether this build talks to a backend on the same machine. Such a backend
/// needs no activation (see `isLocalMode` in services/backend/src/config.ts).
pub fn is_local() -> bool {
    base_url().is_some_and(|u| is_loopback_url(&u))
}

fn is_loopback_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| matches!(h, "localhost" | "127.0.0.1")))
        .unwrap_or(false)
}

/// Build the full proxy URL for a provider, e.g.
/// `http://localhost:8787/v1/proxy/anthropic`.
pub fn proxy_url(provider: &str) -> Result<String> {
    let base = base_url().context("backend URL disabled at build time")?;
    Ok(format!("{}/v1/proxy/{}", base, provider))
}

/// Construct an authenticated POST builder for the proxy. Sets the
/// canonical headers every call needs: install_id, current desktop
/// version (for the min-version gate), the keychain-stored auth token
/// as `Authorization: Bearer <token>` when present, and — when
/// `NUGGET_PROXY_SECRET` was baked at compile time — an HMAC envelope
/// (X-Nugget-Sig + X-Nugget-Ts). Caller is responsible for the body
/// and any route-specific headers (e.g. X-Nugget-Model for Gemini).
///
/// Use this everywhere instead of constructing URLs and headers by
/// hand — it's the single point that knows about the envelope, so a
/// future rotation of the signing scheme touches one function instead
/// of every call site.
pub fn proxy_post(
    client: &reqwest::Client,
    provider: &str,
    install_id: &str,
) -> Result<reqwest::RequestBuilder> {
    let url = proxy_url(provider)?;
    authed_request_internal(client.post(&url), install_id)
}

/// Build an authenticated request to an arbitrary backend path under
/// the install-bearer auth umbrella. `path` is appended to the
/// resolved base URL (e.g. `/v1/modes/compile`). Same envelope as
/// `proxy_post` — reuses the bearer token + X-Install-Id headers and
/// the HMAC envelope when `NUGGET_PROXY_SECRET` is compiled in.
///
/// Use for backend calls outside `/v1/proxy/*` (e.g. the modes CRUD,
/// share, subscribe, detach surfaces) so the envelope is built once
/// regardless of which route is hit.
pub fn authed_request(
    client: &reqwest::Client,
    method: reqwest::Method,
    path: &str,
    install_id: &str,
) -> Result<reqwest::RequestBuilder> {
    let base = base_url().context("backend URL disabled at build time")?;
    let url = format!("{}{}", base, path);
    authed_request_internal(client.request(method, &url), install_id)
}

/// Resolve the identity to present to the backend. Once activated, the
/// keychain token is authoritative: app-data can drift independently of
/// the keychain — a fresh distributable install regenerates
/// `settings.privacy.install_id` (see `store::settings`) while the
/// keychain auth token survives the reinstall — so we trust the token's
/// bound install_id over the caller-supplied one. The previous
/// `stored.install_id == caller_id` gate silently dropped the bearer on
/// any drift, which dumped the request onto the legacy install_allowlist
/// path with an unrecognized id and 403'd properly activated users.
///
/// Returns the install_id to send (in `x-install-id` and to sign) plus
/// the bearer token when one exists. Pre-activation dogfood builds (no
/// token) keep the caller-supplied id and send no bearer.
fn resolve_identity(fallback_install_id: &str) -> (String, Option<String>) {
    // A keychain token left over from another backend would be rejected here.
    if is_local() {
        return (fallback_install_id.to_string(), None);
    }
    match crate::store::auth_token::read() {
        Ok(Some(stored)) => (stored.install_id, Some(stored.token)),
        _ => (fallback_install_id.to_string(), None),
    }
}

/// Header-building shared by `proxy_post` and `authed_request` so the
/// HMAC + bearer + version logic lives in exactly one place.
fn authed_request_internal(
    builder: reqwest::RequestBuilder,
    install_id: &str,
) -> Result<reqwest::RequestBuilder> {
    let (install_id, bearer) = resolve_identity(install_id);
    let mut req = builder
        .header("x-install-id", &install_id)
        .header("x-nugget-version", APP_VERSION)
        .header("content-type", "application/json");

    if let Some(bearer) = &bearer {
        req = req.header("authorization", format!("Bearer {}", bearer));
    }

    if let Some(secret) = COMPILE_TIME_PROXY_SECRET.filter(|s| !s.is_empty()) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
            .to_string();
        // hmac::new_from_slice can't fail for sha256 with any key length;
        // we still bubble the error out instead of unwrap so a future
        // algo swap with stricter key requirements doesn't panic.
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| anyhow::anyhow!("hmac key invalid: {e}"))?;
        mac.update(install_id.as_bytes());
        mac.update(b".");
        mac.update(ts.as_bytes());
        let sig = hex::encode(mac.finalize().into_bytes());
        req = req.header("x-nugget-sig", sig).header("x-nugget-ts", ts);
    }

    Ok(req)
}

/// Build an unauthenticated GET request to an arbitrary backend path.
/// Used for the share-preview route which the backend leaves public so
/// recipients can inspect a shared mode before activating.
pub fn unauthed_url(path: &str) -> Result<String> {
    let base = base_url().context("backend URL disabled at build time")?;
    Ok(format!("{}{}", base, path))
}

/// Inspect an HTTP response status from a proxy or deepgram-key call
/// and, if it's a 401 indicating our Bearer token is no longer
/// trusted, proactively clear the OS keychain entry. The next call
/// to `get_activation_status` then returns false → the React-side
/// activation gate reappears on the next poll.
///
/// Returns true iff the keychain was cleared. Callers can use this
/// signal to short-circuit any retry logic (re-issuing the same
/// request without a token would fall to the legacy install_allowlist
/// path, which won't admit a revoked install either).
///
/// Centralised here so every proxy / deepgram caller (coach
/// providers, audit, deepgram-key fetch) shares the same behaviour
/// without each having to import the keychain module.
pub fn clear_auth_on_unauthorized(status: reqwest::StatusCode) -> bool {
    if status != reqwest::StatusCode::UNAUTHORIZED {
        return false;
    }
    // Dev builds compiled without NUGGET_PROXY_SECRET send proxy requests
    // unsigned. A backend that does enforce a secret (a public
    // deployment) will reject them with 401 invalid_signature even
    // when the bearer token is perfectly valid. Don't mistake that for a
    // bearer revocation — wiping the auth-token in this case just locks
    // the user out for no reason. Release builds always have the secret
    // baked in, so they keep the original behaviour.
    if COMPILE_TIME_PROXY_SECRET.is_none() {
        tracing::warn!(
            "proxy 401 received; build has no NUGGET_PROXY_SECRET (signature would be unsigned) — \
             leaving auth-token in place. Either set NUGGET_PROXY_SECRET for `pnpm dev` or point \
             NUGGET_TELEMETRY_URL at a local backend without a secret."
        );
        return false;
    }
    // Only clear if there *is* a token. Saves a needless keychain
    // write when the request was already on the legacy unauthenticated
    // path (e.g. dev build whose keychain entry was never written).
    match crate::store::auth_token::read() {
        Ok(Some(_)) => match crate::store::auth_token::clear() {
            Ok(()) => {
                tracing::warn!("proxy 401 received; cleared keychain auth token");
                true
            }
            Err(e) => {
                tracing::warn!("proxy 401 received but keychain clear failed: {e}");
                false
            }
        },
        _ => false,
    }
}

/// Redeem an activation code at `/v1/activate`. Returns the
/// install_id + auth_token; caller is responsible for storing them in
/// the OS keychain. The desktop's first-launch activation screen is
/// the only caller.
#[derive(Debug, Deserialize)]
struct ActivateResponse {
    install_id: String,
    auth_token: String,
}

pub async fn redeem_activation_code(email: &str, code: &str) -> Result<(String, String)> {
    let base = base_url().context("backend URL disabled")?;
    let url = format!("{}/v1/activate", base);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .context("build http client")?;
    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .json(&serde_json::json!({ "email": email, "code": code }))
        .send()
        .await
        .context("POST /v1/activate")?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("activate returned {}: {}", status, body);
    }
    let parsed: ActivateResponse = resp.json().await.context("parse /v1/activate body")?;
    Ok((parsed.install_id, parsed.auth_token))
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
    let resp = client
        .get(&url)
        .send()
        .await
        .context("fetch models/config")?;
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
    // Post-call classification (Pass 2 report routing): one small call per
    // report generation — haiku-class is plenty and keeps it cheap.
    m.insert(
        "classify".into(),
        SurfaceAssignment {
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
        },
    );
    // Practice-session counterpart brain: Haiku 4.5 confirmed over six
    // spoken dogfood sessions (Pass-0 S5); latency + COGS both favor it.
    m.insert(
        "practice".into(),
        SurfaceAssignment {
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
        },
    );
    m
}

// ── Min-version gate ───────────────────────────────────────────
//
// The backend's /v1/version/min returns the lowest desktop version it
// will serve. The desktop polls it on launch + on every 426 from the
// proxy and stores the result here. The frontend reads `is_stale()`
// to decide whether to surface the Update modal and refuse to start
// a session.

#[derive(Debug, Default)]
struct MinVersionState {
    floor: Option<String>,
    last_fetched: Option<Instant>,
}

#[derive(Default)]
pub struct MinVersionGate {
    state: RwLock<MinVersionState>,
}

const MIN_VERSION_TTL: Duration = Duration::from_secs(300);

impl MinVersionGate {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// True when the cached floor is set AND the running version is
    /// strictly below it. Returns false in the absence of a cached
    /// floor (fail-open: if we never reached the backend, don't lock
    /// the user out).
    pub fn is_stale(&self) -> bool {
        let state = self.state.read().unwrap();
        match state.floor.as_deref() {
            Some(floor) => semver_less(APP_VERSION, floor),
            None => false,
        }
    }

    /// The cached floor. None until the first refresh succeeds.
    pub fn current_floor(&self) -> Option<String> {
        self.state.read().unwrap().floor.clone()
    }

    pub fn current_version() -> &'static str {
        APP_VERSION
    }

    /// Refresh from /v1/version/min if the cached value is stale or
    /// absent. Returns the new floor (if any). Failures are logged
    /// and fall through to the cached value — a flaky backend doesn't
    /// strand the user.
    pub async fn refresh(&self) -> Option<String> {
        let needs_fetch = {
            let s = self.state.read().unwrap();
            s.last_fetched
                .map(|t| t.elapsed() >= MIN_VERSION_TTL)
                .unwrap_or(true)
        };
        if !needs_fetch {
            return self.current_floor();
        }
        match fetch_min_version().await {
            Ok(v) => {
                let mut s = self.state.write().unwrap();
                s.floor = Some(v.clone());
                s.last_fetched = Some(Instant::now());
                Some(v)
            }
            Err(e) => {
                tracing::warn!("min_version fetch failed: {e}");
                self.current_floor()
            }
        }
    }

    /// Force a refresh on the next call by clearing the cache. Called
    /// after a 426 response from the proxy so the desktop catches the
    /// new floor immediately instead of waiting for the TTL.
    pub fn invalidate(&self) {
        let mut s = self.state.write().unwrap();
        s.last_fetched = None;
    }
}

#[derive(Debug, Deserialize)]
struct MinVersionResponse {
    min: String,
}

async fn fetch_min_version() -> Result<String> {
    let base = base_url().context("backend URL disabled")?;
    let url = format!("{}/v1/version/min", base);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .context("build http client")?;
    let resp = client.get(&url).send().await.context("fetch version/min")?;
    if !resp.status().is_success() {
        anyhow::bail!("version/min returned {}", resp.status());
    }
    let body: MinVersionResponse = resp.json().await.context("parse version/min")?;
    Ok(body.min)
}

/// Semver precedence compare (semver.org §10-11) matching the backend's
/// `compareSemver` in min_version.service.ts. Returns true iff `a < b`.
///
/// The two implementations MUST stay in lockstep — the desktop decides
/// whether to show the update prompt, and the backend logs the same
/// comparison. Both previously compared the whole pre-release string
/// lexically, which ranked "beta.9" above "beta.20" ('9' > '2') and so
/// silently exempted single-digit betas from a two-digit floor.
fn semver_less(a: &str, b: &str) -> bool {
    semver_cmp(a, b) == std::cmp::Ordering::Less
}

fn semver_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    fn parse(s: &str) -> (Vec<u64>, Option<String>) {
        // §10: build metadata is ignored for precedence, and it is stripped
        // FIRST because it may itself contain '-' ("1.0.0+build-5").
        let s = s.split_once('+').map(|(h, _)| h).unwrap_or(s);
        let (head, pre) = match s.split_once('-') {
            Some((h, p)) => (h, Some(p.to_string())),
            None => (s, None),
        };
        let mut nums: Vec<u64> = head
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect();
        while nums.len() < 3 {
            nums.push(0);
        }
        (nums, pre)
    }

    let (an, ap) = parse(a);
    let (bn, bp) = parse(b);
    for i in 0..3 {
        let ord = an.get(i).unwrap_or(&0).cmp(bn.get(i).unwrap_or(&0));
        if ord != Ordering::Equal {
            return ord;
        }
    }
    // §11.3: a release outranks any pre-release of the same core version.
    match (ap, bp) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(ap), Some(bp)) => compare_prerelease(&ap, &bp),
    }
}

/// §11.4: compare dot-separated pre-release identifiers pairwise — numeric
/// ones numerically, alphanumeric ones by ASCII, numeric ranking below
/// alphanumeric; if all shared identifiers tie, the longer set wins.
fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        return match (ai.next(), bi.next()) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(xn), Ok(yn)) => xn.cmp(&yn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
                continue;
            }
        };
    }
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
    let (install_id, bearer) = resolve_identity(install_id);
    let mut req = client
        .get(&url)
        .header("x-install-id", &install_id)
        .header("x-nugget-version", APP_VERSION);
    // Prefer the keychain identity (see `resolve_identity`) so the bound
    // token's install_id, sent with the Bearer, can't drift from a
    // regenerated settings id. Pre-activation dogfood builds fall back to
    // the legacy install_allowlist path with no Bearer.
    if let Some(bearer) = &bearer {
        req = req.header("authorization", format!("Bearer {}", bearer));
    }
    let resp = req.send().await.context("fetch deepgram/key")?;
    if !resp.status().is_success() {
        clear_auth_on_unauthorized(resp.status());
        anyhow::bail!("deepgram/key returned {}", resp.status());
    }
    #[derive(Deserialize)]
    struct R {
        key: String,
    }
    let body: R = resp.json().await.context("parse deepgram/key")?;
    Ok(body.key)
}

/// Fetch a short-lived Deepgram grant token from the backend. Unlike the
/// (legacy) key fetch, nothing is cached — the token is minted per session
/// and only needs to be valid at the WS handshake (an open stream stays
/// connected past expiry). The long-lived Deepgram key stays on the backend;
/// the desktop only ever sees tokens. See docs/DECISIONS.md.
pub async fn fetch_deepgram_token(install_id: &str) -> Result<String> {
    let base = base_url().context("backend URL disabled")?;
    let url = format!("{}/v1/deepgram/token", base);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .context("build http client")?;
    let (install_id, bearer) = resolve_identity(install_id);
    let mut req = client
        .get(&url)
        .header("x-install-id", &install_id)
        .header("x-nugget-version", APP_VERSION);
    if let Some(bearer) = &bearer {
        req = req.header("authorization", format!("Bearer {}", bearer));
    }
    let resp = req.send().await.context("fetch deepgram/token")?;
    if !resp.status().is_success() {
        clear_auth_on_unauthorized(resp.status());
        anyhow::bail!("deepgram/token returned {}", resp.status());
    }
    #[derive(Deserialize)]
    struct R {
        access_token: String,
    }
    let body: R = resp.json().await.context("parse deepgram/token")?;
    Ok(body.access_token)
}

/// Mint a short-lived Speechmatics RT JWT from the backend
/// (`/v1/speechmatics/token`) — same auth/identity shape as
/// `fetch_deepgram_token`. The org key never reaches the desktop.
pub async fn fetch_speechmatics_token(install_id: &str) -> Result<String> {
    let base = base_url().context("backend URL disabled")?;
    let url = format!("{}/v1/speechmatics/token", base);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .context("build http client")?;
    let (install_id, bearer) = resolve_identity(install_id);
    let mut req = client
        .get(&url)
        .header("x-install-id", &install_id)
        .header("x-nugget-version", APP_VERSION);
    if let Some(bearer) = &bearer {
        req = req.header("authorization", format!("Bearer {}", bearer));
    }
    let resp = req.send().await.context("fetch speechmatics/token")?;
    if !resp.status().is_success() {
        clear_auth_on_unauthorized(resp.status());
        anyhow::bail!("speechmatics/token returned {}", resp.status());
    }
    #[derive(Deserialize)]
    struct R {
        key_value: String,
    }
    let body: R = resp.json().await.context("parse speechmatics/token")?;
    Ok(body.key_value)
}

#[cfg(test)]
mod tests {
    use super::{is_loopback_url, semver_less};

    #[test]
    fn only_this_machine_counts_as_local() {
        assert!(is_loopback_url("http://localhost:8787"));
        assert!(is_loopback_url("http://127.0.0.1:8787"));
        assert!(!is_loopback_url("https://nugget.example.com"));
        assert!(!is_loopback_url("https://localhost.example.com"));
        assert!(!is_loopback_url("http://192.168.1.5:8787"));
    }

    #[test]
    fn semver_less_handles_numeric_ordering() {
        assert!(semver_less("0.1.0", "0.2.0"));
        assert!(semver_less("0.1.0", "0.1.1"));
        assert!(!semver_less("0.2.0", "0.1.9"));
        assert!(!semver_less("1.0.0", "1.0.0"));
    }

    #[test]
    fn semver_less_handles_prerelease() {
        assert!(semver_less("1.0.0-rc.1", "1.0.0"));
        assert!(!semver_less("1.0.0", "1.0.0-rc.1"));
        assert!(semver_less("1.0.0-alpha", "1.0.0-beta"));
    }

    // Numeric pre-release identifiers compare NUMERICALLY (semver §11.4.1),
    // not as strings. A plain string compare put "beta.9" above "beta.20"
    // (because '9' > '2'), so a min_version floor of beta.20 silently failed
    // to gate every single-digit beta from 3 up.
    #[test]
    fn semver_less_compares_numeric_prerelease_identifiers_numerically() {
        assert!(semver_less("0.2.0-beta.9", "0.2.0-beta.20"));
        assert!(!semver_less("0.2.0-beta.20", "0.2.0-beta.9"));
        assert!(semver_less("0.2.0-beta.2", "0.2.0-beta.10"));
        assert!(semver_less("0.2.0-beta.3", "0.2.0-beta.20"));
        // The release-candidate sequence this will meet after beta.
        assert!(semver_less("1.0.0-rc.2", "1.0.0-rc.10"));
        assert!(!semver_less("1.0.0-rc.10", "1.0.0-rc.2"));
    }

    // Post-beta ordering: the 1.0.0 line must sort above every 0.x build,
    // and a stable release above its own release candidates.
    #[test]
    fn semver_less_handles_post_beta_releases() {
        assert!(semver_less("0.2.0-beta.20", "1.0.0"));
        assert!(semver_less("0.2.0-beta.20", "1.0.0-rc.1"));
        assert!(semver_less("1.0.0-rc.10", "1.0.0"));
        assert!(semver_less("1.0.0", "1.0.1"));
        assert!(semver_less("1.0.0", "1.1.0"));
        assert!(!semver_less("1.0.0", "0.9.9"));
    }

    // §11.4.2-4: numeric identifiers rank below alphanumeric ones, and a
    // longer identifier set outranks the prefix it extends.
    #[test]
    fn semver_less_handles_mixed_identifier_kinds() {
        assert!(semver_less("1.0.0-1", "1.0.0-alpha"));
        assert!(!semver_less("1.0.0-alpha", "1.0.0-1"));
        assert!(semver_less("1.0.0-alpha", "1.0.0-alpha.1"));
        assert!(!semver_less("1.0.0-alpha.1", "1.0.0-alpha"));
        assert!(semver_less("1.0.0-alpha.beta", "1.0.0-beta"));
    }

    // §10: build metadata is ignored for precedence. Without stripping it,
    // the numeric parse of "0+build" fell back to 0 and mis-ordered.
    #[test]
    fn semver_less_ignores_build_metadata() {
        assert!(!semver_less("1.0.0+build.1", "1.0.0+build.2"));
        assert!(!semver_less("1.0.0+build.2", "1.0.0+build.1"));
        assert!(semver_less("1.0.0+build.9", "1.0.1"));
        assert!(semver_less("1.0.0-rc.1+build.5", "1.0.0"));
    }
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

// ── Google Calendar integration ────────────────────────────────
//
// Backend-mediated: the desktop never holds the Google token. `start`
// returns the consent URL (the desktop opens it in the system browser),
// `status`/`events` read through the install-authed routes, and
// `disconnect` revokes + deletes server-side. Calendar event bodies are
// proxied through, never persisted on device.

/// One upcoming calendar event, minimal shape mirrored from the backend
/// (which filters to timed, non-declined events). Times are epoch ms.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub start_ts: i64,
    pub end_ts: i64,
    #[serde(default)]
    pub join_url: Option<String>,
    /// Human attendee emails (self + room resources already excluded
    /// backend-side). Ephemeral like the rest of the event — used to derive
    /// the counterpart's company domain for cross-call context.
    #[serde(default)]
    pub attendee_emails: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct GoogleStatus {
    pub connected: bool,
    #[serde(default)]
    pub email: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GoogleEvents {
    pub connected: bool,
    #[serde(default)]
    pub events: Vec<CalendarEvent>,
}

fn google_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .context("build http client")
}

/// Begin the OAuth flow: returns the Google consent URL to open in the
/// system browser. The backend binds a signed `state` to this install.
pub async fn google_calendar_start(install_id: &str) -> Result<String> {
    let client = google_client()?;
    let resp = authed_request(
        &client,
        reqwest::Method::POST,
        "/v1/integrations/google/start",
        install_id,
    )?
    .send()
    .await
    .context("POST google/start")?;
    if !resp.status().is_success() {
        clear_auth_on_unauthorized(resp.status());
        anyhow::bail!("google/start returned {}", resp.status());
    }
    #[derive(Deserialize)]
    struct R {
        auth_url: String,
    }
    let body: R = resp.json().await.context("parse google/start")?;
    Ok(body.auth_url)
}

pub async fn google_calendar_status(install_id: &str) -> Result<GoogleStatus> {
    let client = google_client()?;
    let resp = authed_request(
        &client,
        reqwest::Method::GET,
        "/v1/integrations/google/status",
        install_id,
    )?
    .send()
    .await
    .context("GET google/status")?;
    if !resp.status().is_success() {
        clear_auth_on_unauthorized(resp.status());
        anyhow::bail!("google/status returned {}", resp.status());
    }
    resp.json().await.context("parse google/status")
}

pub async fn google_calendar_events(install_id: &str, window_minutes: u32) -> Result<GoogleEvents> {
    let client = google_client()?;
    let path = format!(
        "/v1/integrations/google/events?window_minutes={}",
        window_minutes
    );
    let resp = authed_request(&client, reqwest::Method::GET, &path, install_id)?
        .send()
        .await
        .context("GET google/events")?;
    if !resp.status().is_success() {
        clear_auth_on_unauthorized(resp.status());
        anyhow::bail!("google/events returned {}", resp.status());
    }
    resp.json().await.context("parse google/events")
}

pub async fn google_calendar_disconnect(install_id: &str) -> Result<()> {
    let client = google_client()?;
    let resp = authed_request(
        &client,
        reqwest::Method::POST,
        "/v1/integrations/google/disconnect",
        install_id,
    )?
    .send()
    .await
    .context("POST google/disconnect")?;
    if !resp.status().is_success() {
        clear_auth_on_unauthorized(resp.status());
        anyhow::bail!("google/disconnect returned {}", resp.status());
    }
    Ok(())
}

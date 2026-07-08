//! Nugget-backend access for the eval harness: the installed app's
//! credentials (Windows Credential Manager), the saved-modes fetch
//! (`--fetch-modes`), and Study 2's generated-mode compile.
//!
//! The auth token stays in-process: it is read from the OS keychain,
//! sent only as a request header, and is never logged, printed, or
//! written to any file (`Creds` deliberately derives no Debug/Display
//! and keeps the token field private).

use anyhow::{Context, Result};
use serde::Deserialize;

use nugget_lib::coach::custom_mode::{CompiledMode, CustomMode};

/// Mirrors the RELEASE-build entry in `store/auth_token.rs` — the
/// installed prod app wrote it there. (The debug-build dev-secrets file
/// is deliberately NOT consulted: the harness evaluates against the
/// installed app's identity.)
const KEYRING_SERVICE: &str = "com.nugget.app";
const KEYRING_USER: &str = "auth-token";

pub struct Creds {
    pub install_id: String,
    token: String,
}

impl Creds {
    /// Attach the auth headers. The only place the token is ever read.
    fn apply(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req.header("x-install-id", &self.install_id)
            .header("authorization", format!("Bearer {}", self.token))
            .header("x-nugget-version", env!("CARGO_PKG_VERSION"))
            .header("content-type", "application/json")
    }
}

pub fn base_url() -> String {
    match std::env::var("NUGGET_EVAL_BACKEND_URL") {
        Ok(s) if !s.trim().is_empty() => s.trim().trim_end_matches('/').to_string(),
        _ => "https://api.nugget.rocks".to_string(),
    }
}

/// Same blob format as `store/auth_token.rs::parse_combined`:
/// `install_id|token`.
pub fn load_creds() -> Result<Creds> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .context("open keyring entry com.nugget.app/auth-token")?;
    let combined = entry.get_password().context(
        "read the installed app's auth token from the OS credential store \
         (service com.nugget.app, user auth-token). Is the released Nugget \
         app installed and activated on this machine?",
    )?;
    match combined.split_once('|') {
        Some((install_id, token)) if !install_id.is_empty() && !token.is_empty() => Ok(Creds {
            install_id: install_id.to_string(),
            token: token.to_string(),
        }),
        _ => anyhow::bail!("keyring auth-token entry is not in install_id|token format"),
    }
}

fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        // Compile is a one-shot Opus call — mirror the desktop's 90s budget.
        .timeout(std::time::Duration::from_secs(90))
        .build()
        .context("build http client")
}

/// GET /v1/modes — the user's saved modes as stored on the backend.
/// Each element of `modes` is the CustomMode payload spread inline with
/// the row's id/slug/label/version stitched over it (see the backend's
/// `modeBody`), so it deserializes straight into `CustomMode`; rows that
/// don't parse (e.g. degraded subscriptions with partial payloads) are
/// skipped with a warning rather than failing the fetch.
pub async fn fetch_custom_modes(creds: &Creds) -> Result<Vec<CustomMode>> {
    let client = http_client()?;
    let url = format!("{}/v1/modes", base_url());
    let resp = creds
        .apply(client.get(&url))
        .send()
        .await
        .context("GET /v1/modes")?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("GET /v1/modes returned {status}: {body}");
    }
    #[derive(Deserialize)]
    struct R {
        modes: Vec<serde_json::Value>,
    }
    let body: R = resp.json().await.context("parse /v1/modes response")?;
    let mut out = Vec::new();
    for value in body.modes {
        let id = value
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("?")
            .to_string();
        match serde_json::from_value::<CustomMode>(value) {
            Ok(m) => out.push(m),
            Err(e) => eprintln!("warning: skipping backend mode {id}: doesn't parse as CustomMode ({e})"),
        }
    }
    Ok(out)
}

/// POST /v1/modes/compile — same body shape as the desktop's
/// `compile_mode_via_backend`. No retry: the route is rate-limited to
/// 5/min and Study 2 caches compile results per session.
pub async fn compile_mode(
    creds: &Creds,
    description: &str,
    persona: &str,
) -> Result<CompiledMode> {
    let client = http_client()?;
    let url = format!("{}/v1/modes/compile", base_url());
    let body = serde_json::json!({
        "description": description,
        "ingested_url_summaries": [],
        "persona": persona,
    });
    let resp = creds
        .apply(client.post(&url))
        .json(&body)
        .send()
        .await
        .context("POST /v1/modes/compile")?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("compile returned {status}: {text}");
    }
    #[derive(Deserialize)]
    struct R {
        compiled: CompiledMode,
    }
    let parsed: R = resp.json().await.context("parse compile response")?;
    Ok(parsed.compiled)
}

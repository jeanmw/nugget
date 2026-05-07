//! OS-keychain-backed storage for the per-install auth token.
//!
//! The token is issued by `/v1/activate` (one-time activation code →
//! 32-byte hex token) and signs every subsequent proxy / deepgram-key
//! request via `Authorization: Bearer <token>`. Storing it in the OS
//! keychain (rather than tauri-plugin-store, which is a plaintext
//! file in the app data dir) is the difference that makes per-tester
//! gating actually gate: copying the app data folder doesn't carry
//! the token, so the binary is unusable to anyone the admin hasn't
//! activated.
//!
//! We accept the macOS-keychain-ACL-breaks-on-debug-recompile pain
//! flagged in `docs/DECISIONS.md` for *this* secret because the
//! alternative (file-based storage) defeats the whole point. In dev
//! you can re-activate quickly; in release it's stable.
//!
//! Service / user pair:
//!   service = "com.nugget.app", user = "auth-token"

use anyhow::{Context, Result};
use keyring::Entry;

const KEYRING_SERVICE: &str = "com.nugget.app";
const KEYRING_USER: &str = "auth-token";

pub struct StoredAuthToken {
    pub install_id: String,
    pub token: String,
}

#[cfg(debug_assertions)]
fn dev_token_path() -> std::path::PathBuf {
    super::dev_secrets_dir().join("auth-token")
}

/// Read the stored token + install_id, or `None` if no entry exists
/// yet (fresh install pre-activation, or after `clear()`).
#[cfg(not(debug_assertions))]
pub fn read() -> Result<Option<StoredAuthToken>> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_USER).context("auth_token keyring entry")?;
    match entry.get_password() {
        Ok(s) => Ok(parse_combined(&s)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(anyhow::Error::from(e).context("reading auth_token keyring entry")),
    }
}

#[cfg(debug_assertions)]
pub fn read() -> Result<Option<StoredAuthToken>> {
    let path = dev_token_path();
    if path.exists() {
        let contents = std::fs::read_to_string(&path)
            .with_context(|| format!("read dev auth token at {}", path.display()))?;
        return Ok(parse_combined(contents.trim()));
    }
    // First debug read on a machine that activated under the release path:
    // migrate the keychain entry into the dev file so subsequent reads
    // bypass the keychain. Costs at most one keychain prompt; after that
    // the file is the source of truth and recompiles don't re-prompt.
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_USER).context("auth_token keyring entry")?;
    match entry.get_password() {
        Ok(combined) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            std::fs::write(&path, combined.as_bytes()).ok();
            Ok(parse_combined(&combined))
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(anyhow::Error::from(e).context("reading auth_token keyring entry")),
    }
}

fn parse_combined(s: &str) -> Option<StoredAuthToken> {
    match s.split_once('|') {
        Some((install_id, token)) if !install_id.is_empty() && !token.is_empty() => {
            Some(StoredAuthToken {
                install_id: install_id.to_string(),
                token: token.to_string(),
            })
        }
        _ => None,
    }
}

/// Persist a token + install_id. Replaces any prior value.
#[cfg(not(debug_assertions))]
pub fn write(install_id: &str, token: &str) -> Result<()> {
    if install_id.is_empty() || token.is_empty() {
        return Err(anyhow::anyhow!("auth_token write: empty value"));
    }
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_USER).context("auth_token keyring entry")?;
    let combined = format!("{install_id}|{token}");
    entry
        .set_password(&combined)
        .context("storing auth_token in keyring")?;
    Ok(())
}

#[cfg(debug_assertions)]
pub fn write(install_id: &str, token: &str) -> Result<()> {
    if install_id.is_empty() || token.is_empty() {
        return Err(anyhow::anyhow!("auth_token write: empty value"));
    }
    let path = dev_token_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("create dev secrets dir")?;
    }
    let combined = format!("{install_id}|{token}");
    std::fs::write(&path, combined)
        .with_context(|| format!("write dev auth token at {}", path.display()))?;
    Ok(())
}

/// Forget the stored token. Used after a 401 from the proxy so the
/// next launch surfaces the activation screen again.
#[cfg(not(debug_assertions))]
pub fn clear() -> Result<()> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_USER).context("auth_token keyring entry")?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(anyhow::Error::from(e).context("clearing auth_token keyring entry")),
    }
}

#[cfg(debug_assertions)]
pub fn clear() -> Result<()> {
    let path = dev_token_path();
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::Error::from(e).context("removing dev auth token file")),
    }
}

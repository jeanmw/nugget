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

/// Read the stored token + install_id, or `None` if no entry exists
/// yet (fresh install pre-activation, or after `clear()`).
pub fn read() -> Result<Option<StoredAuthToken>> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_USER).context("auth_token keyring entry")?;
    match entry.get_password() {
        Ok(s) => match s.split_once('|') {
            Some((install_id, token)) if !install_id.is_empty() && !token.is_empty() => {
                Ok(Some(StoredAuthToken {
                    install_id: install_id.to_string(),
                    token: token.to_string(),
                }))
            }
            _ => Ok(None),
        },
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(anyhow::Error::from(e).context("reading auth_token keyring entry")),
    }
}

/// Persist a token + install_id. Replaces any prior value.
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

/// Forget the stored token. Used after a 401 from the proxy so the
/// next launch surfaces the activation screen again.
pub fn clear() -> Result<()> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_USER).context("auth_token keyring entry")?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(anyhow::Error::from(e).context("clearing auth_token keyring entry")),
    }
}

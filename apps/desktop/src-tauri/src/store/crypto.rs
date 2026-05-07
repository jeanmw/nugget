use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{AeadCore, Aes256Gcm, Key, Nonce};
use anyhow::{anyhow, Context, Result};
#[cfg(not(debug_assertions))]
use keyring::Entry;

#[cfg(not(debug_assertions))]
const KEYRING_SERVICE: &str = "com.nugget.app";
#[cfg(not(debug_assertions))]
const KEYRING_USER: &str = "db-encryption-key";

pub struct Encrypted {
    pub ciphertext: Vec<u8>,
    pub nonce: Vec<u8>,
}

#[cfg(not(debug_assertions))]
fn load_or_create_key() -> Result<[u8; 32]> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .context("creating keyring entry")?;

    match entry.get_password() {
        Ok(encoded) => {
            let bytes = hex_decode(&encoded)?;
            if bytes.len() != 32 {
                return Err(anyhow!("keyring key has wrong length"));
            }
            let mut out = [0u8; 32];
            out.copy_from_slice(&bytes);
            Ok(out)
        }
        Err(keyring::Error::NoEntry) => {
            let key = Aes256Gcm::generate_key(&mut OsRng);
            let encoded = hex_encode(&key);
            entry
                .set_password(&encoded)
                .context("storing new key in keyring")?;
            let mut out = [0u8; 32];
            out.copy_from_slice(&key);
            Ok(out)
        }
        Err(e) => Err(anyhow::Error::from(e).context("reading keyring entry")),
    }
}

// Debug builds keep the master key on disk in the app-data dir to avoid
// macOS Keychain ACL prompts on every recompile (the binary signature
// changes each build, invalidating the ACL grant). Release builds use
// the keychain — see DECISIONS.md for the threat-model split.
#[cfg(debug_assertions)]
fn load_or_create_key() -> Result<[u8; 32]> {
    let path = super::dev_secrets_dir().join("db-master-key");
    if path.exists() {
        let bytes = std::fs::read(&path)
            .with_context(|| format!("read dev master key at {}", path.display()))?;
        if bytes.len() != 32 {
            return Err(anyhow!("dev master key has wrong length"));
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        return Ok(out);
    }
    let key = Aes256Gcm::generate_key(&mut OsRng);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("create dev secrets dir")?;
    }
    std::fs::write(&path, key.as_slice())
        .with_context(|| format!("write dev master key at {}", path.display()))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&key);
    Ok(out)
}

pub fn encrypt(plaintext: &[u8]) -> Result<Encrypted> {
    let key_bytes = load_or_create_key()?;
    let key = Key::<Aes256Gcm>::from_slice(&key_bytes);
    let cipher = Aes256Gcm::new(key);
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .map_err(|e| anyhow!("encrypt failed: {e}"))?;
    Ok(Encrypted {
        ciphertext,
        nonce: nonce.to_vec(),
    })
}

pub fn decrypt(ciphertext: &[u8], nonce: &[u8]) -> Result<Vec<u8>> {
    let key_bytes = load_or_create_key()?;
    let key = Key::<Aes256Gcm>::from_slice(&key_bytes);
    let cipher = Aes256Gcm::new(key);
    let nonce = Nonce::from_slice(nonce);
    cipher
        .decrypt(nonce, ciphertext)
        .map_err(|e| anyhow!("decrypt failed: {e}"))
}

#[cfg(not(debug_assertions))]
fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

#[cfg(not(debug_assertions))]
fn hex_decode(s: &str) -> Result<Vec<u8>> {
    if s.len() % 2 != 0 {
        return Err(anyhow!("hex string has odd length"));
    }
    (0..s.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| anyhow!("hex decode: {e}"))
        })
        .collect()
}

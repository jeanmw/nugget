//! Shared spike plumbing: Deepgram token resolution, WAV writing, and a
//! naive linear resampler for playback.

use std::time::Duration;

use anyhow::{bail, Context, Result};

/// Well-known install id for spike runs. Not a secret — an arbitrary UUID
/// committed on purpose so every dev environment allowlists ONE stable row
/// once (`PUT /admin/installs/<id>` on the local backend) instead of
/// chasing a fresh random id per run. A random default here cost a debug
/// cycle: the backend 403s unknown ids whenever the allowlist is non-empty.
pub const SPIKE_INSTALL_ID: &str = "d0d6f00d-5e1f-4a11-8a55-9a9e00000001";

/// Where a Deepgram access token comes from. Priority: pre-minted token >
/// backend mint > DEEPGRAM_API_KEY direct grant.
pub struct TokenSource {
    pub token: Option<String>,
    pub backend: Option<String>,
    pub install_id: Option<String>,
}

impl TokenSource {
    pub async fn resolve(&self) -> Result<(String, String)> {
        if let Some(t) = &self.token {
            return Ok((t.clone(), "--token (pre-minted)".into()));
        }
        if let Some(base) = &self.backend {
            let install_id = self
                .install_id
                .clone()
                .unwrap_or_else(|| SPIKE_INSTALL_ID.to_string());
            let url = format!("{}/v1/deepgram/token", base.trim_end_matches('/'));
            println!("minting deepgram token: GET {url} as install {install_id}");
            let resp = reqwest::Client::new()
                .get(&url)
                .header("x-install-id", &install_id)
                .header("x-nugget-version", env!("CARGO_PKG_VERSION"))
                .timeout(Duration::from_secs(8))
                .send()
                .await
                .with_context(|| format!("GET {url}"))?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::FORBIDDEN {
                    bail!(
                        "backend token mint returned {status} for install {install_id}: {body}\n\
                         → that id isn't on this backend's install_allowlist. Allowlist it once:\n\
                           curl -X PUT {base}/admin/installs/{install_id} \\\n\
                             -H \"Authorization: Bearer $ADMIN_TOKEN\" -H \"content-type: application/json\" \\\n\
                             -d '{{\"install_id\":\"{install_id}\",\"note\":\"nugget-spike dev harness\"}}'",
                        base = base.trim_end_matches('/'),
                    );
                }
                bail!("backend token mint returned {status} for install {install_id}: {body}");
            }
            #[derive(serde::Deserialize)]
            struct R {
                access_token: String,
            }
            let body: R = resp.json().await.context("parse /v1/deepgram/token")?;
            return Ok((
                body.access_token,
                format!("backend {base} (install {install_id})"),
            ));
        }
        if let Ok(key) = std::env::var("DEEPGRAM_API_KEY") {
            let resp = reqwest::Client::new()
                .post("https://api.deepgram.com/v1/auth/grant")
                .header("authorization", format!("Token {key}"))
                .header("content-type", "application/json")
                .body(r#"{"ttl_seconds":60}"#)
                .timeout(Duration::from_secs(8))
                .send()
                .await
                .context("POST /v1/auth/grant")?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                bail!("auth/grant returned {status} (key must be Member+): {body}");
            }
            #[derive(serde::Deserialize)]
            struct R {
                access_token: String,
            }
            let body: R = resp.json().await.context("parse auth/grant")?;
            return Ok((body.access_token, "DEEPGRAM_API_KEY → /v1/auth/grant".into()));
        }
        bail!("no auth source: pass --token or --backend, or set DEEPGRAM_API_KEY")
    }
}

/// Minimal 16-bit mono PCM WAV writer — just enough to listen to a result.
pub fn write_wav(path: &str, pcm: &[u8], sample_rate: u32) -> Result<()> {
    let data_len = pcm.len() as u32;
    let byte_rate = sample_rate * 2;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    std::fs::write(path, wav).with_context(|| format!("write {path}"))?;
    Ok(())
}

/// Naive linear resampler (the repo's file_source.rs approach) — fine for
/// spike playback quality.
pub fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from_rate as f64 / to_rate as f64;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let a = input[idx.min(input.len() - 1)];
        let b = input[(idx + 1).min(input.len() - 1)];
        out.push(a + (b - a) * frac);
    }
    out
}

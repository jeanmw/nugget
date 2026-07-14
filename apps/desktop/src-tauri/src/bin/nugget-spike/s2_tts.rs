//! S2 — Deepgram grant-token scope + Aura-2 TTS probe.
//!
//! The Practice Mode plan wants TTS to ride the existing token-based auth
//! (backend mints a short-lived grant token; desktop connects to Deepgram
//! directly — no key on device, no audio through Fly). That only works if
//! a grant token minted for the account also authenticates `/v1/speak`.
//! This spike proves or refutes it empirically and measures TTFB, which is
//! a line item in the practice latency budget.

use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::{self, http::Request, Message};

const DEFAULT_VOICE: &str = "aura-2-thalia-en";
const DEFAULT_TEXT: &str =
    "Interesting. Walk me through how you actually landed your last three customers.";
const SAMPLE_RATE: u32 = 16_000;

struct Opts {
    token: Option<String>,
    backend: Option<String>,
    install_id: Option<String>,
    voice: String,
    text: String,
    out: String,
    listen_probe: bool,
    rest_probe: bool,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut o = Opts {
        token: None,
        backend: None,
        install_id: None,
        voice: DEFAULT_VOICE.to_string(),
        text: DEFAULT_TEXT.to_string(),
        out: "s2-tts.wav".to_string(),
        listen_probe: false,
        rest_probe: false,
    };
    let mut i = 0;
    while i < args.len() {
        let take = |i: &mut usize| -> Result<String> {
            *i += 1;
            args.get(*i)
                .cloned()
                .with_context(|| format!("{} needs a value", args[*i - 1]))
        };
        match args[i].as_str() {
            "--token" => o.token = Some(take(&mut i)?),
            "--backend" => o.backend = Some(take(&mut i)?),
            "--install-id" => o.install_id = Some(take(&mut i)?),
            "--voice" => o.voice = take(&mut i)?,
            "--text" => o.text = take(&mut i)?,
            "--out" => o.out = take(&mut i)?,
            "--listen-probe" => o.listen_probe = true,
            "--rest-probe" => o.rest_probe = true,
            other => bail!("unknown flag: {other}"),
        }
        i += 1;
    }
    Ok(o)
}

pub async fn run(args: &[String]) -> Result<()> {
    let opts = parse(args)?;

    let (token, source) = resolve_token(&opts).await?;
    println!("token source: {source}");

    if opts.listen_probe {
        probe_listen(&token).await;
    }

    let ws = probe_speak_ws(&token, &opts).await;
    if opts.rest_probe {
        probe_speak_rest(&token, &opts).await;
    }

    match ws {
        Ok(report) => {
            println!("\nS2 VERDICT: grant token AUTHENTICATES /v1/speak (WS)");
            println!(
                "  connect {} ms · first audio {} ms after Flush · {} bytes ≈ {:.2}s audio",
                report.connect_ms,
                report.ttfb_ms,
                report.audio_bytes,
                report.audio_bytes as f64 / 2.0 / SAMPLE_RATE as f64,
            );
            println!("  wrote {} — listen to judge Aura-2 quality", opts.out);
            Ok(())
        }
        Err(e) => {
            println!("\nS2 VERDICT: /v1/speak WS FAILED with this token: {e:#}");
            println!("  (if --listen-probe succeeded, the token is valid but not scoped");
            println!("   for TTS → fall back to the proxy-upstream plan: add a");
            println!("   deepgram-tts entry to UPSTREAMS in services/backend proxy.ts)");
            std::process::exit(1);
        }
    }
}

/// Resolve an access token from the configured source (see HELP priority).
async fn resolve_token(opts: &Opts) -> Result<(String, String)> {
    if let Some(t) = &opts.token {
        return Ok((t.clone(), "--token (pre-minted)".into()));
    }
    if let Some(base) = &opts.backend {
        let install_id = opts
            .install_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let url = format!("{}/v1/deepgram/token", base.trim_end_matches('/'));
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
            bail!("backend token mint returned {status}: {body}");
        }
        #[derive(serde::Deserialize)]
        struct R {
            access_token: String,
        }
        let body: R = resp.json().await.context("parse /v1/deepgram/token")?;
        return Ok((body.access_token, format!("backend {base} (install {install_id})")));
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

struct WsReport {
    connect_ms: u128,
    ttfb_ms: u128,
    audio_bytes: usize,
}

/// The core probe: connect to the Aura-2 speak WebSocket with Bearer auth
/// (the exact scheme the STT stream uses), synthesize one sentence, time
/// the first binary frame, and save the PCM as a WAV.
async fn probe_speak_ws(token: &str, opts: &Opts) -> Result<WsReport> {
    let url = format!(
        "wss://api.deepgram.com/v1/speak?model={}&encoding=linear16&sample_rate={}",
        opts.voice, SAMPLE_RATE
    );
    let request = Request::builder()
        .uri(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header(
            "Sec-WebSocket-Key",
            tungstenite::handshake::client::generate_key(),
        )
        .header("Sec-WebSocket-Version", "13")
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Host", "api.deepgram.com")
        .body(())
        .context("build speak WS request")?;

    let t0 = Instant::now();
    let (ws, response) = tokio_tungstenite::connect_async(request)
        .await
        .context("speak WS handshake")?;
    let connect_ms = t0.elapsed().as_millis();
    println!("speak WS handshake: {} ({connect_ms} ms)", response.status());

    let (mut sink, mut source) = ws.split();
    sink.send(Message::Text(
        serde_json::json!({ "type": "Speak", "text": opts.text }).to_string(),
    ))
    .await
    .context("send Speak")?;
    let t_flush = Instant::now();
    sink.send(Message::Text(r#"{"type":"Flush"}"#.to_string()))
        .await
        .context("send Flush")?;

    let mut pcm: Vec<u8> = Vec::new();
    let mut ttfb_ms: Option<u128> = None;
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), source.next())
            .await
            .context("timed out waiting for speak frames")?;
        match frame {
            Some(Ok(Message::Binary(bytes))) => {
                if ttfb_ms.is_none() {
                    ttfb_ms = Some(t_flush.elapsed().as_millis());
                }
                pcm.extend_from_slice(&bytes);
            }
            Some(Ok(Message::Text(text))) => {
                println!("speak WS event: {text}");
                // Flushed = the full utterance's audio has been delivered.
                if text.contains("\"Flushed\"") {
                    break;
                }
            }
            Some(Ok(Message::Close(frame))) => {
                println!("speak WS closed by server: {frame:?}");
                break;
            }
            Some(Ok(_)) => {}
            Some(Err(e)) => bail!("speak WS error: {e}"),
            None => break,
        }
    }
    let _ = sink.send(Message::Text(r#"{"type":"Close"}"#.to_string())).await;

    if pcm.is_empty() {
        bail!("no audio frames received");
    }
    write_wav(&opts.out, &pcm)?;
    Ok(WsReport {
        connect_ms,
        ttfb_ms: ttfb_ms.unwrap_or_default(),
        audio_bytes: pcm.len(),
    })
}

/// Control probe: the same token against /v1/listen (known-supported by
/// grant tokens). Separates "token invalid/expired" from "valid but not
/// scoped for speak".
async fn probe_listen(token: &str) {
    let url = "wss://api.deepgram.com/v1/listen?model=nova-3&encoding=linear16&sample_rate=16000&channels=1&mip_opt_out=true";
    let request = Request::builder()
        .uri(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("dg-retention", "none")
        .header(
            "Sec-WebSocket-Key",
            tungstenite::handshake::client::generate_key(),
        )
        .header("Sec-WebSocket-Version", "13")
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Host", "api.deepgram.com")
        .body(())
        .expect("build listen WS request");
    match tokio_tungstenite::connect_async(request).await {
        Ok((ws, resp)) => {
            println!("listen control probe: OK ({})", resp.status());
            drop(ws);
        }
        Err(e) => println!("listen control probe: FAILED ({e})"),
    }
}

/// Optional REST probe — relevant if the WS path fails but REST is scoped
/// differently, and as a latency comparison point.
async fn probe_speak_rest(token: &str, opts: &Opts) {
    let url = format!(
        "https://api.deepgram.com/v1/speak?model={}&encoding=linear16&sample_rate={}",
        opts.voice, SAMPLE_RATE
    );
    let t0 = Instant::now();
    let resp = reqwest::Client::new()
        .post(&url)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(serde_json::json!({ "text": opts.text }).to_string())
        .timeout(Duration::from_secs(15))
        .send()
        .await;
    match resp {
        Ok(r) => {
            let status = r.status();
            let headers_ms = t0.elapsed().as_millis();
            let bytes = r.bytes().await.map(|b| b.len()).unwrap_or(0);
            println!(
                "REST speak probe: {status} · headers {headers_ms} ms · {bytes} bytes total ({} ms)",
                t0.elapsed().as_millis()
            );
        }
        Err(e) => println!("REST speak probe: FAILED ({e})"),
    }
}

/// Minimal 16-bit mono PCM WAV writer — just enough to listen to the result.
fn write_wav(path: &str, pcm: &[u8]) -> Result<()> {
    let data_len = pcm.len() as u32;
    let byte_rate = SAMPLE_RATE * 2;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    std::fs::write(path, wav).with_context(|| format!("write {path}"))?;
    Ok(())
}

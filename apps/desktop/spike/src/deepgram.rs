use anyhow::{Context, Result};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use crate::audio::f32_to_s16le;
use crate::report::Word;
use crate::Pace;

const CHUNK_SAMPLES: usize = 1600;

pub struct DgConfig {
    pub api_key: String,
    pub model: String,
    /// Optional `diarize_model` param (e.g. "latest") — unverified in the
    /// research doc, so only sent when explicitly requested.
    pub diarize_model: Option<String>,
}

/// Baseline control: mono + `diarize=true`, raw speaker ints preserved as
/// "S{n}" labels. Mirrors the production privacy posture (`dg-retention:
/// none` header + `mip_opt_out=true` param) so spike traffic is treated the
/// same as app traffic.
pub async fn run_mono(cfg: &DgConfig, samples: &[f32], pace: Pace) -> Result<(Vec<Word>, f64)> {
    let mut url = format!(
        "wss://api.deepgram.com/v1/listen?model={}&diarize=true&punctuate=true\
         &interim_results=false&encoding=linear16&sample_rate=16000&channels=1\
         &mip_opt_out=true",
        cfg.model
    );
    if let Some(dm) = &cfg.diarize_model {
        url.push_str(&format!("&diarize_model={dm}"));
    }

    let mut request = url
        .as_str()
        .into_client_request()
        .context("bad Deepgram URL")?;
    let headers = request.headers_mut();
    headers.insert(
        "Authorization",
        format!("Token {}", cfg.api_key)
            .parse()
            .context("bad API key header")?,
    );
    headers.insert("dg-retention", "none".parse().unwrap());

    let (ws, _) = tokio_tungstenite::connect_async(request)
        .await
        .context("failed to connect to Deepgram (check DEEPGRAM_API_KEY)")?;
    let (mut sink, mut source) = ws.split();

    let wall_start = Instant::now();

    let reader = tokio::spawn(async move {
        let mut words: Vec<Word> = Vec::new();
        while let Some(msg) = source.next().await {
            let msg = msg?;
            let Message::Text(txt) = msg else { continue };
            let v: Value = serde_json::from_str(&txt)?;
            match v["type"].as_str() {
                Some("Results") => {
                    if !v["is_final"].as_bool().unwrap_or(false) {
                        continue;
                    }
                    let elapsed = wall_start.elapsed().as_secs_f64();
                    for w in v["channel"]["alternatives"][0]["words"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        let text = w["punctuated_word"]
                            .as_str()
                            .or_else(|| w["word"].as_str())
                            .unwrap_or_default()
                            .to_string();
                        let t_start = w["start"].as_f64().unwrap_or(0.0);
                        let t_end = w["end"].as_f64().unwrap_or(t_start);
                        let speaker = w["speaker"]
                            .as_u64()
                            .map(|s| format!("S{}", s + 1))
                            .unwrap_or_else(|| "UU".into());
                        words.push(Word {
                            speaker,
                            text,
                            is_punctuation: false,
                            t_start,
                            t_end,
                            latency_s: Some(elapsed - t_end),
                        });
                    }
                }
                Some("Metadata") => break,
                _ => {}
            }
        }
        Ok::<_, anyhow::Error>(words)
    });

    // Deepgram closes the socket when audio runs too far ahead of realtime
    // for a sustained stretch (a 35-min file died unthrottled AND at 5x, both
    // ~mid-stream with 'broken pipe'; short clips survive a full firehose).
    // 2x sustained is the rate it reliably tolerates; Speechmatics buffers
    // unpaced input fine.
    let tick_ms = match pace {
        Pace::Realtime => 100,
        Pace::Fast => 50,
    };
    let mut interval = tokio::time::interval(Duration::from_millis(tick_ms));
    for chunk in samples.chunks(CHUNK_SAMPLES) {
        interval.tick().await;
        sink.send(Message::Binary(f32_to_s16le(chunk)))
            .await
            .context("Deepgram dropped the connection mid-stream")?;
    }
    sink.send(Message::Text(json!({"type": "CloseStream"}).to_string()))
        .await?;

    let words = reader.await??;
    Ok((words, wall_start.elapsed().as_secs_f64()))
}

use anyhow::{bail, Context, Result};
use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use crate::audio::f32_to_s16le;
use crate::report::Word;
use crate::Pace;

const DEFAULT_URL: &str = "wss://eu2.rt.speechmatics.com/v2";
/// 100 ms of 16 kHz mono s16le — matches the app's forwarder cadence.
const CHUNK_SAMPLES: usize = 1600;

pub struct SmConfig {
    pub api_key: String,
    pub operating_point: String,
    pub max_speakers: Option<u32>,
    /// Transcript buffering ceiling in seconds. Speechmatics' server default
    /// (~4s) dominates measured final latency; production would tune this down.
    pub max_delay: Option<f64>,
}

/// Mono mixed stream, `diarization: "speaker"`. Audio goes as raw binary
/// frames (implicit AddAudio); speaker labels come back as S1/S2/… per word.
pub async fn run_mono(cfg: &SmConfig, samples: &[f32], pace: Pace) -> Result<(Vec<Word>, f64)> {
    let start_msg = json!({
        "message": "StartRecognition",
        "audio_format": {
            "type": "raw",
            "encoding": "pcm_s16le",
            "sample_rate": crate::audio::TARGET_SAMPLE_RATE,
        },
        "transcription_config": {
            "language": "en",
            "operating_point": cfg.operating_point,
            "diarization": "speaker",
            "enable_partials": false,
            "speaker_diarization_config": speaker_dz_config(cfg),
        },
    });
    let start_msg = with_max_delay(start_msg, cfg);
    run_session(cfg, start_msg, &[samples.to_vec()], &[], pace).await
}

/// Two channels sent separately, `diarization: "channel_and_speaker"`:
/// channel "mic" is YOU by construction, channel "system" gets diarized into
/// S1/S2/…. Audio must be base64-in-JSON `AddChannelAudio` (the protocol has
/// no binary path for multichannel).
pub async fn run_channels(
    cfg: &SmConfig,
    mic: &[f32],
    system: &[f32],
    pace: Pace,
) -> Result<(Vec<Word>, f64)> {
    let start_msg = json!({
        "message": "StartRecognition",
        "audio_format": {
            "type": "raw",
            "encoding": "pcm_s16le",
            "sample_rate": crate::audio::TARGET_SAMPLE_RATE,
        },
        "transcription_config": {
            "language": "en",
            "operating_point": cfg.operating_point,
            "diarization": "channel_and_speaker",
            "channel_diarization_labels": ["mic", "system"],
            "enable_partials": false,
            "speaker_diarization_config": speaker_dz_config(cfg),
        },
    });
    let start_msg = with_max_delay(start_msg, cfg);
    run_session(
        cfg,
        start_msg,
        &[],
        &[("mic", mic.to_vec()), ("system", system.to_vec())],
        pace,
    )
    .await
}

fn with_max_delay(mut start_msg: Value, cfg: &SmConfig) -> Value {
    if let Some(d) = cfg.max_delay {
        start_msg["transcription_config"]["max_delay"] = json!(d);
    }
    start_msg
}

fn speaker_dz_config(cfg: &SmConfig) -> Value {
    let mut dz = serde_json::Map::new();
    if let Some(max) = cfg.max_speakers {
        dz.insert("max_speakers".into(), json!(max));
    }
    Value::Object(dz)
}

async fn run_session(
    cfg: &SmConfig,
    start_msg: Value,
    binary_channels: &[Vec<f32>],
    labeled_channels: &[(&str, Vec<f32>)],
    pace: Pace,
) -> Result<(Vec<Word>, f64)> {
    let url = std::env::var("SPEECHMATICS_RT_URL").unwrap_or_else(|_| DEFAULT_URL.into());
    let mut request = url
        .as_str()
        .into_client_request()
        .context("bad Speechmatics URL")?;
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", cfg.api_key)
            .parse()
            .context("bad API key header")?,
    );

    let (ws, _) = tokio_tungstenite::connect_async(request)
        .await
        .context("failed to connect to Speechmatics (check SPEECHMATICS_API_KEY)")?;
    let (mut sink, mut source) = ws.split();

    sink.send(Message::Text(start_msg.to_string())).await?;

    // The server rejects audio before RecognitionStarted.
    loop {
        let msg = source
            .next()
            .await
            .context("connection closed before RecognitionStarted")??;
        if let Message::Text(txt) = msg {
            let v: Value = serde_json::from_str(&txt)?;
            match v["message"].as_str() {
                Some("RecognitionStarted") => break,
                Some("Error") => bail!("Speechmatics error: {txt}"),
                _ => {}
            }
        }
    }

    let wall_start = Instant::now();

    // Reader collects words while the sender streams — both must run
    // concurrently or the server's transcript pushes would backpressure-stall
    // the socket on a long file.
    let reader = tokio::spawn(async move {
        let mut words: Vec<Word> = Vec::new();
        while let Some(msg) = source.next().await {
            let msg = msg?;
            let Message::Text(txt) = msg else { continue };
            let v: Value = serde_json::from_str(&txt)?;
            match v["message"].as_str() {
                Some("AddTranscript") => {
                    let elapsed = wall_start.elapsed().as_secs_f64();
                    let channel = v["channel"].as_str().map(str::to_string);
                    for r in v["results"].as_array().into_iter().flatten() {
                        let alt = &r["alternatives"][0];
                        let Some(content) = alt["content"].as_str() else {
                            continue;
                        };
                        let t_start = r["start_time"].as_f64().unwrap_or(0.0);
                        let t_end = r["end_time"].as_f64().unwrap_or(t_start);
                        let raw_speaker =
                            alt["speaker"].as_str().unwrap_or("UU").to_string();
                        // In channel mode the mic channel IS the user; remote
                        // labels stay channel-scoped so mic echo can't merge
                        // with a remote speaker.
                        let speaker = match channel.as_deref() {
                            Some("mic") => "YOU".to_string(),
                            Some(ch) => format!("{ch}:{raw_speaker}"),
                            None => raw_speaker,
                        };
                        words.push(Word {
                            speaker,
                            text: content.to_string(),
                            is_punctuation: r["type"].as_str() == Some("punctuation"),
                            t_start,
                            t_end,
                            latency_s: Some(elapsed - t_end),
                        });
                    }
                }
                Some("EndOfTranscript") => break,
                Some("Error") => bail!("Speechmatics error: {txt}"),
                Some("Warning") => eprintln!("speechmatics warning: {txt}"),
                _ => {}
            }
        }
        Ok::<_, anyhow::Error>(words)
    });

    let mut interval = tokio::time::interval(Duration::from_millis(100));
    if !binary_channels.is_empty() {
        let samples = &binary_channels[0];
        let mut seq: u64 = 0;
        for chunk in samples.chunks(CHUNK_SAMPLES) {
            if matches!(pace, Pace::Realtime) {
                interval.tick().await;
            }
            sink.send(Message::Binary(f32_to_s16le(chunk))).await?;
            seq += 1;
        }
        sink.send(Message::Text(
            json!({"message": "EndOfStream", "last_seq_no": seq}).to_string(),
        ))
        .await?;
    } else {
        let b64 = base64::engine::general_purpose::STANDARD;
        let n_chunks = labeled_channels
            .iter()
            .map(|(_, s)| s.len().div_ceil(CHUNK_SAMPLES))
            .max()
            .unwrap_or(0);
        let mut seqs = vec![0u64; labeled_channels.len()];
        // Round-robin one 100 ms chunk per channel per tick so both channels
        // advance in lockstep — the server aligns them by arrival order.
        for i in 0..n_chunks {
            if matches!(pace, Pace::Realtime) {
                interval.tick().await;
            }
            for (ci, (label, samples)) in labeled_channels.iter().enumerate() {
                let start = i * CHUNK_SAMPLES;
                if start >= samples.len() {
                    continue;
                }
                let end = (start + CHUNK_SAMPLES).min(samples.len());
                let frame = json!({
                    "message": "AddChannelAudio",
                    "channel": label,
                    "data": b64.encode(f32_to_s16le(&samples[start..end])),
                });
                sink.send(Message::Text(frame.to_string())).await?;
                seqs[ci] += 1;
            }
        }
        for (ci, (label, _)) in labeled_channels.iter().enumerate() {
            sink.send(Message::Text(
                json!({
                    "message": "EndOfChannel",
                    "channel": label,
                    "last_seq_no": seqs[ci],
                })
                .to_string(),
            ))
            .await?;
        }
    }

    let words = reader.await??;
    Ok((words, wall_start.elapsed().as_secs_f64()))
}

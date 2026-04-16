use anyhow::{Context, Result};
use async_trait::async_trait;
use std::io::Read as _;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc::{self, Receiver};

use super::{AudioChannel, AudioChunk, AudioSource};

pub struct MacOSAudioSource {
    child: Option<Child>,
    stop_tx: Option<std_mpsc::Sender<()>>,
}

impl Default for MacOSAudioSource {
    fn default() -> Self {
        Self {
            child: None,
            stop_tx: None,
        }
    }
}

impl MacOSAudioSource {
    pub fn new() -> Self {
        Self::default()
    }

    /// Locate the discovery-audio-capture binary.
    fn find_helper_binary() -> Option<std::path::PathBuf> {
        // 1. Next to the running binary (bundled app)
        if let Ok(exe) = std::env::current_exe() {
            let sibling = exe.parent().unwrap().join("discovery-audio-capture");
            if sibling.exists() {
                return Some(sibling);
            }
        }
        // 2. In the helpers build directory (dev)
        let dev_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("helpers/audio-capture/.build/release/discovery-audio-capture");
        if dev_path.exists() {
            return Some(dev_path);
        }
        None
    }

    /// Start system audio capture via the Swift helper subprocess.
    async fn start_system_audio(&mut self) -> Result<Receiver<AudioChunk>> {
        let binary = Self::find_helper_binary()
            .context("discovery-audio-capture binary not found")?;

        tracing::info!("launching audio helper: {}", binary.display());

        let mut child = Command::new(&binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn audio helper")?;

        let stdout = child.stdout.take().context("no stdout from helper")?;
        let stderr = child.stderr.take().context("no stderr from helper")?;

        let (chunk_tx, chunk_rx) = mpsc::channel::<AudioChunk>(256);
        let (ready_tx, ready_rx) = std_mpsc::channel::<Result<u32>>();

        // Read stderr in a thread — parse SAMPLE_RATE and log everything else
        std::thread::spawn(move || {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(stderr);
            let mut sent_ready = false;
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if !sent_ready {
                    if let Some(rate_str) = line.strip_prefix("SAMPLE_RATE:") {
                        if let Ok(rate) = rate_str.trim().parse::<u32>() {
                            let _ = ready_tx.send(Ok(rate));
                            sent_ready = true;
                            continue;
                        }
                    }
                    if line.starts_with("ERROR:") {
                        let _ = ready_tx.send(Err(anyhow::anyhow!("{}", line)));
                        sent_ready = true;
                        continue;
                    }
                }
                tracing::info!("[audio-helper] {}", line);
            }
            if !sent_ready {
                let _ = ready_tx.send(Err(anyhow::anyhow!("audio helper exited without reporting status")));
            }
        });

        // Wait for the sample rate (or error)
        let sample_rate = ready_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|_| anyhow::anyhow!("timeout waiting for audio helper to start"))??;

        tracing::info!("audio helper started, sample_rate={sample_rate}");

        // Compute resampling ratio if needed
        let target_rate: u32 = 16_000;
        let ratio = sample_rate as f64 / target_rate as f64;
        let needs_resample = (ratio - 1.0).abs() > 0.001;

        // Read stdout in a blocking thread — raw f32 PCM bytes
        std::thread::spawn(move || {
            let mut reader = std::io::BufReader::with_capacity(16 * 1024, stdout);
            let mut buf = [0u8; 4 * 1024]; // 1024 f32 samples
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => break, // EOF
                    Ok(n) => n,
                    Err(e) => {
                        tracing::debug!("audio helper stdout read error: {e}");
                        break;
                    }
                };
                // Ensure we have complete f32s (4 bytes each)
                let sample_count = n / 4;
                if sample_count == 0 {
                    continue;
                }
                let samples: Vec<f32> = buf[..sample_count * 4]
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect();

                let pcm = if needs_resample {
                    resample(&samples, ratio)
                } else {
                    samples
                };

                if pcm.is_empty() {
                    continue;
                }

                if chunk_tx
                    .try_send(AudioChunk {
                        pcm,
                        sample_rate: target_rate,
                        channel: AudioChannel::SystemOutput,
                    })
                    .is_err()
                {
                    break; // receiver dropped
                }
            }
            tracing::info!("audio helper stdout reader exited");
        });

        self.child = Some(child);
        Ok(chunk_rx)
    }

    /// Fallback: capture mic via cpal (the previous implementation).
    async fn start_mic_fallback(&mut self) -> Result<Receiver<AudioChunk>> {
        let (chunk_tx, chunk_rx) = mpsc::channel::<AudioChunk>(256);
        let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
        let (err_tx, err_rx) = std_mpsc::channel::<String>();

        std::thread::spawn(move || {
            use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

            let host = cpal::default_host();
            let device = match host.default_input_device() {
                Some(d) => d,
                None => {
                    let _ = err_tx.send("no default input device found".into());
                    return;
                }
            };

            tracing::info!("fallback mic: {:?}", device.name());

            let default_config = match device.default_input_config() {
                Ok(c) => c,
                Err(e) => {
                    let _ = err_tx.send(format!("failed to get default input config: {e}"));
                    return;
                }
            };

            let native_rate = default_config.sample_rate().0;
            let channels = default_config.channels() as usize;

            let config = cpal::StreamConfig {
                channels: default_config.channels(),
                sample_rate: default_config.sample_rate(),
                buffer_size: cpal::BufferSize::Default,
            };

            tracing::info!("mic input: {}Hz, {} ch (will resample to 16kHz)", native_rate, channels);

            let tx = chunk_tx;
            let ratio = native_rate as f64 / 16_000.0;
            let stream = match device.build_input_stream(
                &config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let mono: Vec<f32> = if channels == 1 {
                        data.to_vec()
                    } else {
                        data.chunks(channels)
                            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
                            .collect()
                    };
                    if mono.is_empty() {
                        return;
                    }
                    let resampled = resample(&mono, ratio);
                    let _ = tx.try_send(AudioChunk {
                        pcm: resampled,
                        sample_rate: 16_000,
                        channel: AudioChannel::Microphone,
                    });
                },
                |err| tracing::error!("cpal stream error: {err}"),
                None,
            ) {
                Ok(s) => s,
                Err(e) => {
                    let _ = err_tx.send(format!("failed to build input stream: {e}"));
                    return;
                }
            };

            if let Err(e) = stream.play() {
                let _ = err_tx.send(format!("failed to start stream: {e}"));
                return;
            }

            tracing::info!("mic fallback capture started");
            let _ = err_tx.send(String::new());

            let _ = stop_rx.recv();
            drop(stream);
            tracing::info!("mic fallback capture stopped");
        });

        let msg = err_rx
            .recv()
            .unwrap_or_else(|_| "audio thread died before reporting status".into());

        if !msg.is_empty() {
            anyhow::bail!(msg);
        }

        self.stop_tx = Some(stop_tx);
        Ok(chunk_rx)
    }
}

/// Linear interpolation resampling from source rate to target rate.
fn resample(samples: &[f32], ratio: f64) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }
    let out_len = (samples.len() as f64 / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_idx = i as f64 * ratio;
        let idx = src_idx as usize;
        let frac = src_idx - idx as f64;
        let s = if idx + 1 < samples.len() {
            samples[idx] * (1.0 - frac as f32) + samples[idx + 1] * frac as f32
        } else if idx < samples.len() {
            samples[idx]
        } else {
            0.0
        };
        out.push(s);
    }
    out
}

#[async_trait]
impl AudioSource for MacOSAudioSource {
    async fn start(&mut self) -> Result<Receiver<AudioChunk>> {
        match self.start_system_audio().await {
            Ok(rx) => Ok(rx),
            Err(e) => {
                tracing::warn!("system audio capture failed ({e}), falling back to mic");
                self.start_mic_fallback().await
            }
        }
    }

    async fn stop(&mut self) {
        // Stop the Swift helper subprocess
        if let Some(mut child) = self.child.take() {
            // Drop stdin to signal the helper to exit
            drop(child.stdin.take());
            // Give it a moment, then kill if still running
            match child.try_wait() {
                Ok(Some(_)) => {}
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            tracing::info!("audio helper process stopped");
        }

        // Stop cpal fallback if active
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

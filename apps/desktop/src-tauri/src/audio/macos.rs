use anyhow::{Context, Result};
use async_trait::async_trait;
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc::{self, Receiver};

use super::{AudioChannel, AudioChunk, AudioSource};

pub struct MacOSAudioSource {
    stop_tx: Option<std_mpsc::Sender<()>>,
}

impl Default for MacOSAudioSource {
    fn default() -> Self {
        Self { stop_tx: None }
    }
}

impl MacOSAudioSource {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl AudioSource for MacOSAudioSource {
    async fn start(&mut self) -> Result<Receiver<AudioChunk>> {
        let (chunk_tx, chunk_rx) = mpsc::channel::<AudioChunk>(256);
        let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
        let (err_tx, err_rx) = std_mpsc::channel::<String>();

        // cpal::Stream is !Send on macOS, so create + run everything on one thread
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

            tracing::info!("using input device: {:?}", device.name());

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

            tracing::info!("input: {}Hz, {} ch (will resample to 16kHz)", native_rate, channels);

            let tx = chunk_tx;
            let ratio = native_rate as f64 / 16_000.0;
            let stream = match device.build_input_stream(
                &config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    // Downmix to mono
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
                    // Resample from native rate to 16kHz via linear interpolation
                    let out_len = (mono.len() as f64 / ratio).ceil() as usize;
                    let mut resampled = Vec::with_capacity(out_len);
                    for i in 0..out_len {
                        let src_idx = i as f64 * ratio;
                        let idx = src_idx as usize;
                        let frac = src_idx - idx as f64;
                        let s = if idx + 1 < mono.len() {
                            mono[idx] * (1.0 - frac as f32) + mono[idx + 1] * frac as f32
                        } else if idx < mono.len() {
                            mono[idx]
                        } else {
                            0.0
                        };
                        resampled.push(s);
                    }
                    let _ = tx.try_send(AudioChunk {
                        pcm: resampled,
                        sample_rate: 16_000,
                        channel: AudioChannel::SystemOutput,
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

            tracing::info!("microphone capture started");
            let _ = err_tx.send(String::new()); // empty = success

            // Block until stop is signaled — stream stays alive on this thread
            let _ = stop_rx.recv();
            drop(stream);
            tracing::info!("microphone capture stopped");
        });

        // Wait for the thread to report success or error
        let msg = err_rx
            .recv()
            .unwrap_or_else(|_| "audio thread died before reporting status".into());

        if !msg.is_empty() {
            anyhow::bail!(msg);
        }

        self.stop_tx = Some(stop_tx);
        Ok(chunk_rx)
    }

    async fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

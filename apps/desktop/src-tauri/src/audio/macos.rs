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

            let supported = match device.supported_input_configs() {
                Ok(mut configs) => configs.find(|c| c.sample_format() == cpal::SampleFormat::F32),
                Err(e) => {
                    let _ = err_tx.send(format!("failed to query input configs: {e}"));
                    return;
                }
            };

            let supported = match supported {
                Some(c) => c,
                None => {
                    let _ = err_tx.send("no f32 input config found".into());
                    return;
                }
            };

            let config = supported
                .with_sample_rate(cpal::SampleRate(16_000))
                .config();
            let channels = config.channels as usize;

            tracing::info!("input: {}Hz, {} ch", config.sample_rate.0, channels);

            let tx = chunk_tx;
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
                    if !mono.is_empty() {
                        let _ = tx.try_send(AudioChunk {
                            pcm: mono,
                            sample_rate: 16_000,
                            channel: AudioChannel::SystemOutput,
                        });
                    }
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

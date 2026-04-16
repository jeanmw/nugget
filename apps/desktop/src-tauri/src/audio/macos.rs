use anyhow::{Context, Result};
use async_trait::async_trait;
use screencapturekit::prelude::*;
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc::{self, Receiver};

use super::{AudioChannel, AudioChunk, AudioSource};

extern "C" {
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGPreflightScreenCaptureAccess() -> bool;
}

/// Captures system audio via ScreenCaptureKit on macOS 13+.
pub struct MacOSAudioSource {
    stream: Option<SCStream>,
}

impl Default for MacOSAudioSource {
    fn default() -> Self {
        Self { stream: None }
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
        let (tx, rx) = mpsc::channel::<AudioChunk>(256);

        // Check / request Screen Recording permission
        let has_permission = unsafe { CGPreflightScreenCaptureAccess() };
        tracing::info!("Screen Recording permission preflight: {has_permission}");
        if !has_permission {
            let granted = unsafe { CGRequestScreenCaptureAccess() };
            tracing::info!("Screen Recording permission requested, granted: {granted}");
            if !granted {
                anyhow::bail!(
                    "Screen Recording permission is required. Grant it in System Settings → \
                     Privacy & Security → Screen Recording, then restart the app."
                );
            }
        }

        tracing::info!("requesting ScreenCaptureKit shareable content...");
        let content = SCShareableContent::get()
            .context("failed to get shareable content (is Screen Recording permission granted?)")?;
        let displays = content.displays();
        tracing::info!("found {} displays", displays.len());
        let display = displays
            .into_iter()
            .next()
            .context("no displays found for ScreenCaptureKit")?;

        let filter = SCContentFilter::create()
            .with_display(&display)
            .with_excluding_windows(&[])
            .build();

        let config = SCStreamConfiguration::new()
            .with_captures_audio(true)
            .with_excludes_current_process_audio(false)
            .with_sample_rate(16_000)
            .with_channel_count(1)
            // Minimize video overhead -- we only want audio
            .with_width(1)
            .with_height(1);

        let error_handler = ErrorHandler::new(|error| {
            tracing::error!("ScreenCaptureKit stream error: {error}");
        });

        let mut stream = SCStream::new_with_delegate(&filter, &config, error_handler);

        // Use a std::sync channel to bridge from the SCK callback thread to
        // our tokio forwarder task. The callback is invoked on a non-tokio
        // dispatch queue thread, so we cannot use tokio channels directly.
        let (sync_tx, sync_rx) = std_mpsc::sync_channel::<Vec<f32>>(256);

        stream.add_output_handler(
            move |sample_buffer: CMSampleBuffer, of_type: SCStreamOutputType| {
                if of_type != SCStreamOutputType::Audio {
                    return;
                }

                let Some(audio_list) = sample_buffer.audio_buffer_list() else {
                    return;
                };

                for i in 0..audio_list.num_buffers() {
                    let Some(buffer) = audio_list.get(i) else {
                        continue;
                    };
                    let data = buffer.data();
                    if data.is_empty() {
                        continue;
                    }

                    // Data arrives as f32 PCM samples (ScreenCaptureKit default)
                    let samples: Vec<f32> = data
                        .chunks_exact(4)
                        .map(|chunk| {
                            let bytes: [u8; 4] = [chunk[0], chunk[1], chunk[2], chunk[3]];
                            f32::from_le_bytes(bytes)
                        })
                        .collect();

                    if !samples.is_empty() {
                        let _ = sync_tx.try_send(samples);
                    }
                }
            },
            SCStreamOutputType::Audio,
        );

        // Forwarder task: reads from std::sync channel, writes to tokio channel
        let tx_for_forwarder = tx;
        tokio::task::spawn_blocking(move || {
            tracing::info!("audio forwarder task started, waiting for samples...");
            match sync_rx.recv() {
                Ok(first_samples) => {
                    tracing::info!("received first audio chunk: {} samples", first_samples.len());
                    let chunk = AudioChunk {
                        pcm: first_samples,
                        sample_rate: 16_000,
                        channel: AudioChannel::SystemOutput,
                    };
                    if tx_for_forwarder.blocking_send(chunk).is_err() {
                        tracing::warn!("forwarder: tokio receiver dropped on first chunk");
                        return;
                    }
                    while let Ok(samples) = sync_rx.recv() {
                        let chunk = AudioChunk {
                            pcm: samples,
                            sample_rate: 16_000,
                            channel: AudioChannel::SystemOutput,
                        };
                        if tx_for_forwarder.blocking_send(chunk).is_err() {
                            break;
                        }
                    }
                }
                Err(e) => {
                    tracing::error!("audio forwarder: sync channel closed immediately: {e} — ScreenCaptureKit likely has no permission or the stream handler was dropped");
                }
            }
            tracing::debug!("audio forwarder task exiting");
        });

        stream
            .start_capture()
            .map_err(|e| anyhow::anyhow!("failed to start ScreenCaptureKit capture: {e}"))?;

        tracing::info!("ScreenCaptureKit system audio capture started");
        self.stream = Some(stream);

        Ok(rx)
    }

    async fn stop(&mut self) {
        if let Some(ref stream) = self.stream {
            match stream.stop_capture() {
                Ok(()) => tracing::info!("ScreenCaptureKit capture stopped"),
                Err(e) => tracing::warn!("error stopping ScreenCaptureKit capture: {e}"),
            }
        }
        self.stream = None;
    }
}

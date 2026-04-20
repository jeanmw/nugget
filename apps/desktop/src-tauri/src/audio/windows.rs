use anyhow::Result;
use async_trait::async_trait;
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc::{self, Sender};

use super::{AudioChannel, AudioChunk, AudioLayout, AudioSource, StartedAudio};

/// Windows audio capture: microphone via cpal default input + system audio
/// via WASAPI loopback on the default render device. Both run simultaneously
/// so Deepgram receives a stereo stream with L=mic (founder) / R=system
/// (prospect) and perfect channel-based speaker attribution.
///
/// WASAPI loopback is enabled automatically by cpal when `build_input_stream`
/// is called on a Render (output) device — cpal sets
/// `AUDCLNT_STREAMFLAGS_LOOPBACK` under the hood.
pub struct WindowsAudioSource {
    mic_stop_tx: Option<std_mpsc::Sender<()>>,
    sys_stop_tx: Option<std_mpsc::Sender<()>>,
}

impl Default for WindowsAudioSource {
    fn default() -> Self {
        Self {
            mic_stop_tx: None,
            sys_stop_tx: None,
        }
    }
}

impl WindowsAudioSource {
    pub fn new() -> Self {
        Self::default()
    }

    fn start_mic_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        let stop_tx = spawn_cpal_capture(chunk_tx, CaptureKind::Mic)?;
        self.mic_stop_tx = Some(stop_tx);
        Ok(())
    }

    fn start_loopback_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        let stop_tx = spawn_cpal_capture(chunk_tx, CaptureKind::SystemLoopback)?;
        self.sys_stop_tx = Some(stop_tx);
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum CaptureKind {
    Mic,
    SystemLoopback,
}

fn kind_name(k: CaptureKind) -> &'static str {
    match k {
        CaptureKind::Mic => "mic",
        CaptureKind::SystemLoopback => "loopback",
    }
}

/// Spawn a cpal capture thread. For `Mic`, opens the default input device.
/// For `SystemLoopback`, opens the default output device — cpal's WASAPI
/// backend flips this into a loopback capture automatically.
fn spawn_cpal_capture(
    chunk_tx: Sender<AudioChunk>,
    kind: CaptureKind,
) -> Result<std_mpsc::Sender<()>> {
    let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
    let (err_tx, err_rx) = std_mpsc::channel::<String>();

    std::thread::spawn(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        let host = cpal::default_host();

        let (device, default_config, tag) = match kind {
            CaptureKind::Mic => {
                let device = match host.default_input_device() {
                    Some(d) => d,
                    None => {
                        let _ = err_tx.send("no default input device found".into());
                        return;
                    }
                };
                let config = match device.default_input_config() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = err_tx.send(format!("default input config: {e}"));
                        return;
                    }
                };
                (device, config, AudioChannel::Microphone)
            }
            CaptureKind::SystemLoopback => {
                let device = match host.default_output_device() {
                    Some(d) => d,
                    None => {
                        let _ = err_tx.send("no default output device for loopback".into());
                        return;
                    }
                };
                // For loopback we ask for the *render* format; calling
                // build_input_stream on this render device triggers WASAPI
                // loopback mode inside cpal.
                let config = match device.default_output_config() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = err_tx.send(format!("default output config: {e}"));
                        return;
                    }
                };
                (device, config, AudioChannel::SystemOutput)
            }
        };

        // WASAPI shared-mode mixer always delivers f32; bail out loudly if a
        // pathological endpoint reports anything else rather than silently
        // corrupting audio.
        if default_config.sample_format() != cpal::SampleFormat::F32 {
            let _ = err_tx.send(format!(
                "{} uses unsupported sample format {:?} (expected F32)",
                kind_name(kind),
                default_config.sample_format()
            ));
            return;
        }

        tracing::info!(
            "cpal {} device: {:?}",
            kind_name(kind),
            device.name()
        );

        let native_rate = default_config.sample_rate().0;
        let channels = default_config.channels() as usize;

        let stream_config = cpal::StreamConfig {
            channels: default_config.channels(),
            sample_rate: default_config.sample_rate(),
            buffer_size: cpal::BufferSize::Default,
        };

        tracing::info!(
            "{} input: {}Hz, {} ch (will resample to 16kHz)",
            kind_name(kind),
            native_rate,
            channels
        );

        let tx = chunk_tx;
        let ratio = native_rate as f64 / 16_000.0;
        let stream = match device.build_input_stream(
            &stream_config,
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
                    channel: tag,
                });
            },
            |err| tracing::error!("cpal stream error: {err}"),
            None,
        ) {
            Ok(s) => s,
            Err(e) => {
                let _ = err_tx.send(format!("build_input_stream: {e}"));
                return;
            }
        };

        if let Err(e) = stream.play() {
            let _ = err_tx.send(format!("stream.play: {e}"));
            return;
        }

        tracing::info!("{} capture started", kind_name(kind));
        let _ = err_tx.send(String::new());

        let _ = stop_rx.recv();
        drop(stream);
        tracing::info!("{} capture stopped", kind_name(kind));
    });

    let msg = err_rx
        .recv()
        .unwrap_or_else(|_| "audio thread died before reporting status".into());
    if !msg.is_empty() {
        anyhow::bail!(msg);
    }
    Ok(stop_tx)
}

/// Linear interpolation resampling.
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
impl AudioSource for WindowsAudioSource {
    async fn start(&mut self) -> Result<StartedAudio> {
        let (chunk_tx, chunk_rx) = mpsc::channel::<AudioChunk>(256);

        // Stereo L/R: mic = founder (L), loopback = prospect (R).
        // Requires headphones — if using speakers, the loopback picks up the
        // mic via room echo and causes duplication. With headphones there is
        // no acoustic path and both channels are clean.
        // TODO: add Windows AEC on the eCommunications endpoint so this works
        // without headphones too.
        let sys_ok = match self.start_loopback_into(chunk_tx.clone()) {
            Ok(()) => true,
            Err(e) => { tracing::warn!("WASAPI loopback failed: {e}"); false }
        };
        let mic_ok = match self.start_mic_into(chunk_tx.clone()) {
            Ok(()) => true,
            Err(e) => { tracing::warn!("mic capture failed: {e}"); false }
        };
        drop(chunk_tx);

        let layout = match (sys_ok, mic_ok) {
            (true, true) => {
                tracing::info!("audio layout: stereo (mic + loopback)");
                AudioLayout::StereoMicSystem
            }
            (true, false) => {
                tracing::info!("audio layout: mono (loopback only)");
                AudioLayout::Mono
            }
            (false, true) => {
                tracing::info!("audio layout: mono (mic only)");
                AudioLayout::Mono
            }
            (false, false) => anyhow::bail!("both loopback and mic capture failed"),
        };

        Ok(StartedAudio { rx: chunk_rx, layout })
    }

    async fn stop(&mut self) {
        if let Some(tx) = self.mic_stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = self.sys_stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

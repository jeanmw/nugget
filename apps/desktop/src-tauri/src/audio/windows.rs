use anyhow::Result;
use async_trait::async_trait;
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc::{self, Sender};

use super::{AudioChannel, AudioChunk, AudioLayout, AudioSource, StartedAudio};

/// Windows audio capture.
///
/// Mic: uses the `eCommunications` WASAPI capture endpoint, which has
/// driver-level AEC (acoustic echo cancellation) applied automatically by
/// Windows for communication use cases. This eliminates the echo path that
/// caused the founder's voice to appear on the prospect's channel when
/// using laptop speakers. Falls back to cpal default input if the COM
/// approach fails.
///
/// Loopback: WASAPI loopback on the `eCommunications` render endpoint —
/// the same role Windows uses to route call audio. This matters when the
/// user has a Bluetooth/USB headset in comms mode: its render endpoint is
/// distinct from the default multimedia output, so a loopback bound to
/// the multimedia output captures silence and we lose the prospect side.
/// Falls back to cpal on the default output device.
///
/// Together these give clean L/R stereo for Deepgram channel attribution
/// regardless of whether the user is on headphones or laptop speakers.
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

    fn start_aec_mic_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        let stop_tx = spawn_wasapi_capture(false, chunk_tx)?;
        self.mic_stop_tx = Some(stop_tx);
        Ok(())
    }

    fn start_cpal_mic_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        let stop_tx = spawn_cpal_loopback_or_mic(chunk_tx, false)?;
        self.mic_stop_tx = Some(stop_tx);
        Ok(())
    }

    fn start_loopback_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        // Try WASAPI loopback on the eCommunications render endpoint first
        // — it tracks wherever Windows is routing call audio (laptop
        // speakers, wired headphones, or a Bluetooth comms headset). Fall
        // back to cpal on the default multimedia output if that endpoint
        // refuses our format request.
        let stop_tx = match spawn_wasapi_capture(true, chunk_tx.clone()) {
            Ok(tx) => tx,
            Err(e) => {
                tracing::warn!("WASAPI loopback failed ({e}), falling back to cpal default output");
                spawn_cpal_loopback_or_mic(chunk_tx, true)?
            }
        };
        self.sys_stop_tx = Some(stop_tx);
        Ok(())
    }
}

// ── WASAPI capture (mic AEC + render loopback) ────────────────────────────────

/// Capture from the `eCommunications` endpoint of the requested data flow.
///
/// `loopback = false` → mic AEC: Windows automatically applies AEC, noise
/// suppression, and AGC on the eCommunications capture endpoint for
/// hardware/drivers that support it (most modern laptops do).
///
/// `loopback = true` → WASAPI loopback on the eCommunications render
/// endpoint. Matches wherever call audio is being routed, including
/// Bluetooth/USB comms headsets whose render endpoint is distinct from
/// the default multimedia output.
///
/// Audio is delivered at 16 kHz mono f32 via AUDCLNT auto-conversion.
fn spawn_wasapi_capture(
    loopback: bool,
    chunk_tx: Sender<AudioChunk>,
) -> Result<std_mpsc::Sender<()>> {
    use windows::{
        Win32::Media::Audio::{
            eCapture, eCommunications, eRender, IAudioCaptureClient, IAudioClient,
            IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
            WAVEFORMATEX,
        },
        Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
    };

    // WAVE_FORMAT_IEEE_FLOAT = 3
    // AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM = 0x80000000 — lets Windows handle
    //   sample-rate and channel-count conversion to our requested format.
    // AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY = 0x08000000 — high-quality SRC.
    // AUDCLNT_STREAMFLAGS_LOOPBACK = 0x00020000 — capture the render mix.
    // AUDCLNT_BUFFERFLAGS_SILENT = 0x2 — buffer flag meaning "silence; the
    //   data pointer may be null".
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const BASE_FLAGS: u32 = 0x80000000 | 0x08000000;
    const LOOPBACK_FLAG: u32 = 0x00020000;
    const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;

    let (data_flow, channel_tag, stream_flags, label) = if loopback {
        // Loopback always reads from the render side, even on the
        // eCommunications role.
        (
            eRender,
            AudioChannel::SystemOutput,
            BASE_FLAGS | LOOPBACK_FLAG,
            "WASAPI loopback",
        )
    } else {
        (
            eCapture,
            AudioChannel::Microphone,
            BASE_FLAGS,
            "AEC mic",
        )
    };

    let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
    let (err_tx, err_rx) = std_mpsc::channel::<String>();

    std::thread::spawn(move || unsafe {
        // S_FALSE (already initialized) is fine; treat as success.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let init: windows::core::Result<(IAudioClient, IAudioCaptureClient)> = (|| {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;

            let device = enumerator.GetDefaultAudioEndpoint(data_flow, eCommunications)?;
            let audio_client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

            // Request 16 kHz mono f32. Windows converts from the device's
            // native format automatically via the stream flags above.
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
                nChannels: 1,
                nSamplesPerSec: 16_000,
                nAvgBytesPerSec: 64_000, // 16000 * 1ch * 4 bytes
                nBlockAlign: 4,          // 1ch * 4 bytes
                wBitsPerSample: 32,
                cbSize: 0,
            };

            audio_client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                stream_flags,
                10_000_000, // 1-second buffer (units: 100 ns)
                0,
                &format,
                None,
            )?;

            let capture: IAudioCaptureClient = audio_client.GetService()?;
            audio_client.Start()?;
            Ok((audio_client, capture))
        })();

        match init {
            Err(e) => {
                let _ = err_tx.send(format!("{label} init: {e}"));
            }
            Ok((audio_client, capture)) => {
                let _ = err_tx.send(String::new()); // signal success to caller

                loop {
                    if stop_rx.try_recv().is_ok() {
                        break;
                    }

                    let next = match capture.GetNextPacketSize() {
                        Ok(n) => n,
                        Err(_) => break,
                    };

                    if next == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        continue;
                    }

                    let mut data: *mut u8 = std::ptr::null_mut();
                    let mut frames: u32 = 0;
                    let mut buf_flags: u32 = 0;

                    if capture
                        .GetBuffer(&mut data, &mut frames, &mut buf_flags, None, None)
                        .is_err()
                    {
                        break;
                    }

                    // Some drivers (notably certain Bluetooth headset stacks)
                    // hand back AUDCLNT_BUFFERFLAGS_SILENT with a null data
                    // pointer; reading from it is undefined behaviour and has
                    // crashed sessions on those headsets. Skip the read but
                    // always release so the WASAPI ring keeps draining.
                    let silent = buf_flags & AUDCLNT_BUFFERFLAGS_SILENT != 0;
                    let pcm = if silent || data.is_null() || frames == 0 {
                        Vec::new()
                    } else {
                        // Format is mono f32 at 16 kHz (we requested it).
                        std::slice::from_raw_parts(data as *const f32, frames as usize).to_vec()
                    };

                    let _ = capture.ReleaseBuffer(frames);

                    if !pcm.is_empty() {
                        let _ = chunk_tx.try_send(AudioChunk {
                            pcm,
                            sample_rate: 16_000,
                            channel: channel_tag,
                        });
                    }
                }

                let _ = audio_client.Stop();
                tracing::info!("{label} capture stopped");
            }
        }
    });

    let msg = err_rx
        .recv()
        .unwrap_or_else(|_| format!("{label} thread died before reporting status"));
    if !msg.is_empty() {
        anyhow::bail!(msg);
    }
    tracing::info!("{label} capture started (eCommunications endpoint)");
    Ok(stop_tx)
}

// ── cpal loopback / fallback mic ──────────────────────────────────────────────

fn spawn_cpal_loopback_or_mic(
    chunk_tx: Sender<AudioChunk>,
    loopback: bool,
) -> Result<std_mpsc::Sender<()>> {
    let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
    let (err_tx, err_rx) = std_mpsc::channel::<String>();

    std::thread::spawn(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        let host = cpal::default_host();

        let (device, default_config, channel_tag) = if loopback {
            let d = match host.default_output_device() {
                Some(d) => d,
                None => {
                    let _ = err_tx.send("no default output device for loopback".into());
                    return;
                }
            };
            let c = match d.default_output_config() {
                Ok(c) => c,
                Err(e) => {
                    let _ = err_tx.send(format!("loopback output config: {e}"));
                    return;
                }
            };
            (d, c, AudioChannel::SystemOutput)
        } else {
            let d = match host.default_input_device() {
                Some(d) => d,
                None => {
                    let _ = err_tx.send("no default input device".into());
                    return;
                }
            };
            let c = match d.default_input_config() {
                Ok(c) => c,
                Err(e) => {
                    let _ = err_tx.send(format!("mic input config: {e}"));
                    return;
                }
            };
            (d, c, AudioChannel::Microphone)
        };

        if default_config.sample_format() != cpal::SampleFormat::F32 {
            let _ = err_tx.send(format!(
                "unsupported sample format {:?}",
                default_config.sample_format()
            ));
            return;
        }

        let native_rate = default_config.sample_rate().0;
        let channels = default_config.channels() as usize;
        let stream_config = cpal::StreamConfig {
            channels: default_config.channels(),
            sample_rate: default_config.sample_rate(),
            buffer_size: cpal::BufferSize::Default,
        };

        let ratio = native_rate as f64 / 16_000.0;
        let tx = chunk_tx;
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
                let _ = tx.try_send(AudioChunk {
                    pcm: resample(&mono, ratio),
                    sample_rate: 16_000,
                    channel: channel_tag,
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

        let _ = err_tx.send(String::new());
        let _ = stop_rx.recv();
        drop(stream);
    });

    let msg = err_rx
        .recv()
        .unwrap_or_else(|_| "cpal thread died before reporting status".into());
    if !msg.is_empty() {
        anyhow::bail!(msg);
    }
    Ok(stop_tx)
}

// ── Resampler ─────────────────────────────────────────────────────────────────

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

// ── AudioSource impl ──────────────────────────────────────────────────────────

#[async_trait]
impl AudioSource for WindowsAudioSource {
    async fn start(&mut self) -> Result<StartedAudio> {
        let (chunk_tx, chunk_rx) = mpsc::channel::<AudioChunk>(256);

        // Try AEC mic first; fall back to cpal default input if COM fails.
        let mic_ok = match self.start_aec_mic_into(chunk_tx.clone()) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("AEC mic failed ({e}), falling back to cpal default input");
                match self.start_cpal_mic_into(chunk_tx.clone()) {
                    Ok(()) => true,
                    Err(e2) => {
                        tracing::warn!("cpal mic fallback also failed: {e2}");
                        false
                    }
                }
            }
        };

        let sys_ok = match self.start_loopback_into(chunk_tx.clone()) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("WASAPI loopback failed: {e}");
                false
            }
        };

        drop(chunk_tx);

        let layout = match (sys_ok, mic_ok) {
            (true, true) => {
                tracing::info!("audio layout: stereo (AEC mic + loopback)");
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
            (false, false) => anyhow::bail!("all audio capture sources failed"),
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

use anyhow::Result;
use async_trait::async_trait;
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc::{self, Sender};

use super::{AudioChannel, AudioChunk, AudioLayout, AudioSource, StartedAudio};

#[derive(Clone, Copy)]
enum WasapiRole {
    Communications,
    Console,
}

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
        let stop_tx = spawn_wasapi_capture(false, WasapiRole::Communications, None, chunk_tx)?;
        self.mic_stop_tx = Some(stop_tx);
        Ok(())
    }

    fn start_cpal_mic_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        let stop_tx = spawn_cpal_loopback_or_mic(chunk_tx, false)?;
        self.mic_stop_tx = Some(stop_tx);
        Ok(())
    }

    /// Mic-only capture for practice sessions: the counterpart is our own
    /// synthesized audio, injected as text — its playback must never be
    /// captured (structural absence), so the loopback leg is not started.
    /// Same AEC-first mic path as `start()`, forced `Mono` layout.
    pub async fn start_mic_only(&mut self) -> Result<StartedAudio> {
        let (chunk_tx, chunk_rx) = mpsc::channel::<AudioChunk>(256);
        if let Err(e) = self.start_aec_mic_into(chunk_tx.clone()) {
            tracing::warn!("AEC mic failed ({e}), falling back to cpal default input");
            self.start_cpal_mic_into(chunk_tx.clone())?;
        }
        drop(chunk_tx);
        tracing::info!("audio layout: mono (mic only — practice)");
        Ok(StartedAudio {
            mono_reason: None,
            rx: chunk_rx,
            layout: AudioLayout::Mono,
            input_device_name: None,
            output_device_name: None,
            capture_path: None,
        })
    }

    fn start_loopback_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        // Try 1: WASAPI loopback on the eCommunications render endpoint —
        // tracks wherever Windows routes call audio, including Bluetooth
        // comms headsets whose render endpoint differs from the multimedia
        // default.
        let stop_tx = match spawn_wasapi_capture(
            true,
            WasapiRole::Communications,
            Some(WasapiRole::Console),
            chunk_tx.clone(),
        ) {
            Ok(tx) => tx,
            Err(e) => {
                tracing::warn!(
                    target: "audio.win.init",
                    "WASAPI loopback (eCommunications) failed ({e}), trying default render endpoint"
                );
                // Try 2: WASAPI loopback on the eConsole (default multimedia)
                // render endpoint. On Bluetooth in HFP mode, the HFP render
                // endpoint may reject loopback while the multimedia default
                // still accepts it.
                match spawn_wasapi_capture(true, WasapiRole::Console, None, chunk_tx.clone()) {
                    Ok(tx) => tx,
                    Err(e2) => {
                        tracing::warn!(
                            target: "audio.win.init",
                            "WASAPI loopback (eConsole) failed ({e2}), falling back to cpal"
                        );
                        spawn_cpal_loopback_or_mic(chunk_tx, true)?
                    }
                }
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
    role: WasapiRole,
    fallback_role: Option<WasapiRole>,
    chunk_tx: Sender<AudioChunk>,
) -> Result<std_mpsc::Sender<()>> {
    use windows::{
        Win32::Media::Audio::{
            eCapture, eCommunications, eConsole, eRender, IAudioCaptureClient, IAudioClient,
            IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, WAVEFORMATEX,
        },
        Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
    };

    let primary_mmdevice_role = match role {
        WasapiRole::Communications => eCommunications,
        WasapiRole::Console => eConsole,
    };
    let fallback_mmdevice_role = fallback_role.map(|r| match r {
        WasapiRole::Communications => eCommunications,
        WasapiRole::Console => eConsole,
    });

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
        let lbl = match role {
            WasapiRole::Communications => "WASAPI loopback",
            WasapiRole::Console => "WASAPI loopback (default)",
        };
        (
            eRender,
            AudioChannel::SystemOutput,
            BASE_FLAGS | LOOPBACK_FLAG,
            lbl,
        )
    } else {
        (eCapture, AudioChannel::Microphone, BASE_FLAGS, "AEC mic")
    };

    let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
    let (err_tx, err_rx) = std_mpsc::channel::<String>();

    std::thread::spawn(move || unsafe {
        // S_FALSE (already initialized) is fine; treat as success.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        // Windows fires this when the default endpoint changes (e.g. BT headset
        // connected/disconnected mid-session). We restart rather than stopping so
        // the session keeps capturing on the new device transparently.
        const AUDCLNT_E_DEVICE_INVALIDATED: u32 = 0x88890004;

        // err_tx is consumed by the caller on first init. Subsequent retries must
        // not send on it (receiver is already dropped).
        let mut first_init = true;
        let mut current_mmdevice_role = primary_mmdevice_role;
        let mut using_fallback_role = false;
        let mut silence_retries: u32 = 0;

        'retry: loop {
            if stop_rx.try_recv().is_ok() {
                break 'retry;
            }

            let init: windows::core::Result<(IAudioClient, IAudioCaptureClient)> = (|| {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;

                let device =
                    enumerator.GetDefaultAudioEndpoint(data_flow, current_mmdevice_role)?;
                let audio_client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

                // Log the device's native mix format before we initialize with our
                // requested format. On Bluetooth this reveals whether Windows activated
                // HFP/HSP (8 000 / 16 000 Hz narrow-band) vs A2DP (44 100 / 48 000 Hz).
                // HFP/HSP means degraded quality regardless of what we request below.
                {
                    use windows::Win32::System::Com::CoTaskMemFree;
                    let (native_rate, native_ch) = match audio_client.GetMixFormat() {
                        Ok(ptr) if !ptr.is_null() => {
                            let fmt = &*ptr;
                            let vals = (fmt.nSamplesPerSec, fmt.nChannels);
                            CoTaskMemFree(Some(ptr as *mut _));
                            vals
                        }
                        _ => (0u32, 0u16),
                    };
                    tracing::info!(
                        event = "audio.win.init",
                        label,
                        native_sample_rate = native_rate,
                        native_channels = native_ch,
                        requested_sample_rate = 16_000u32,
                        "WASAPI endpoint opened"
                    );

                    // AirPods (and some other BT headsets) return all-zero PCM from
                    // the WASAPI HFP mic even though the stream initialises without
                    // error. Detect HFP on the mic path (narrowband mono ≤ 16 kHz)
                    // and bail so the caller falls back to cpal default input, which
                    // reaches the A2DP mic directly without triggering HFP at all.
                    if !loopback && native_ch == 1 && native_rate <= 16_000 {
                        tracing::warn!(
                            target: "audio.win.init",
                            label,
                            native_sample_rate = native_rate,
                            "HFP mic detected — bailing to cpal fallback to avoid silent capture"
                        );
                        return Err(windows::core::Error::from(
                            windows::Win32::Foundation::E_NOTIMPL,
                        ));
                    }
                }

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
                    if first_init {
                        let _ = err_tx.send(format!("{label} init: {e}"));
                        break 'retry;
                    }

                    // Mid-session reinit failed. Mirror the startup fallback
                    // chain (eCommunications → eConsole → cpal) so a Bluetooth
                    // device change doesn't kill the stream.
                    if !using_fallback_role {
                        if let Some(fb_role) = fallback_mmdevice_role {
                            tracing::warn!(
                                target: "audio.win.init",
                                label,
                                error = %e,
                                "WASAPI reinit failed on primary role — trying fallback role"
                            );
                            current_mmdevice_role = fb_role;
                            using_fallback_role = true;
                            std::thread::sleep(std::time::Duration::from_millis(300));
                            continue 'retry;
                        }
                    }

                    // All WASAPI roles exhausted — try cpal as last resort.
                    tracing::warn!(
                        target: "audio.win.init",
                        label,
                        error = %e,
                        "all WASAPI roles exhausted after device change — falling back to cpal"
                    );
                    match spawn_cpal_loopback_or_mic(chunk_tx.clone(), loopback) {
                        Ok(cpal_stop_tx) => {
                            tracing::info!(
                                target: "audio.win.init",
                                label,
                                "cpal fallback active after mid-session device change"
                            );
                            let _ = stop_rx.recv();
                            let _ = cpal_stop_tx.send(());
                        }
                        Err(cpal_err) => {
                            tracing::error!(
                                target: "audio.win.init",
                                label,
                                error = %cpal_err,
                                "cpal fallback also failed — audio capture lost"
                            );
                        }
                    }
                    break 'retry;
                }
                Ok((audio_client, capture)) => {
                    if first_init {
                        let _ = err_tx.send(String::new()); // signal success to caller
                        first_init = false;
                    } else {
                        tracing::info!(
                            target: "audio.win.init",
                            label,
                            "WASAPI capture restarted on new default endpoint"
                        );
                        // Reset so the full fallback chain is available for
                        // the next device change.
                        current_mmdevice_role = primary_mmdevice_role;
                        using_fallback_role = false;
                        silence_retries = 0;
                    }

                    let mut frame_count: u64 = 0;
                    let mut rms_sq_acc: f64 = 0.0;
                    let mut last_frame_log = std::time::Instant::now();
                    let mut should_retry = false;
                    let mut silence_ticks: u32 = 0;
                    // Consecutive 1-second windows where loopback RMS is
                    // exactly 0.0 despite packets arriving. Catches the
                    // "stale endpoint delivering silent buffers" phase that
                    // precedes (or replaces) the next==0 phase.
                    let mut zero_rms_seconds: u32 = 0;

                    loop {
                        if stop_rx.try_recv().is_ok() {
                            break;
                        }

                        let next = match capture.GetNextPacketSize() {
                            Ok(n) => n,
                            Err(e) => {
                                let hresult = e.code().0 as u32;
                                if hresult == AUDCLNT_E_DEVICE_INVALIDATED {
                                    tracing::info!(
                                        target: "audio.win.init",
                                        label,
                                        "loopback device invalidated — restarting on new endpoint"
                                    );
                                    should_retry = true;
                                } else {
                                    tracing::warn!(
                                        event = "audio.win.device.disconnect",
                                        label,
                                        hresult = format!("{:#010x}", hresult),
                                        error = %e,
                                        "GetNextPacketSize failed — device disconnected"
                                    );
                                }
                                break;
                            }
                        };

                        if next == 0 {
                            // Loopback can go silent when audio is rerouted
                            // to a newly-connected Bluetooth device while
                            // we're still bound to the old render endpoint.
                            // The old endpoint stays valid (no DEVICE_INVALIDATED)
                            // but no app renders to it, so GetNextPacketSize
                            // returns 0 indefinitely. Detect this and restart.
                            if loopback {
                                silence_ticks += 1;
                                if silence_ticks >= 300 {
                                    // 3s at 10ms per tick
                                    tracing::info!(
                                        target: "audio.win.init",
                                        label,
                                        "loopback endpoint silent for 3s — restarting on current default"
                                    );
                                    should_retry = true;
                                    break;
                                }
                            }
                            std::thread::sleep(std::time::Duration::from_millis(10));
                            continue;
                        }
                        silence_ticks = 0;

                        let mut data: *mut u8 = std::ptr::null_mut();
                        let mut frames: u32 = 0;
                        let mut buf_flags: u32 = 0;

                        if let Err(e) =
                            capture.GetBuffer(&mut data, &mut frames, &mut buf_flags, None, None)
                        {
                            let hresult = e.code().0 as u32;
                            if hresult == AUDCLNT_E_DEVICE_INVALIDATED {
                                tracing::info!(
                                    target: "audio.win.init",
                                    label,
                                    "loopback device invalidated — restarting on new endpoint"
                                );
                                should_retry = true;
                            } else {
                                tracing::warn!(
                                    event = "audio.win.device.disconnect",
                                    label,
                                    hresult = format!("{:#010x}", hresult),
                                    error = %e,
                                    "GetBuffer failed — device disconnected"
                                );
                            }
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

                        // Accumulate for per-second diagnostic aggregate.
                        frame_count += frames as u64;
                        if !pcm.is_empty() {
                            rms_sq_acc += pcm.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>();
                        }
                        let log_now = std::time::Instant::now();
                        if log_now.duration_since(last_frame_log).as_secs_f32() >= 1.0 {
                            let rms = if frame_count > 0 {
                                (rms_sq_acc / frame_count as f64).sqrt() as f32
                            } else {
                                0.0
                            };
                            let evt = if loopback {
                                "audio.win.loopback.frame"
                            } else {
                                "audio.win.mic.frame"
                            };
                            tracing::debug!(
                                event = evt,
                                label,
                                frames = frame_count,
                                rms,
                                "1s audio aggregate"
                            );
                            frame_count = 0;
                            rms_sq_acc = 0.0;
                            last_frame_log = log_now;

                            // Detect stale endpoint delivering silent buffers.
                            // When audio is rerouted (e.g. Bluetooth connect),
                            // the old endpoint may keep sending zero-valued
                            // packets for seconds before transitioning to
                            // next==0. Five consecutive zero-RMS seconds during
                            // a loopback that should be capturing call audio is
                            // a strong signal the endpoint is stale.
                            if loopback {
                                if rms == 0.0 {
                                    zero_rms_seconds += 1;
                                    if zero_rms_seconds >= 5 {
                                        tracing::info!(
                                            target: "audio.win.init",
                                            label,
                                            seconds = zero_rms_seconds,
                                            "loopback zero-RMS for 5s — restarting on current default"
                                        );
                                        should_retry = true;
                                        break;
                                    }
                                } else {
                                    zero_rms_seconds = 0;
                                }
                            }
                        }

                        if !pcm.is_empty() {
                            let _ = chunk_tx.try_send(AudioChunk {
                                pcm,
                                sample_rate: 16_000,
                                channel: channel_tag,
                            });
                        }
                    }

                    let _ = audio_client.Stop();

                    if should_retry {
                        // Track silence-triggered vs error-triggered retries.
                        if silence_ticks >= 300 {
                            silence_retries += 1;
                        } else {
                            silence_retries = 0;
                        }

                        if silence_retries > 2 {
                            // Restarted twice on silent endpoints — escalate
                            // to the full fallback chain.
                            tracing::warn!(
                                target: "audio.win.init",
                                label,
                                retries = silence_retries,
                                "loopback still silent after restarts — escalating to fallback"
                            );
                            if !using_fallback_role {
                                if let Some(fb_role) = fallback_mmdevice_role {
                                    tracing::warn!(
                                        target: "audio.win.init",
                                        label,
                                        "trying fallback WASAPI role after persistent silence"
                                    );
                                    current_mmdevice_role = fb_role;
                                    using_fallback_role = true;
                                    silence_retries = 0;
                                    std::thread::sleep(std::time::Duration::from_millis(300));
                                    continue 'retry;
                                }
                            }
                            // All WASAPI roles exhausted — try cpal
                            tracing::warn!(
                                target: "audio.win.init",
                                label,
                                "all WASAPI roles exhausted after persistent silence — falling back to cpal"
                            );
                            match spawn_cpal_loopback_or_mic(chunk_tx.clone(), loopback) {
                                Ok(cpal_stop_tx) => {
                                    tracing::info!(
                                        target: "audio.win.init",
                                        label,
                                        "cpal fallback active after persistent silence"
                                    );
                                    let _ = stop_rx.recv();
                                    let _ = cpal_stop_tx.send(());
                                }
                                Err(cpal_err) => {
                                    tracing::error!(
                                        target: "audio.win.init",
                                        label,
                                        error = %cpal_err,
                                        "cpal fallback also failed — audio capture lost"
                                    );
                                }
                            }
                            break 'retry;
                        }

                        // Brief pause so the new default endpoint has time to
                        // register with Windows before we re-enumerate.
                        std::thread::sleep(std::time::Duration::from_millis(300));
                        continue 'retry;
                    } else {
                        tracing::info!("{label} capture stopped");
                        break 'retry;
                    }
                }
            }
        }
    });

    let msg = err_rx
        .recv()
        .unwrap_or_else(|_| format!("{label} thread died before reporting status"));
    if !msg.is_empty() {
        anyhow::bail!(msg);
    }
    tracing::info!("{label} capture started");
    Ok(stop_tx)
}

// ── cpal loopback / fallback mic ──────────────────────────────────────────────

fn spawn_cpal_loopback_or_mic(
    chunk_tx: Sender<AudioChunk>,
    loopback: bool,
) -> Result<std_mpsc::Sender<()>> {
    let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
    let (err_tx, err_rx) = std_mpsc::channel::<String>();
    // quit_rx fires on either an explicit stop() or a device error callback,
    // whichever comes first. Without this, a device-removed error silently
    // kills the stream while the thread blocks forever on stop_rx.recv().
    let (quit_tx, quit_rx) = std_mpsc::channel::<()>();

    std::thread::spawn(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        // Forward explicit stop → quit so both paths share one wait below.
        let quit_tx_stop = quit_tx.clone();
        std::thread::spawn(move || {
            let _ = stop_rx.recv();
            let _ = quit_tx_stop.send(());
        });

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
            move |err| {
                tracing::error!(
                    target: "audio.win.device",
                    error = %err,
                    "cpal stream error — device disconnected, stopping loopback"
                );
                let _ = quit_tx.send(());
            },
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
        let _ = quit_rx.recv();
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
            (false, false) => {
                tracing::error!(target: "audio.win.init", "WASAPI init failed: all audio capture sources exhausted");
                anyhow::bail!("all audio capture sources failed")
            }
        };

        Ok(StartedAudio {
            mono_reason: None,
            rx: chunk_rx,
            layout,
            input_device_name: None,
            output_device_name: None,
            capture_path: None,
        })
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

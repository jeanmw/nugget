use anyhow::{Context, Result};
use async_trait::async_trait;
use std::io::Read as _;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc::{self, Sender};

use super::{AudioChannel, AudioChunk, AudioLayout, AudioSource, MonoReason, StartedAudio};

pub struct MacOSAudioSource {
    child: Option<Child>,
    mic_stop_tx: Option<std_mpsc::Sender<()>>,
    /// The voice-processed mic helper subprocess (macOS AEC). None when the
    /// raw cpal mic fallback is in use.
    mic_child: Option<Child>,
    /// Current synced-capture helper child. Shared with the supervisor thread
    /// that respawns it if its stream dies mid-session — the slot doubles as
    /// the shutdown protocol: whoever intends the helper to die (stop(), the
    /// no-first-frame fallback) TAKES the child out before killing it, so a
    /// supervisor that hits EOF and finds the slot empty knows the death was
    /// deliberate and exits instead of respawning.
    synced_child: std::sync::Arc<std::sync::Mutex<Option<Child>>>,
}

impl Default for MacOSAudioSource {
    fn default() -> Self {
        Self {
            child: None,
            mic_stop_tx: None,
            mic_child: None,
            synced_child: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }
}

impl MacOSAudioSource {
    pub fn new() -> Self {
        Self::default()
    }

    /// Locate the nugget-audio-capture binary.
    pub(crate) fn find_helper_binary() -> Option<std::path::PathBuf> {
        // 1. Next to the running binary (bundled app)
        if let Ok(exe) = std::env::current_exe() {
            let sibling = exe.parent().unwrap().join("nugget-audio-capture");
            if sibling.exists() {
                return Some(sibling);
            }
        }
        // 2. In the helpers build directory (dev)
        let dev_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("helpers/audio-capture/.build/release/nugget-audio-capture");
        if dev_path.exists() {
            return Some(dev_path);
        }
        None
    }

    /// Non-prompting mic-permission probe. Runs the helper in
    /// `--check-mic-permission` mode (it queries AVCaptureDevice without
    /// prompting or starting capture) and returns the AVAuthorizationStatus
    /// rawValue: 0 notDetermined, 1 restricted, 2 denied, 3 authorized.
    /// `None` if the helper can't be found / run.
    pub(crate) fn mic_permission_status() -> Option<i32> {
        let binary = Self::find_helper_binary()?;
        let output = std::process::Command::new(&binary)
            .arg("--check-mic-permission")
            .output()
            .ok()?;
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<i32>()
            .ok()
    }

    /// Spawn the Swift helper and pipe its PCM into `chunk_tx` tagged as SystemOutput.
    async fn start_system_audio_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        let binary = Self::find_helper_binary().context("nugget-audio-capture binary not found")?;

        tracing::info!("launching audio helper: {}", binary.display());

        let mut child = Command::new(&binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn audio helper")?;

        let stdout = child.stdout.take().context("no stdout from helper")?;
        let stderr = child.stderr.take().context("no stderr from helper")?;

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
                let _ = ready_tx.send(Err(anyhow::anyhow!(
                    "audio helper exited without reporting status"
                )));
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

        // Read stdout in a blocking thread — raw f32 PCM bytes. Signals
        // `first_audio_tx` on the first non-empty frame so the readiness gate
        // below can tell a live tap from a silently-dead one.
        let (first_audio_tx, first_audio_rx) = std_mpsc::channel::<()>();
        std::thread::spawn(move || {
            let mut reader = std::io::BufReader::with_capacity(16 * 1024, stdout);
            let mut buf = [0u8; 4 * 1024]; // 1024 f32 samples
            let mut signaled_first = false;
            let mut dropped_frames: u64 = 0;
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

                if !signaled_first {
                    signaled_first = true;
                    let _ = first_audio_tx.send(());
                }

                // Full != dead: this channel backs up transiently while the
                // session is still connecting its transcription stream (the
                // forwarder that drains it spawns after connect). Treating
                // Full as receiver-dropped permanently killed the system-
                // audio stream ~2s into a session whenever connect outlasted
                // the channel's headroom — the mic path already dropped-and-
                // continued, which is why such sessions looked healthy while
                // the other side silently vanished (2026-07-15 dogfood;
                // likely the long-standing silent-tap culprit). Drop the
                // frame on Full; exit only when the receiver is gone.
                match chunk_tx.try_send(AudioChunk {
                    pcm,
                    sample_rate: target_rate,
                    channel: AudioChannel::SystemOutput,
                }) {
                    Ok(()) => {}
                    Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                        dropped_frames += 1;
                        if dropped_frames == 1 || dropped_frames % 100 == 0 {
                            tracing::warn!(
                                dropped_frames,
                                "system-audio channel full; dropping frame (receiver still alive)"
                            );
                        }
                    }
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break,
                }
            }
            tracing::info!("audio helper stdout reader exited");
        });

        // Readiness gate. SAMPLE_RATE only proves the tap *started*, not that it
        // delivers audio: a silently-dead tap (stale Screen-Recording grant, a
        // routing/Space quirk, the activation-policy hazard the helper
        // documents) starts but produces pure silence, which today becomes a
        // fake-stereo call with the remote party missing from the transcript.
        // Wait for the first actual frame before declaring the system channel
        // live; if it never comes, fail so `start()` falls back to mic-only
        // mono + diarization instead.
        //
        // ScreenCaptureKit streams audio buffers continuously once the tap is
        // live (silence included), so a healthy tap signals within ~100ms and
        // adds no meaningful start latency; the generous timeout only delays the
        // (rare) dead-tap fallback path. This relies on that continuous-delivery
        // behaviour — validate on a real macOS call before moving the version
        // floor (the merged channel-health watchdog logs confirm it in the wild).
        const FIRST_AUDIO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
        match first_audio_rx.recv_timeout(FIRST_AUDIO_TIMEOUT) {
            Ok(()) => {
                tracing::info!("system audio confirmed flowing");
                self.child = Some(child);
                Ok(())
            }
            Err(_) => {
                tracing::warn!(
                    event = "audio.mac.system_channel.no_first_frame",
                    timeout_secs = FIRST_AUDIO_TIMEOUT.as_secs(),
                    "system-audio tap started but delivered no frames — falling back to mic-only"
                );
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("system audio tap delivered no frames within {FIRST_AUDIO_TIMEOUT:?}")
            }
        }
    }

    /// Spawn microphone capture into `chunk_tx` tagged as Microphone.
    ///
    /// Prefers the Swift helper's **voice-processed mic** (Apple OS-level AEC:
    /// cancels speaker playback / echo out of the mic — the same thing Windows
    /// gets from the eCommunications endpoint, and what makes the founder
    /// channel clean on laptop speakers). Falls back to the raw cpal mic if the
    /// helper is missing or voice processing fails to start, so a session never
    /// loses the founder's audio.
    fn start_mic_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        if capture_forces_raw_mic() {
            tracing::warn!("mic: NUGGET_CAPTURE_RAW_MIC set — using RAW cpal mic (AEC spike capture)");
            return self.start_cpal_mic_into(chunk_tx);
        }
        match self.start_voice_processed_mic_into(chunk_tx.clone()) {
            Ok(()) => {
                tracing::info!("mic: voice-processed capture active (OS echo cancellation)");
                Ok(())
            }
            Err(e) => {
                tracing::warn!(
                    "mic: voice-processed capture unavailable ({e}); falling back to raw cpal mic"
                );
                self.start_cpal_mic_into(chunk_tx)
            }
        }
    }

    /// Spawn the Swift helper in `--mic` mode and pipe its echo-cancelled PCM
    /// into `chunk_tx` as Microphone chunks, resampled to 16 kHz.
    fn start_voice_processed_mic_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        let binary = Self::find_helper_binary().context("nugget-audio-capture binary not found")?;

        let mut child = Command::new(&binary)
            .arg("--mic")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn voice-processed mic helper")?;

        let stdout = child.stdout.take().context("no stdout from mic helper")?;
        let stderr = child.stderr.take().context("no stderr from mic helper")?;

        let (ready_tx, ready_rx) = std_mpsc::channel::<Result<u32>>();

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
                tracing::info!("[mic-helper] {}", line);
            }
            if !sent_ready {
                let _ = ready_tx.send(Err(anyhow::anyhow!(
                    "mic helper exited without reporting status"
                )));
            }
        });

        let sample_rate = ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| anyhow::anyhow!("timeout waiting for mic helper to start"))??;

        tracing::info!("voice-processed mic started, sample_rate={sample_rate}");
        let ratio = sample_rate as f64 / 16_000.0;
        let needs_resample = (ratio - 1.0).abs() > 0.001;

        std::thread::spawn(move || {
            let mut reader = std::io::BufReader::with_capacity(16 * 1024, stdout);
            let mut buf = [0u8; 4 * 1024];
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) => {
                        tracing::debug!("mic helper stdout read error: {e}");
                        break;
                    }
                };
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
                // Full != dead: the channel backs up while the session is still
                // connecting its transcription stream; drop the frame rather
                // than tearing the mic down. Exit only when the receiver's gone.
                match chunk_tx.try_send(AudioChunk {
                    pcm,
                    sample_rate: 16_000,
                    channel: AudioChannel::Microphone,
                }) {
                    Ok(()) => {}
                    Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {}
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break,
                }
            }
            tracing::info!("voice-processed mic reader exited");
        });

        self.mic_child = Some(child);
        Ok(())
    }

    /// Spawn cpal microphone capture into `chunk_tx` tagged as Microphone.
    fn start_cpal_mic_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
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

            tracing::info!("mic device: {:?}", device.name());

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

            tracing::info!(
                "mic input: {}Hz, {} ch (will resample to 16kHz)",
                native_rate,
                channels
            );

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

            tracing::info!("mic capture started");
            let _ = err_tx.send(String::new());

            let _ = stop_rx.recv();
            drop(stream);
            tracing::info!("mic capture stopped");
        });

        let msg = err_rx
            .recv()
            .unwrap_or_else(|_| "audio thread died before reporting status".into());

        if !msg.is_empty() {
            anyhow::bail!(msg);
        }

        self.mic_stop_tx = Some(stop_tx);
        Ok(())
    }

    /// Mic-only capture for practice sessions: the counterpart is our own
    /// synthesized audio, injected as text — its playback must never be
    /// captured (structural absence), so the ScreenCaptureKit helper is
    /// not spawned. Also means practice needs no Screen Recording
    /// permission. Forced `Mono` layout.
    pub async fn start_mic_only(&mut self) -> Result<StartedAudio> {
        let (chunk_tx, chunk_rx) = mpsc::channel::<AudioChunk>(256);
        self.start_mic_into(chunk_tx)?;
        tracing::info!("audio layout: mono (mic only — practice)");
        Ok(StartedAudio {
            rx: chunk_rx,
            layout: AudioLayout::Mono,
            mono_reason: None,
            input_device_name: None,
            output_device_name: None,
            capture_path: None,
        })
    }

    /// Whether the single-clock ScreenCaptureKit + streaming-AEC3 path can run:
    /// Apple-Silicon build (AEC3 dep is arm64-only), macOS 15+ (the SCStream
    /// `.microphone` output type this depends on), and the helper present.
    /// Runtime OS check via `sw_vers`; failure to read it disqualifies (fail to
    /// the proven VPIO/system path rather than guess).
    ///
    /// Only called from the aarch64 synced-capture branch in `start()`, so
    /// gate the definition too — otherwise the x86_64 slice of the universal
    /// build sees it as unreferenced and warns `dead_code`.
    #[cfg(target_arch = "aarch64")]
    fn synced_capture_eligible() -> bool {
        synced_eligible_for(
            cfg!(target_arch = "aarch64"),
            std::process::Command::new("sw_vers")
                .arg("-productVersion")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| macos_major_from(s.trim())),
            Self::find_helper_binary().is_some(),
        )
    }

    /// Single-clock capture: one SCStream delivers time-aligned mic + system
    /// buffers, streamed interleaved as `[mic0, sys0, mic1, sys1, ...]` f32 at
    /// 16 kHz. We deinterleave into paired 10 ms (160-sample) frames and run
    /// streaming AEC3 (system as far-end reference) to clean speaker echo out of
    /// the mic — the software equivalent of VPIO's OS-level AEC, but fed a
    /// sample-accurate reference. Emits cleaned `Microphone` + raw `SystemOutput`
    /// chunks. Fail-open throughout: any failure returns Err so `start()` falls
    /// back to the VPIO/system path, and the reader never drops founder audio.
    /// Spawn a `--synced-capture-stream` helper and complete its stderr
    /// handshake (SAMPLE_RATE line, 10s timeout, 16 kHz check). Used for the
    /// session's first helper AND for supervisor respawns after a mid-session
    /// stream death.
    #[cfg(target_arch = "aarch64")]
    fn spawn_synced_helper(
        binary: &std::path::Path,
    ) -> Result<(Child, std::process::ChildStdout)> {
        let mut child = Command::new(binary)
            .arg("--synced-capture-stream")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn synced-capture helper")?;

        let stdout = child.stdout.take().context("no stdout from synced helper")?;
        let stderr = child.stderr.take().context("no stderr from synced helper")?;

        let (ready_tx, ready_rx) = std_mpsc::channel::<Result<u32>>();

        // stderr reader: parse the SAMPLE_RATE handshake (same contract as the
        // mono modes), surface ERROR: lines, log the rest.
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
                tracing::info!("[synced-helper] {}", line);
            }
            if !sent_ready {
                let _ = ready_tx.send(Err(anyhow::anyhow!(
                    "synced helper exited without reporting status"
                )));
            }
        });

        let sample_rate = match ready_rx.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok(Ok(rate)) => rate,
            Ok(Err(e)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("timeout waiting for synced helper to start");
            }
        };

        // The AEC3 canceller and the 160-sample frame grid are fixed at 16 kHz
        // (the rate the helper hardcodes). A mismatch means an incompatible
        // helper build — bail so we fall back rather than feed AEC3 a bad grid.
        if sample_rate != 16_000 {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("synced helper reported sample_rate={sample_rate}, expected 16000");
        }

        Ok((child, stdout))
    }

    /// Take the current synced helper out of the shared slot and terminate it.
    /// Emptying the slot FIRST is load-bearing: it's how the supervisor tells
    /// a deliberate kill (slot already empty when it goes to reap) from a
    /// helper that died on its own (slot still holds the corpse → respawn).
    fn terminate_synced_child(slot: &std::sync::Mutex<Option<Child>>) {
        if let Some(mut child) = slot.lock().unwrap().take() {
            drop(child.stdin.take());
            match child.try_wait() {
                Ok(Some(_)) => {}
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
    }

    #[cfg(target_arch = "aarch64")]
    async fn start_synced_capture_into(
        &mut self,
        chunk_tx: Sender<AudioChunk>,
        bypass_aec: bool,
    ) -> Result<()> {
        use crate::audio::aec3::Aec3;

        let binary =
            Self::find_helper_binary().context("nugget-audio-capture binary not found")?;

        tracing::info!("launching synced-capture helper: {}", binary.display());

        let (child, stdout) = Self::spawn_synced_helper(&binary)?;
        tracing::info!("synced helper started, sample_rate=16000");
        *self.synced_child.lock().unwrap() = Some(child);

        // First-frame readiness gate, same philosophy as start_system_audio_into:
        // the handshake proves the stream started, not that it carries audio.
        let (first_audio_tx, first_audio_rx) = std_mpsc::channel::<()>();

        /// Why one helper's stdout stream ended.
        enum StreamEnd {
            /// The session is over (chunk receiver dropped) — never respawn.
            ReceiverClosed,
            /// EOF/read error: the helper died or was killed.
            Ended,
        }

        /// Drain one helper's stdout into paired 10 ms mic/sys frames until it
        /// ends. Returns why it ended and how many frames it emitted (the
        /// supervisor uses the count to reset its respawn budget after a
        /// healthy run).
        fn read_stream(
            stdout: &mut std::process::ChildStdout,
            aec: &mut Option<Aec3>,
            chunk_tx: &Sender<AudioChunk>,
            first_audio_tx: &mut Option<std_mpsc::Sender<()>>,
            dropped_frames: &mut u64,
        ) -> (StreamEnd, u64) {
            const SUB: usize = 160; // 16_000 / 100 -> one 10 ms sub-frame

            let mut reader = std::io::BufReader::with_capacity(16 * 1024, &mut *stdout);
            let mut buf = [0u8; 4 * 1024];
            // Bytes that didn't complete an interleaved stereo pair on the last
            // read (chunks arrive at arbitrary byte boundaries).
            let mut byte_rem: Vec<u8> = Vec::with_capacity(8);
            // Deinterleaved backlogs; grow in lockstep so a full mic frame
            // always has its paired system frame.
            let mut mic_acc: Vec<f32> = Vec::with_capacity(SUB * 8);
            let mut sys_acc: Vec<f32> = Vec::with_capacity(SUB * 8);
            let mut frames_emitted: u64 = 0;

            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => return (StreamEnd::Ended, frames_emitted), // EOF
                    Ok(n) => n,
                    Err(e) => {
                        tracing::debug!("synced helper stdout read error: {e}");
                        return (StreamEnd::Ended, frames_emitted);
                    }
                };

                // Peel off only complete interleaved stereo PAIRS (8 bytes: mic
                // f32 then system f32). Consuming whole pairs keeps mic/system
                // aligned across arbitrary read boundaries — a partial pair stays
                // in byte_rem for the next read.
                byte_rem.extend_from_slice(&buf[..n]);
                let consumed = deinterleave_pairs(&byte_rem, &mut mic_acc, &mut sys_acc);
                byte_rem.drain(0..consumed);

                // Emit every complete 10 ms frame we now have.
                while mic_acc.len() >= SUB {
                    let mic_frame: Vec<f32> = mic_acc.drain(0..SUB).collect();
                    let sys_frame: Vec<f32> = sys_acc.drain(0..SUB).collect();

                    let cleaned = match aec.as_mut() {
                        Some(a) => a.process_frame(&mic_frame, &sys_frame),
                        None => mic_frame,
                    };

                    frames_emitted += 1;
                    if let Some(tx) = first_audio_tx.take() {
                        let _ = tx.send(());
                    }

                    // Cleaned founder mic. Full != dead (see the note in
                    // start_system_audio_into): the channel backs up while the
                    // transcription stream connects; drop the frame rather than
                    // tear capture down. Exit only when the receiver is gone.
                    match chunk_tx.try_send(AudioChunk {
                        pcm: cleaned,
                        sample_rate: 16_000,
                        channel: AudioChannel::Microphone,
                    }) {
                        Ok(()) => {}
                        Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                            *dropped_frames += 1;
                            if *dropped_frames == 1 || *dropped_frames % 100 == 0 {
                                tracing::warn!(
                                    dropped_frames = *dropped_frames,
                                    "synced mic channel full; dropping frame (receiver still alive)"
                                );
                            }
                        }
                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                            return (StreamEnd::ReceiverClosed, frames_emitted)
                        }
                    }

                    // Raw system (prospect) frame — attribution is channel-based,
                    // so this side stays untouched by AEC.
                    match chunk_tx.try_send(AudioChunk {
                        pcm: sys_frame,
                        sample_rate: 16_000,
                        channel: AudioChannel::SystemOutput,
                    }) {
                        Ok(()) => {}
                        Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {}
                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                            return (StreamEnd::ReceiverClosed, frames_emitted)
                        }
                    }
                }
            }
        }

        // Supervisor: reads the current helper until its stream ends, and
        // respawns it if it died mid-session (the helper self-heals route
        // changes by rebuilding its SCStream, but exits(1) if that rebuild
        // fails — a fresh process binding to the new default input is the
        // second line of defense). Dogfood 2026-07-21: without this, a helper
        // whose bound input device disappeared went silent forever with the
        // session still looking alive.
        let slot = self.synced_child.clone();
        let supervisor_binary = binary.clone();
        std::thread::spawn(move || {
            // One persistent adaptive canceller for the whole session,
            // constructed inside this thread so its non-Send processor never
            // crosses a thread boundary; reused across respawns. Fail-open: if
            // init fails, forward the raw mic (bypass) rather than losing the
            // founder channel.
            let mut aec = if bypass_aec {
                None
            } else {
                match Aec3::new(16_000) {
                    Ok(a) => Some(a),
                    Err(e) => {
                        tracing::warn!("AEC3 init failed ({e}); forwarding raw mic (bypass)");
                        None
                    }
                }
            };

            let mut stdout = stdout;
            let mut first_audio_tx = Some(first_audio_tx);
            let mut dropped_frames: u64 = 0;
            let mut failed_attempts: u32 = 0;

            loop {
                let (end, frames) = read_stream(
                    &mut stdout,
                    &mut aec,
                    &chunk_tx,
                    &mut first_audio_tx,
                    &mut dropped_frames,
                );

                match end {
                    StreamEnd::ReceiverClosed => {
                        Self::terminate_synced_child(&slot);
                        break;
                    }
                    StreamEnd::Ended => {
                        if chunk_tx.is_closed() {
                            Self::terminate_synced_child(&slot);
                            break;
                        }
                        // A deliberate kill (stop(), no-first-frame fallback)
                        // empties the slot before terminating — an empty slot
                        // means this EOF was intended, so exit quietly instead
                        // of resurrecting a helper nobody wants.
                        let Some(mut dead) = slot.lock().unwrap().take() else {
                            break;
                        };
                        let _ = dead.kill();
                        let _ = dead.wait();

                        // ≥5s of delivered audio counts as a healthy run —
                        // reset the budget so a long call surviving several
                        // isolated deaths doesn't exhaust it.
                        if frames >= 500 {
                            failed_attempts = 0;
                        }
                        failed_attempts += 1;
                        if failed_attempts > 3 {
                            tracing::error!(
                                event = "audio.mac.synced_capture.respawn_exhausted",
                                attempts = failed_attempts - 1,
                                "synced helper kept dying; giving up on capture for this session"
                            );
                            break;
                        }
                        tracing::warn!(
                            event = "audio.mac.synced_capture.respawn",
                            attempt = failed_attempts,
                            frames_last_stream = frames,
                            "synced helper stream ended mid-session; respawning"
                        );
                        match Self::spawn_synced_helper(&supervisor_binary) {
                            Ok((child, new_stdout)) => {
                                *slot.lock().unwrap() = Some(child);
                                stdout = new_stdout;
                            }
                            Err(e) => {
                                tracing::error!(
                                    event = "audio.mac.synced_capture.respawn_failed",
                                    error = %e,
                                    "synced helper respawn failed; capture is down for this session"
                                );
                                break;
                            }
                        }
                    }
                }
            }
            tracing::info!("synced capture supervisor exited");
        });

        const FIRST_AUDIO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
        match first_audio_rx.recv_timeout(FIRST_AUDIO_TIMEOUT) {
            Ok(()) => {
                tracing::info!("synced capture confirmed flowing");
                Ok(())
            }
            Err(_) => {
                tracing::warn!(
                    event = "audio.mac.synced_capture.no_first_frame",
                    timeout_secs = FIRST_AUDIO_TIMEOUT.as_secs(),
                    "synced capture started but delivered no frames — falling back to VPIO/system path"
                );
                // Taking the child out of the slot BEFORE the supervisor reaps
                // it tells the supervisor this death is deliberate (no respawn)
                // — critical here, since the caller falls back to the VPIO path
                // on the same chunk channel and a respawned helper would mean
                // two capture paths feeding one session.
                Self::terminate_synced_child(&self.synced_child);
                anyhow::bail!("synced capture delivered no frames within {FIRST_AUDIO_TIMEOUT:?}")
            }
        }
    }

    pub(crate) fn current_default_device_names() -> (Option<String>, Option<String>) {
        use cpal::traits::{DeviceTrait, HostTrait};

        let host = cpal::default_host();
        let input = host
            .default_input_device()
            .and_then(|device| device.name().ok());
        let output = host
            .default_output_device()
            .and_then(|device| device.name().ok());
        (input, output)
    }
}

/// True when a truthy value is present. Split from `capture_forces_raw_mic`
/// so the parse rule is unit-testable without touching the process env.
fn raw_mic_env_truthy(v: Option<&str>) -> bool {
    matches!(v, Some("1") | Some("true") | Some("TRUE") | Some("yes"))
}

/// The AEC spike needs the raw (echo-contaminated) mic, not VPIO's
/// pre-cleaned one. Dev-only; the shipped path never sets this.
fn capture_forces_raw_mic() -> bool {
    raw_mic_env_truthy(std::env::var("NUGGET_CAPTURE_RAW_MIC").ok().as_deref())
}

/// Heuristic: only the built-in / external *speaker* routes create an acoustic
/// echo path into the mic. Headphone/earbud routes don't, so AEC should be
/// bypassed there. Conservative: unknown names are treated as speakers (AEC on)
/// — a missed bypass only spends CPU, while a wrong bypass would leak echo.
///
/// Only reachable from the aarch64 synced-capture branch — see
/// `synced_capture_eligible`'s cfg note.
#[cfg(target_arch = "aarch64")]
fn output_route_is_headphones(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("airpod") || n.contains("headphone") || n.contains("earbud") || n.contains("beats")
}

/// Queries the current default output device name and classifies it. `None`
/// (no default output device resolvable) falls to the conservative "not
/// headphones" default so AEC stays on.
#[cfg(target_arch = "aarch64")]
fn output_is_headphones() -> bool {
    let (_input, output) = MacOSAudioSource::current_default_device_names();
    output
        .map(|n| output_route_is_headphones(&n))
        .unwrap_or(false)
}

/// Parse the major version from an `sw_vers -productVersion` style string.
#[cfg(target_arch = "aarch64")]
fn macos_major_from(v: &str) -> Option<u32> {
    v.split('.').next()?.parse().ok()
}

/// Pure predicate, separated for unit testing. `is_aarch64` = build arch;
/// `macos_major` = runtime OS major; `helper_present` = synced helper found.
#[cfg(target_arch = "aarch64")]
fn synced_eligible_for(is_aarch64: bool, macos_major: Option<u32>, helper_present: bool) -> bool {
    is_aarch64 && helper_present && matches!(macos_major, Some(m) if m >= 15)
}

/// Deinterleave the leading COMPLETE stereo pairs from an accumulated byte
/// buffer of interleaved f32 samples (`[mic0, sys0, mic1, sys1, ...]`, 8 bytes
/// per pair: mic f32 then system f32). Appends mic samples to `mic_out` and
/// system samples to `sys_out` in lockstep, and returns the number of bytes
/// consumed — the caller drains that many and keeps any trailing partial pair
/// for the next read (so mic/system stay sample-aligned across read boundaries).
///
/// The `even → mic, odd → system` mapping here is the single place a silent
/// channel swap would reverse founder/remote attribution — hence the dedicated
/// unit test below. Extracted from the synced-capture reader for exactly that.
#[cfg(target_arch = "aarch64")]
fn deinterleave_pairs(bytes: &[u8], mic_out: &mut Vec<f32>, sys_out: &mut Vec<f32>) -> usize {
    let pairs = bytes.len() / 8;
    for p in 0..pairs {
        let b = p * 8;
        mic_out.push(f32::from_le_bytes([
            bytes[b],
            bytes[b + 1],
            bytes[b + 2],
            bytes[b + 3],
        ]));
        sys_out.push(f32::from_le_bytes([
            bytes[b + 4],
            bytes[b + 5],
            bytes[b + 6],
            bytes[b + 7],
        ]));
    }
    pairs * 8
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

#[cfg(test)]
mod capture_raw_mic_tests {
    use super::raw_mic_env_truthy;

    #[test]
    fn parses_truthy_env_values() {
        assert!(raw_mic_env_truthy(Some("1")));
        assert!(raw_mic_env_truthy(Some("true")));
        assert!(!raw_mic_env_truthy(Some("0")));
        assert!(!raw_mic_env_truthy(Some("")));
        assert!(!raw_mic_env_truthy(None));
    }
}

// Both test modules below exercise aarch64-only fns (see the cfg note on
// `synced_capture_eligible`), so they only compile where those fns exist.
#[cfg(all(test, target_arch = "aarch64"))]
mod output_route_tests {
    use super::*;
    #[test]
    fn classifies_builtin_speakers_as_not_headphones() {
        assert!(!output_route_is_headphones("MacBook Pro Speakers"));
        assert!(!output_route_is_headphones("Studio Display Speakers")); // external speakers still echo
        assert!(output_route_is_headphones("AirPods Pro"));
        assert!(output_route_is_headphones("Jean's AirPods"));
        assert!(output_route_is_headphones("External Headphones"));
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod synced_eligibility_tests {
    use super::*;

    #[test]
    fn parses_macos_major_version() {
        assert_eq!(macos_major_from("15.4.1"), Some(15));
        assert_eq!(macos_major_from("14.7"), Some(14));
        assert_eq!(macos_major_from("26.0"), Some(26));
        assert_eq!(macos_major_from("garbage"), None);
    }

    #[test]
    fn eligible_requires_macos_15_plus() {
        assert!(synced_eligible_for(true, Some(15), true));
        assert!(synced_eligible_for(true, Some(26), true));
        assert!(!synced_eligible_for(true, Some(14), true)); // too old
        assert!(!synced_eligible_for(false, Some(15), true)); // not aarch64
        assert!(!synced_eligible_for(true, None, true)); // unknown version
        assert!(!synced_eligible_for(true, Some(15), false)); // helper missing
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod deinterleave_tests {
    use super::*;

    fn pair_bytes(mic: f32, sys: f32) -> Vec<u8> {
        let mut b = Vec::with_capacity(8);
        b.extend_from_slice(&mic.to_le_bytes());
        b.extend_from_slice(&sys.to_le_bytes());
        b
    }

    /// The load-bearing invariant: mic (even f32) lands in `mic_out`, system
    /// (odd f32) in `sys_out` — NOT swapped. A reversed mapping (which would
    /// silently invert founder/remote attribution on every call) fails here.
    #[test]
    fn splits_mic_even_system_odd_not_swapped() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&pair_bytes(0.25, -0.25));
        bytes.extend_from_slice(&pair_bytes(0.5, -0.5));
        let mut mic = Vec::new();
        let mut sys = Vec::new();
        let consumed = deinterleave_pairs(&bytes, &mut mic, &mut sys);
        assert_eq!(consumed, 16, "2 pairs * 8 bytes");
        assert_eq!(mic, vec![0.25, 0.5], "mic is the EVEN f32");
        assert_eq!(sys, vec![-0.25, -0.5], "system is the ODD f32");
    }

    /// A trailing partial pair (<8 bytes) must NOT be consumed — it stays for
    /// the next read, keeping mic/system aligned across arbitrary read splits.
    #[test]
    fn leaves_trailing_partial_pair_unconsumed() {
        let mut bytes = pair_bytes(1.0, -1.0);
        bytes.extend_from_slice(&[0u8; 5]); // partial next pair
        let mut mic = Vec::new();
        let mut sys = Vec::new();
        let consumed = deinterleave_pairs(&bytes, &mut mic, &mut sys);
        assert_eq!(consumed, 8, "only the one complete pair");
        assert_eq!(mic, vec![1.0]);
        assert_eq!(sys, vec![-1.0]);
        assert_eq!(bytes.len() - consumed, 5, "5 partial bytes remain");
    }

    /// Fewer than one full pair consumes nothing.
    #[test]
    fn partial_only_consumes_nothing() {
        let bytes = vec![0u8; 7];
        let mut mic = Vec::new();
        let mut sys = Vec::new();
        assert_eq!(deinterleave_pairs(&bytes, &mut mic, &mut sys), 0);
        assert!(mic.is_empty() && sys.is_empty());
    }
}

#[async_trait]
impl AudioSource for MacOSAudioSource {
    async fn start(&mut self) -> Result<StartedAudio> {
        let (chunk_tx, chunk_rx) = mpsc::channel::<AudioChunk>(256);

        // Preferred macOS 15+ arm64 path: one SCStream clocks mic + system
        // together, and streaming AEC3 cleans speaker echo out of the mic using
        // the sample-accurate system reference. Any failure falls through to the
        // proven VPIO/system path below.
        #[cfg(target_arch = "aarch64")]
        if Self::synced_capture_eligible() {
            // Headphone/earbud routes have no acoustic echo path into the mic,
            // so AEC would just spend CPU for nothing — bypass it there.
            let bypass = output_is_headphones();
            match self
                .start_synced_capture_into(chunk_tx.clone(), bypass)
                .await
            {
                Ok(()) => {
                    // Drop our extra sender so the receiver closes when the
                    // reader thread's clone exits.
                    drop(chunk_tx);
                    tracing::info!(
                        bypass_aec = bypass,
                        "audio layout: stereo (single-clock SCK + AEC3)"
                    );
                    let (input_device_name, output_device_name) =
                        Self::current_default_device_names();
                    tracing::info!(
                        input_device_name = input_device_name.as_deref().unwrap_or("unknown"),
                        output_device_name = output_device_name.as_deref().unwrap_or("unknown"),
                        "default audio devices"
                    );
                    return Ok(StartedAudio {
                        rx: chunk_rx,
                        layout: AudioLayout::StereoMicSystem,
                        input_device_name,
                        output_device_name,
                        mono_reason: None,
                        capture_path: Some(if bypass {
                            crate::telemetry::events::CapturePath::SyncedAec3HeadphoneBypass
                        } else {
                            crate::telemetry::events::CapturePath::SyncedAec3
                        }),
                    });
                }
                Err(e) => {
                    tracing::warn!("synced capture failed ({e}); falling back to VPIO/system path");
                }
            }
        }

        // System audio via ScreenCaptureKit (Swift helper). Required for "both sides
        // of the call" capture; when it fails (unsigned binary, missing permission,
        // etc.) we still try mic-only as a degraded mono fallback.
        let system_ok = match self.start_system_audio_into(chunk_tx.clone()).await {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("system audio capture failed: {e}");
                false
            }
        };

        // Microphone (voice-processed helper preferred, raw cpal fallback).
        // Runs alongside system audio so the transcriber receives mic (founder)
        // + system (prospect) with clean per-channel attribution.
        let mic_ok = match self.start_mic_into(chunk_tx.clone()) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("mic capture failed: {e}");
                false
            }
        };

        // Drop our extra sender clone so the receiver closes when both tasks exit.
        drop(chunk_tx);

        let (layout, mono_reason) = match (system_ok, mic_ok) {
            (true, true) => {
                tracing::info!("audio layout: stereo (mic + system)");
                (AudioLayout::StereoMicSystem, None)
            }
            (true, false) => {
                tracing::info!("audio layout: mono (system audio only)");
                (AudioLayout::Mono, Some(MonoReason::MicFailed))
            }
            (false, true) => {
                // Distinguish "user hasn't granted Screen Recording" (actionable,
                // and the only cause with a fix the user can apply) from a helper
                // spawn failure or a tap that never delivered frames. Both arrive
                // here as `system_ok == false`, and until now both were reported
                // as the permission case.
                let denied = !crate::meeting_detector::window_scan_macos::
                    screen_recording_permission_granted();
                let reason = if denied {
                    MonoReason::ScreenRecordingDenied
                } else {
                    MonoReason::SystemAudioFailed
                };
                tracing::warn!(?reason, "audio layout: mono (mic only)");
                (AudioLayout::Mono, Some(reason))
            }
            (false, false) => {
                anyhow::bail!("both system audio and microphone capture failed");
            }
        };

        let (input_device_name, output_device_name) = Self::current_default_device_names();
        tracing::info!(
            input_device_name = input_device_name.as_deref().unwrap_or("unknown"),
            output_device_name = output_device_name.as_deref().unwrap_or("unknown"),
            "default audio devices"
        );

        Ok(StartedAudio {
            rx: chunk_rx,
            layout,
            mono_reason,
            input_device_name,
            output_device_name,
            capture_path: Some(crate::telemetry::events::CapturePath::Legacy),
        })
    }

    async fn stop(&mut self) {
        // Stop the synced-capture helper if active. Taking it out of the
        // shared slot before killing is what tells the supervisor thread this
        // is a deliberate stop (exit) rather than a mid-session death
        // (respawn) — see terminate_synced_child.
        let had_synced = self.synced_child.lock().unwrap().is_some();
        Self::terminate_synced_child(&self.synced_child);
        if had_synced {
            tracing::info!("audio helper process stopped");
        }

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

        // Stop the voice-processed mic helper if active
        if let Some(mut child) = self.mic_child.take() {
            drop(child.stdin.take());
            match child.try_wait() {
                Ok(Some(_)) => {}
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            tracing::info!("voice-processed mic helper stopped");
        }

        // Stop cpal mic if active (fallback path)
        if let Some(tx) = self.mic_stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::Receiver;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AudioChannel {
    SystemOutput,
    Microphone,
}

#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub pcm: Vec<f32>,
    pub sample_rate: u32,
    pub channel: AudioChannel,
}

/// Describes how many physical streams the source produces, which in turn
/// decides the Deepgram URL (multichannel vs mono+diarize) and how utterances
/// get attributed to founder vs prospect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioLayout {
    /// Single mixed mono stream — rely on Deepgram voice diarization.
    Mono,
    /// Two independent streams: microphone (founder) + system output (prospect).
    /// The forwarder interleaves them into L/R for Deepgram; channel index
    /// maps directly to speaker with no voice clustering needed.
    StereoMicSystem,
}

/// Why a live session degraded to a single channel. `audio_layout == Mono`
/// alone can't distinguish these, and they need different user-facing copy:
/// only `ScreenRecordingDenied` is something the user can act on, and
/// `MicFailed` is the *inverse* failure (we captured them, not you), where
/// the "recording your side only" wording would be exactly backwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonoReason {
    /// System audio unavailable because macOS Screen Recording isn't granted.
    ScreenRecordingDenied,
    /// System audio failed despite permission — helper spawn failure, or the
    /// tap delivered no frames inside the startup window.
    SystemAudioFailed,
    /// Mic capture failed; system audio survived. The remote party is on the
    /// transcript and the founder is missing.
    MicFailed,
}

pub struct StartedAudio {
    pub rx: Receiver<AudioChunk>,
    pub layout: AudioLayout,
    pub input_device_name: Option<String>,
    pub output_device_name: Option<String>,
    /// The macOS capture path chosen at start (for session_ended telemetry).
    pub capture_path: Option<crate::telemetry::events::CapturePath>,
    /// Why `layout` is `Mono` on a live session. `None` when the layout is
    /// stereo, or when mono is expected by construction (practice, replay).
    pub mono_reason: Option<MonoReason>,
}

#[async_trait]
pub trait AudioSource: Send + Sync {
    async fn start(&mut self) -> Result<StartedAudio>;
    async fn stop(&mut self);
}

pub mod channel_health;
pub mod echo_gate;
pub mod file_source;

#[cfg(target_os = "macos")]
pub mod aec;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod aec3;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::MacOSAudioSource as PlatformAudioSource;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::WindowsAudioSource as PlatformAudioSource;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod stub;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub use stub::StubAudioSource as PlatformAudioSource;

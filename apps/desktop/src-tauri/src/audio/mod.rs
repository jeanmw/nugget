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

#[async_trait]
pub trait AudioSource: Send + Sync {
    async fn start(&mut self) -> Result<Receiver<AudioChunk>>;
    async fn stop(&mut self);
}

pub mod file_source;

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

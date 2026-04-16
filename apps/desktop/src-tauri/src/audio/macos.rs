use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::mpsc::Receiver;

use super::{AudioChunk, AudioSource};

#[derive(Default)]
pub struct MacOSAudioSource {
    _running: bool,
}

impl MacOSAudioSource {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl AudioSource for MacOSAudioSource {
    async fn start(&mut self) -> Result<Receiver<AudioChunk>> {
        // TODO: wire ScreenCaptureKit for system output and CoreAudio for mic.
        unimplemented!("macOS audio capture not yet implemented")
    }

    async fn stop(&mut self) {
        unimplemented!("macOS audio capture not yet implemented")
    }
}

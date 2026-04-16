use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::mpsc::Receiver;

use super::{AudioChunk, AudioSource};

#[derive(Default)]
pub struct WindowsAudioSource {
    _running: bool,
}

impl WindowsAudioSource {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl AudioSource for WindowsAudioSource {
    async fn start(&mut self) -> Result<Receiver<AudioChunk>> {
        // TODO: wire WASAPI loopback for system output and WASAPI capture for mic.
        unimplemented!("Windows audio capture not yet implemented")
    }

    async fn stop(&mut self) {
        unimplemented!("Windows audio capture not yet implemented")
    }
}

use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::mpsc::Receiver;

use super::{AudioChunk, AudioSource};

#[derive(Default)]
pub struct StubAudioSource;

impl StubAudioSource {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl AudioSource for StubAudioSource {
    async fn start(&mut self) -> Result<Receiver<AudioChunk>> {
        unimplemented!("no audio capture on this platform")
    }

    async fn stop(&mut self) {}
}

use anyhow::Result;
use async_trait::async_trait;

use super::{AudioSource, StartedAudio};

#[derive(Default)]
pub struct StubAudioSource;

impl StubAudioSource {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl AudioSource for StubAudioSource {
    async fn start(&mut self) -> Result<StartedAudio> {
        unimplemented!("no audio capture on this platform")
    }

    async fn stop(&mut self) {}
}

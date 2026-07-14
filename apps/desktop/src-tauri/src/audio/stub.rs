use anyhow::Result;
use async_trait::async_trait;

use super::{AudioSource, StartedAudio};

#[derive(Default)]
pub struct StubAudioSource;

impl StubAudioSource {
    pub fn new() -> Self {
        Self
    }

    /// Signature parity with the real platform sources (practice mode).
    pub async fn start_mic_only(&mut self) -> Result<StartedAudio> {
        unimplemented!("no audio capture on this platform")
    }
}

#[async_trait]
impl AudioSource for StubAudioSource {
    async fn start(&mut self) -> Result<StartedAudio> {
        unimplemented!("no audio capture on this platform")
    }

    async fn stop(&mut self) {}
}

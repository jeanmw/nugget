use anyhow::Result;
use async_trait::async_trait;
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};

use crate::audio::AudioChunk;

pub mod deepgram;
pub mod speechmatics;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SpeakerId {
    Founder,
    Prospect,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Utterance {
    pub speaker: SpeakerId,
    pub text: String,
    pub t_start: f64,
    pub t_end: f64,
    pub is_final: bool,
    /// 1-based distinct remote speaker index for the system channel when the
    /// provider diarizes multiple remotes (Speechmatics `channel_and_speaker`).
    /// `None` for the founder, for single-remote calls, and for providers
    /// without per-remote diarization (Deepgram stereo). Additive + serde
    /// default so pre-Phase-2 stored rows deserialize as `None`.
    #[serde(default)]
    pub remote_label: Option<u8>,
}

#[async_trait]
pub trait Transcriber: Send + Sync {
    async fn connect(&mut self) -> Result<()>;
    async fn send_audio(&self, chunk: AudioChunk) -> Result<()>;
    fn utterance_stream(&mut self) -> BoxStream<'static, Utterance>;
    async fn close(self) -> Result<()>;
}

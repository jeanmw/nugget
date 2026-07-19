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

/// True when ≥2 distinct remotes were labeled on this transcript. A label of 2
/// can only be assigned after a 1, so the presence of any `>= 2` is sufficient.
/// Callers use this to number the counterpart only when it disambiguates —
/// a normal 1-on-1 call stays a plain "PROSPECT", never "PROSPECT 1".
pub fn has_multiple_remotes<I: IntoIterator<Item = Option<u8>>>(labels: I) -> bool {
    labels.into_iter().flatten().any(|n| n >= 2)
}

/// Counterpart line tag for a transcript row: the base label (e.g. `PROSPECT`),
/// numbered (`PROSPECT 2`) only when the call has multiple remotes and this
/// utterance carries an index. Founder/unknown callers don't use this.
pub fn counterpart_label(base: &str, remote_label: Option<u8>, multi_remote: bool) -> String {
    match (multi_remote, remote_label) {
        (true, Some(n)) => format!("{base} {n}"),
        _ => base.to_string(),
    }
}

#[async_trait]
pub trait Transcriber: Send + Sync {
    async fn connect(&mut self) -> Result<()>;
    async fn send_audio(&self, chunk: AudioChunk) -> Result<()>;
    fn utterance_stream(&mut self) -> BoxStream<'static, Utterance>;
    async fn close(self) -> Result<()>;
}

#[cfg(test)]
mod label_tests {
    use super::*;

    #[test]
    fn multi_remote_only_when_a_second_speaker_labeled() {
        assert!(!has_multiple_remotes([None, Some(1), Some(1)]));
        assert!(!has_multiple_remotes([None, None]));
        assert!(has_multiple_remotes([Some(1), Some(2)]));
        assert!(has_multiple_remotes([Some(3)])); // any >=2 index implies multi
    }

    #[test]
    fn counterpart_numbered_only_when_multi() {
        // Single remote: plain label even though the utterance carries index 1.
        assert_eq!(counterpart_label("PROSPECT", Some(1), false), "PROSPECT");
        // Multi remote: numbered.
        assert_eq!(counterpart_label("PROSPECT", Some(2), true), "PROSPECT 2");
        // No index (founder-side callers never pass one): base label.
        assert_eq!(counterpart_label("THEM", None, true), "THEM");
    }
}

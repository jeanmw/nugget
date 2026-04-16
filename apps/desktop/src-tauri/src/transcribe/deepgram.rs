use anyhow::Result;
use async_trait::async_trait;
use futures::stream::{self, BoxStream};
use secrecy::SecretString;

use super::{Transcriber, Utterance};
use crate::audio::AudioChunk;

// TODO: set `dg-retention: none` header on every stream; zero-retention is a
// HEADER on Deepgram, not a plan upgrade. Verify on connect() and in tests.
pub struct DeepgramTranscriber {
    _api_key: SecretString,
    _model: String,
}

impl DeepgramTranscriber {
    pub fn new(api_key: SecretString, model: impl Into<String>) -> Self {
        Self {
            _api_key: api_key,
            _model: model.into(),
        }
    }
}

#[async_trait]
impl Transcriber for DeepgramTranscriber {
    async fn connect(&mut self) -> Result<()> {
        unimplemented!("Deepgram websocket connect not yet implemented")
    }

    async fn send_audio(&self, _chunk: AudioChunk) -> Result<()> {
        unimplemented!("Deepgram send_audio not yet implemented")
    }

    fn utterance_stream(&mut self) -> BoxStream<'static, Utterance> {
        Box::pin(stream::empty())
    }

    async fn close(self) -> Result<()> {
        Ok(())
    }
}

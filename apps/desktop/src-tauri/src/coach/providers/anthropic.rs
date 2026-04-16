use anyhow::Result;
use async_trait::async_trait;
use secrecy::SecretString;

use crate::coach::ModelProvider;

pub struct AnthropicProvider {
    _api_key: SecretString,
    _model: String,
}

impl AnthropicProvider {
    pub fn new(api_key: SecretString, model: impl Into<String>) -> Self {
        Self {
            _api_key: api_key,
            _model: model.into(),
        }
    }
}

#[async_trait]
impl ModelProvider for AnthropicProvider {
    async fn complete_json(
        &self,
        _system: &str,
        _user: &str,
        _schema: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        // TODO: POST to /v1/messages with prompt caching on the system block.
        // Prompt caching is NOT optional — see CLAUDE.md "Things that will burn you".
        unimplemented!("Anthropic provider not yet implemented")
    }
}

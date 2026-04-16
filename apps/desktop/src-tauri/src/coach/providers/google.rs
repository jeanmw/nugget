use anyhow::Result;
use async_trait::async_trait;
use secrecy::SecretString;

use crate::coach::ModelProvider;

pub struct GoogleProvider {
    _api_key: SecretString,
    _model: String,
}

impl GoogleProvider {
    pub fn new(api_key: SecretString, model: impl Into<String>) -> Self {
        Self {
            _api_key: api_key,
            _model: model.into(),
        }
    }
}

#[async_trait]
impl ModelProvider for GoogleProvider {
    async fn complete_json(
        &self,
        _system: &str,
        _user: &str,
        _schema: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        unimplemented!("Google provider not yet implemented")
    }
}

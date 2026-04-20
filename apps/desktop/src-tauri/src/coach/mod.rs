use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub mod providers;
#[path = "loop.rs"]
pub mod coach_loop;
pub mod ask;
pub mod guidance;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProviderKind {
    Anthropic,
    OpenAI,
    Google,
    Groq,
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn complete_json(
        &self,
        system: &str,
        user: &str,
        schema: &serde_json::Value,
    ) -> Result<serde_json::Value>;
}

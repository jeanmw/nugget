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

/// Compose a per-session system prompt by appending a `## Founder context`
/// block to the given static prompt. The block is session-stable — the
/// founder doesn't edit their profile mid-call — so the resulting string
/// still caches cleanly across every tick of a single session. Callers
/// use this for both the coach loop and the guidance loop so the two
/// layers stay in sync on what domain context the founder gave us.
pub fn compose_system_prompt(base: &str, founder_context: Option<&str>) -> String {
    let trimmed = founder_context
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    match trimmed {
        None => base.to_string(),
        Some(ctx) => format!(
            "{base}\n\n## Founder context\nThe founder is working on this. Keep it in mind when judging evidence and deciding which questions are worth asking:\n{ctx}"
        ),
    }
}

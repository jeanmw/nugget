use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub mod providers;
pub mod prompts;
#[path = "loop.rs"]
pub mod coach_loop;
pub mod ask;
pub mod context;
pub mod custom_mode;
pub mod custom_mode_compiler;
pub mod guidance;
pub mod state;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    #[default]
    Discovery,
    Sales,
    Fundraising,
}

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

/// Compose a per-session system prompt. Appends optional `## Founder context`
/// and `## Session context` blocks to the static base prompt.
///
/// Both blocks are session-stable (neither the founder profile nor the
/// pre-call summary changes during a call), so the composed string caches
/// cleanly across every tick via Anthropic's prompt-caching header.
///
/// `live_context_summary` is the output of `coach::context::maybe_summarize_and_save`.
/// Pass `None` when the session has no context or when the user has disabled
/// context injection in settings.
pub fn compose_system_prompt(
    base: &str,
    founder_context: Option<&str>,
    live_context_summary: Option<&str>,
) -> String {
    let mut prompt = base.to_string();

    let founder = founder_context.map(|s| s.trim()).filter(|s| !s.is_empty());
    if let Some(ctx) = founder {
        prompt.push_str("\n\n## Founder context\n");
        prompt.push_str("The following is background about the founder running this call. Use it ONLY to:\n");
        prompt.push_str("- Recognize when the founder is speaking from domain expertise vs. pitching\n");
        prompt.push_str("- Interpret jargon the founder uses naturally\n");
        prompt.push_str("- Calibrate which nudges to fire (a founder who's a domain expert needs different nudges than a novice in the same domain)\n");
        prompt.push_str("Do NOT use this to fill gaps in what's known about the prospect. Do NOT generate nudges based on the founder's identity. The call is about THE PROSPECT, not the founder.\n\n");
        prompt.push_str(ctx);
    }

    let summary = live_context_summary.map(|s| s.trim()).filter(|s| !s.is_empty());
    if let Some(ctx) = summary {
        prompt.push_str("\n\n## Session context\n");
        prompt.push_str("The founder provided context about the prospect and the call before recording started. The summary below is your standing context for this conversation. Use it actively:\n\n");
        prompt.push_str("- Recognize specific people, companies, products, or terminology from the KEY TERMS list when they come up in the conversation. Do not flag named-entity mentions as vague.\n");
        prompt.push_str("- Treat the WATCH FOR items as high-priority patterns. When the prospect's words match or relate to a WATCH FOR item, surface a nudge that probes specifically into that area.\n");
        prompt.push_str("- Use PROSPECT and CALL CONTEXT to interpret ambiguous statements. A vague-sounding statement may be specific given what you already know about who they are.\n");
        prompt.push_str("- Do not summarize the context back to the founder. Do not mention that you have context. Just use it to make your nudges sharper.\n\n");
        prompt.push_str(ctx);
    }

    prompt
}

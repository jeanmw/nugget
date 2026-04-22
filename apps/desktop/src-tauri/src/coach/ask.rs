//! Ad-hoc "ask a question about this session" pipeline.
//!
//! Orthogonal to the live coach and the guidance loop: fired manually by the
//! user from the guidance panel. Takes the ENTIRE finalized transcript of
//! the session (not a rolling window — the user explicitly wants to ask
//! about anything that happened), builds a grounded-answer prompt, and
//! dispatches to whichever provider the UI selected.
//!
//! TODO: add per-session rate limiting (e.g. max 30 asks/hour/session) once
//! this ships to real users — a runaway UI could burn through an API
//! budget pretty fast.

use anyhow::{anyhow, Result};
use secrecy::SecretString;

use crate::coach::providers::{anthropic, google, openai};
use crate::store::UtteranceRow;

const SYSTEM_PROMPT: &str = r#"You are a discovery-call analyst. A founder just finished (or is in the middle of) a customer discovery interview and wants to ask a grounded question about the transcript.

## Rules
- Answer ONLY from the transcript. If the transcript doesn't support a definitive answer, say so explicitly — don't speculate.
- Cite specific moments inline as [mm:ss] timestamps tied to the utterance you're referencing. Prefer multiple short citations over one big block quote.
- Quote the prospect or founder verbatim (in double quotes) when the exact wording matters.
- Be concise. 2–5 sentences is usually enough; use short paragraphs or a tight bullet list when it genuinely helps.
- Never give generic methodology lectures — the founder gets those elsewhere. Answer the specific question asked.
- If the question is about what to do next, ground the recommendation in something the prospect actually said."#;

/// Map of user-facing provider names to the actual dispatch. The UI sends
/// the provider string; we route on it here.
pub async fn answer_question(
    provider: &str,
    model: &str,
    api_key: &SecretString,
    utterances: &[UtteranceRow],
    question: &str,
) -> Result<String> {
    if question.trim().is_empty() {
        return Err(anyhow!("question is empty"));
    }

    let user_prompt = build_user_prompt(utterances, question);

    match provider {
        "anthropic" => anthropic::complete_text(api_key, model, SYSTEM_PROMPT, &user_prompt).await,
        "google" => google::complete_text(api_key, model, SYSTEM_PROMPT, &user_prompt).await,
        "openai" => openai::complete_text(api_key, model, SYSTEM_PROMPT, &user_prompt).await,
        other => Err(anyhow!("unsupported ask provider: {other}")),
    }
}

/// Which API-key slot a given provider uses. The UI shares the same slots.
pub fn api_key_slot(provider: &str) -> Option<&'static str> {
    match provider {
        "anthropic" => Some("anthropic"),
        "google" => Some("google"),
        "openai" => Some("openai"),
        _ => None,
    }
}

/// Format the full transcript as a timestamped block, then append the
/// question. The model cites [mm:ss] from the transcript labels.
fn build_user_prompt(utterances: &[UtteranceRow], question: &str) -> String {
    let mut s = String::new();
    s.push_str("## Full transcript\n\n");

    for u in utterances {
        if !u.is_final {
            continue;
        }
        let role = match u.speaker.as_str() {
            "founder" => "FOUNDER",
            "prospect" => "PROSPECT",
            _ => "UNKNOWN",
        };
        s.push_str(&format!(
            "[{}] {}: {}\n",
            format_mmss(u.t_start),
            role,
            u.text.trim()
        ));
    }

    s.push_str("\n## Question\n");
    s.push_str(question.trim());
    s
}

fn format_mmss(t_seconds: f64) -> String {
    let total = t_seconds.max(0.0) as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{:02}:{:02}", m, s)
}

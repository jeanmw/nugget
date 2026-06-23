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

use crate::coach::providers::{anthropic, google, openai};
use crate::store::UtteranceRow;

/// Build the analyst system prompt for a session. Mode-aware: the two
/// parties are named by their seat labels (`user_label` is the person the
/// answer is addressed to; `counterpart_label` is the other party), so an
/// evaluator-seat mode no longer calls the user "the founder".
fn system_prompt(user_label: &str, counterpart_label: &str) -> String {
    format!(
        r#"You are a call analyst. The person you're advising ({user_label}) just finished (or is in the middle of) a call and wants a grounded answer about the transcript. The transcript labels the two parties {user_label} (the person you're advising) and {counterpart_label} (the other party).

## Rules
- Answer ONLY from the transcript. If the transcript doesn't support a definitive answer, say so explicitly — don't speculate.
- Cite specific moments inline as [mm:ss] timestamps tied to the utterance you're referencing. Prefer multiple short citations over one big block quote.
- Quote {user_label} or {counterpart_label} verbatim (in double quotes) when the exact wording matters.
- Refer to each party by their label ({user_label} / {counterpart_label}); don't assume either side's role beyond what the transcript shows.
- Be concise. 2–5 sentences is usually enough; use short paragraphs or a tight bullet list when it genuinely helps.
- Never give generic methodology lectures — {user_label} gets those elsewhere. Answer the specific question asked.
- If the question is about what to do next, ground the recommendation in something {counterpart_label} actually said."#
    )
}

/// Map of user-facing provider names to the actual dispatch. All
/// upstream calls go through the backend proxy, keyed by `install_id`.
pub async fn answer_question(
    provider: &str,
    model: &str,
    install_id: &str,
    utterances: &[UtteranceRow],
    question: &str,
    user_label: &str,
    counterpart_label: &str,
) -> Result<String> {
    if question.trim().is_empty() {
        return Err(anyhow!("question is empty"));
    }

    let system_prompt = system_prompt(user_label, counterpart_label);
    let user_prompt = build_user_prompt(utterances, question, user_label, counterpart_label);

    match provider {
        "anthropic" => {
            anthropic::complete_text(install_id, model, &system_prompt, &user_prompt).await
        }
        "google" => google::complete_text(install_id, model, &system_prompt, &user_prompt).await,
        "openai" => openai::complete_text(install_id, model, &system_prompt, &user_prompt).await,
        other => Err(anyhow!("unsupported ask provider: {other}")),
    }
}

/// Format the full transcript as a timestamped block, then append the
/// question. The model cites [mm:ss] from the transcript labels.
fn build_user_prompt(
    utterances: &[UtteranceRow],
    question: &str,
    user_label: &str,
    counterpart_label: &str,
) -> String {
    let mut s = String::new();
    s.push_str("## Full transcript\n\n");

    for u in utterances {
        if !u.is_final {
            continue;
        }
        let role = match u.speaker.as_str() {
            "founder" => user_label,
            "prospect" => counterpart_label,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::UtteranceRow;

    fn row(speaker: &str, text: &str, t: f64) -> UtteranceRow {
        UtteranceRow {
            id: 0,
            speaker: speaker.into(),
            text: text.into(),
            t_start: t,
            t_end: t + 2.0,
            is_final: true,
        }
    }

    #[test]
    fn build_user_prompt_uses_seat_labels() {
        let us = vec![
            row("founder", "we 3x'd revenue", 5.0),
            row("prospect", "the market is $40B", 12.0),
        ];
        let p = build_user_prompt(&us, "what did they claim?", "YOU", "FOUNDER");
        assert!(p.contains("YOU: we 3x'd revenue"));
        assert!(p.contains("FOUNDER: the market is $40B"));
        // The user's own line must not get the counterpart token.
        assert!(!p.contains("FOUNDER: we 3x'd revenue"));
    }

    #[test]
    fn build_user_prompt_defaults_match_discovery() {
        let us = vec![row("founder", "hi", 0.0), row("prospect", "hey", 3.0)];
        let p = build_user_prompt(&us, "q", "FOUNDER", "PROSPECT");
        assert!(p.contains("FOUNDER: hi"));
        assert!(p.contains("PROSPECT: hey"));
    }

    #[test]
    fn system_prompt_names_both_seat_labels() {
        let sp = system_prompt("YOU", "FOUNDER");
        assert!(sp.contains("YOU"));
        assert!(sp.contains("FOUNDER"));
    }
}

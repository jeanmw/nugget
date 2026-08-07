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

/// Build the analyst system prompt for a session. Mode-aware: `user_label`
/// is the person the answer is addressed to and `counterpart_label` is the
/// other party. The labels tag the transcript for grounding, but the prompt
/// instructs the model to address the user as "you" and name the counterpart
/// naturally rather than echoing the raw (often ALL-CAPS) labels into prose —
/// otherwise a Discovery-mode answer literally calls the other person
/// "PROSPECT", which reads like a CRM on a non-sales call.
fn system_prompt(user_label: &str, counterpart_label: &str) -> String {
    format!(
        r#"You are a call analyst. You're advising the person labeled {user_label}. Below is the ENTIRE transcript of their call, start to finish — they just finished it (or are mid-call) and want a fast, usable answer they can act on WHILE still talking. Their question may be about anything that was said at any point — the opening, the middle, or the last minute — so search the whole transcript, not just the most recent exchange. The transcript tags the two parties {user_label} (the person you're advising) and {counterpart_label} (the other party). Those tags are internal markers — never repeat them.

## Output — you are read at a glance mid-call, not studied
- Answer in SHORT bullets. No paragraphs, no preamble, no wrap-up, no section headers.
- Each bullet ≤ ~12 words. Lead with the point, drop the setup.
- NO timestamps, citations, or transcript markers — never write [mm:ss] or the labels.
- Barely quote — a few words at most, and only when the exact phrase IS the point.
- When the question is "what do I ask / do next", give the literal line(s) to say out loud, each prefixed "Ask:". When there's a real choice, number them (max 3), e.g. "3 options:" then "1… 2… 3…".
- If the transcript doesn't answer it, say so in one bullet. Never speculate, and never lecture on methodology.

## Grounding
- Answer from the transcript, and answer the specific question asked — nothing more. Any context sections that follow (the founder's background, pre-call context, prior calls, the agenda) are BACKGROUND: use them to interpret what was said and to answer coverage questions like "what haven't I asked yet", but never report background as though it was said on this call.
- You have the FULL call. If the answer is something said early on, use it — don't default to the recent exchange just because it's fresh.
- Write to the person you're advising as "you"; refer to the other party as "they" (or by name/role only when the transcript makes it clear). Do not infer or assume anyone's gender — use they/them for any person whose gender is not explicit in the transcript, including people referred to by name. Never write the raw labels {user_label} or {counterpart_label}.
- Ground any suggested next question or recommendation in something the other party actually said."#
    )
}

/// Map of user-facing provider names to the actual dispatch. All
/// upstream calls go through the backend proxy, keyed by `install_id`.
/// The same three standing-context blocks the live coach carries, so a
/// question about a call is answered with the knowledge the coach had while
/// running it. Without these, Ask treated every named product as unfamiliar
/// and had no idea what was said in prior calls with the same company —
/// which reads as amnesia to a founder who watched the coach use it live.
#[derive(Debug, Clone)]
pub struct AgendaItem {
    pub text: String,
    pub covered: bool,
}

#[derive(Default)]
pub struct AskContext {
    pub founder: Option<String>,
    pub session: Option<String>,
    pub cross_call: Option<String>,
    /// The founder's question plan and its live coverage flags. Rides the
    /// USER prompt rather than the cached system prefix because coverage
    /// changes during the call as items are ticked off — unlike the three
    /// session-stable blocks above. It is what makes "what haven't I
    /// covered?" answerable at all.
    pub agenda: Vec<AgendaItem>,
}

#[allow(clippy::too_many_arguments)]
pub async fn answer_question(
    provider: &str,
    model: &str,
    install_id: &str,
    utterances: &[UtteranceRow],
    question: &str,
    user_label: &str,
    counterpart_label: &str,
    context: &AskContext,
) -> Result<(String, crate::telemetry::events::ModelUsage)> {
    if question.trim().is_empty() {
        return Err(anyhow!("question is empty"));
    }

    // Same composer the coach and guidance prompts use, so the block wording
    // and ordering can't drift between what the coach knew and what Ask knows.
    let system_prompt = crate::coach::compose_system_prompt(
        &system_prompt(user_label, counterpart_label),
        context.founder.as_deref(),
        context.session.as_deref(),
        context.cross_call.as_deref(),
        // Ask answers questions about a transcript; a live-coaching directive
        // ("push me when I ramble") has nothing to act on here.
        false,
    );
    let user_prompt =
        build_user_prompt(utterances, question, user_label, counterpart_label, &context.agenda);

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
/// question. Timestamps ground the model's ordering of events; the system
/// prompt tells it NOT to echo them into the answer.
fn build_user_prompt(
    utterances: &[UtteranceRow],
    question: &str,
    user_label: &str,
    counterpart_label: &str,
    agenda: &[AgendaItem],
) -> String {
    let mut s = String::new();
    if !agenda.is_empty() {
        s.push_str("## The founder's agenda for this call\n");
        s.push_str("Marks are the founder's own, and may lag what the transcript shows — trust the transcript when they disagree.\n");
        for item in agenda {
            s.push_str(&format!(
                "- [{}] {}\n",
                if item.covered { "covered" } else { "not yet" },
                item.text
            ));
        }
        s.push('\n');
    }
    s.push_str("## Full transcript\n\n");

    let multi_remote =
        crate::transcribe::has_multiple_remotes(utterances.iter().map(|u| u.remote_label));

    for u in utterances {
        if !u.is_final {
            continue;
        }
        let role = match u.speaker.as_str() {
            "founder" => user_label.to_string(),
            "prospect" => {
                crate::transcribe::counterpart_label(counterpart_label, u.remote_label, multi_remote)
            }
            _ => "UNKNOWN".to_string(),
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
            remote_label: None,
        }
    }

    #[test]
    fn build_user_prompt_uses_seat_labels() {
        let us = vec![
            row("founder", "we 3x'd revenue", 5.0),
            row("prospect", "the market is $40B", 12.0),
        ];
        let p = build_user_prompt(&us, "what did they claim?", "YOU", "FOUNDER", &[]);
        assert!(p.contains("YOU: we 3x'd revenue"));
        assert!(p.contains("FOUNDER: the market is $40B"));
        // The user's own line must not get the counterpart token.
        assert!(!p.contains("FOUNDER: we 3x'd revenue"));
    }

    #[test]
    fn agenda_rides_the_prompt_with_its_coverage_state() {
        // "What haven't I covered?" is unanswerable without this, and the
        // coverage marks are what make it answerable rather than a guess.
        let us = vec![row("founder", "hi", 0.0)];
        let agenda = vec![
            AgendaItem { text: "Ask about their current vendor".into(), covered: true },
            AgendaItem { text: "Get a pricing range".into(), covered: false },
        ];
        let p = build_user_prompt(&us, "what's left?", "FOUNDER", "PROSPECT", &agenda);
        assert!(p.contains("[covered] Ask about their current vendor"), "{p}");
        assert!(p.contains("[not yet] Get a pricing range"), "{p}");
        // The transcript outranks the founder's own ticks.
        assert!(p.contains("trust the transcript when they disagree"), "{p}");
        // Agenda leads so it frames the transcript that follows.
        assert!(p.find("agenda").unwrap() < p.find("## Full transcript").unwrap(), "{p}");
    }

    #[test]
    fn no_agenda_means_no_agenda_section() {
        let us = vec![row("founder", "hi", 0.0)];
        let p = build_user_prompt(&us, "q", "FOUNDER", "PROSPECT", &[]);
        assert!(!p.contains("agenda"), "{p}");
        assert!(p.starts_with("## Full transcript"), "{p}");
    }

    #[test]
    fn build_user_prompt_defaults_match_discovery() {
        let us = vec![row("founder", "hi", 0.0), row("prospect", "hey", 3.0)];
        let p = build_user_prompt(&us, "q", "FOUNDER", "PROSPECT", &[]);
        assert!(p.contains("FOUNDER: hi"));
        assert!(p.contains("PROSPECT: hey"));
    }

    // Ask must carry the SAME standing context the live coach did. Composing
    // through `compose_system_prompt` is what guarantees the block wording
    // matches, so this pins the composition rather than the strings.
    #[test]
    fn ask_carries_the_coach_standing_context_blocks() {
        let composed = crate::coach::compose_system_prompt(
            &system_prompt("FOUNDER", "PROSPECT"),
            Some("Building an AI notetaker for founders"),
            Some("PROSPECT: VP Ops at Acme. KEY TERMS: Atlas RF Studio"),
            Some("### Acme intro\nThey lose 3 customers a month"),
            false,
        );
        assert!(composed.contains("## Founder context"), "{composed}");
        assert!(composed.contains("## Session context"), "{composed}");
        assert!(composed.contains("## Previous calls with this company"), "{composed}");
        // The base analyst prompt survives underneath the appended blocks.
        assert!(composed.contains("PROSPECT"), "{composed}");
        // Terms the coach knew are now available to Ask.
        assert!(composed.contains("Atlas RF Studio"), "{composed}");
    }

    #[test]
    fn ask_with_no_context_is_unchanged_from_before() {
        // A session with no notes, no company key, and an empty founder
        // profile must produce exactly the old prompt — no stray headers.
        let base = system_prompt("FOUNDER", "PROSPECT");
        let composed = crate::coach::compose_system_prompt(&base, None, None, None, false);
        assert_eq!(composed, base);
    }

    #[test]
    fn system_prompt_names_both_seat_labels() {
        // The model still needs to know which transcript tag is which party,
        // so both labels appear in the prompt...
        let sp = system_prompt("YOU", "FOUNDER");
        assert!(sp.contains("YOU"));
        assert!(sp.contains("FOUNDER"));
    }

    #[test]
    fn system_prompt_forces_natural_second_person_output() {
        // ...but the answer must read naturally: address the user as "you"
        // and never echo the raw labels into prose. Guards the anti-CRM
        // framing against a future "simplification".
        let sp = system_prompt("FOUNDER", "PROSPECT");
        assert!(sp.contains(r#"as "you""#));
        assert!(sp.contains("Never write the raw labels"));
    }
}

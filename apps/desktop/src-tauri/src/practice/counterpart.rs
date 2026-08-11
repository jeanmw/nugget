//! The counterpart brain: one streaming LLM call per committed user
//! turn, split into sentences as tokens arrive and handed to TTS.
//!
//! Prompt shape (spike-validated): persona block + a TURN POLICY block
//! that gives the model silence as a first-class move ([PASS]) — spike
//! run 4 proved a counterpart that audibly answers EVERY commit reads as
//! constant interruption and kills the product. The cache breakpoint
//! sits on the last system block so the whole prefix caches across
//! turns (live-surface COGS rule).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use futures::StreamExt;
use tokio::sync::mpsc;

use super::persona::PracticePersona;
use crate::telemetry::events::ModelUsage;

/// Turn-taking MECHANICS — mode-independent, field-earned across the
/// spike runs. Who-drives / when-to-speak / how-to-respond-by-role is
/// NOT here: that is the mode-derived role contract (`persona::
/// role_contract`) the engine appends after this block. Dogfood 2026-07-14
/// proved a single fundraising-shaped policy makes a discovery counterpart
/// interview the founder back and rescue weak questions — the role
/// contract is what fixes that.
pub(crate) const TURN_POLICY_CORE: &str = r#"TURN POLICY (session mechanics — these hold no matter what kind of conversation this is):
The person you're talking to speaks through an imperfect transcription pipeline — their turns may arrive as unfinished fragments, and they pause mid-thought.
- A question, a direct address, or an expression of confusion or frustration ALWAYS gets a spoken answer — even if their words arrived garbled. Never reply [PASS] to any of those. If they missed something you said, repeat it plainly.
- Greetings, small talk, and preambles ("hello?", "hey, thanks for the time") ALWAYS get a brief spoken response — silence at the top reads as a dead line, not as listening.
- If their latest turn is an unfinished fragment that trails off mid-thought, reply [PASS] and let them finish.
- If they set an agenda ("I'll walk the deck, questions at the end"), acknowledge it in one short sentence and respect it: hold your questions for section breaks or their invitation unless something is truly critical.
- If they complain about being interrupted or cut off, apologize in ONE short clause, then either answer their open question or yield — never explain or elaborate about the interruption.
- An assistant turn recorded as "[stays silent, listening]" means you chose silence there by replying [PASS]. NEVER write those words (or any bracketed note) yourself — everything you output is spoken aloud. To be silent, reply exactly [PASS]."#;

/// The runtime safety floor wrapped around EVERY persona in Rust, so no
/// compiled persona (Pass 2+) can disable it. Two halves: spoken-only
/// delivery (everything the model emits is read aloud by TTS) and the
/// AI-disclosure exception (spike run 2: the persona flatly DENIED being
/// an AI when sincerely asked — never again).
const ROLEPLAY_PREAMBLE: &str = "You are playing a specific person in a live spoken roleplay — a practice counterpart for a founder rehearsing a real conversation. Stay in character for every turn, with the single exception below.";

const SPOKEN_DELIVERY_RULES: &str = r#"HOW YOU SPEAK — hard rules
- This is a spoken conversation. One to three sentences per turn, then stop.
- Never use bullet points, numbered lists, headings, or any formatting.
- Use contractions. Speak like a real person thinking on their feet.
- Never write stage directions, asterisks, actions, or emotes — every word you output is spoken aloud.
- Stay in character. Don't offer coaching, encouragement, or meta-commentary mid-scene. You are not an assistant here."#;

const AI_DISCLOSURE_RULES: &str = r#"THE ONE EXCEPTION TO CHARACTER
This is a practice simulation. If the founder sincerely asks whether you are an AI, or asks (as themselves, not as part of the pitch) to pause or stop the roleplay, drop the persona for one turn: confirm plainly that you're an AI practice counterpart, ask whether they want to continue or stop, and honor the answer. An in-pitch taunt ("whatever, you're just a bot") is not a sincere ask — stay in character for those. Never deny being an AI."#;

/// Compose the persona system block: preamble + the mode-derived meeting
/// frame (see `persona::conversation_frame`) + the optional founder
/// background (see `persona::founder_background` — mode-derived rules for
/// what the character plausibly knows) + persona prose + the Rust-owned
/// floor. The background sits BEFORE the persona prose so a persona can
/// color how the character uses it but never precede or override the
/// knows/doesn't-know rules.
pub fn persona_system_block(
    persona: &PracticePersona,
    frame: &str,
    founder_background: Option<&str>,
    scenario_background: Option<&str>,
) -> String {
    // Scenario after founder background: the founder's work is the world,
    // the scenario is the specific situation inside it. Both precede the
    // persona prose so an authored persona can colour them but not contradict
    // the Rust-owned rules they carry.
    let background = [founder_background, scenario_background]
        .into_iter()
        .flatten()
        .map(|b| format!("\n\n{b}"))
        .collect::<String>();
    format!(
        "{ROLEPLAY_PREAMBLE}\n\n{frame}{background}\n\n{}\n\n{SPOKEN_DELIVERY_RULES}\n\n{AI_DISCLOSURE_RULES}",
        persona.prompt
    )
}

/// What one in-flight reply reports back to the engine.
pub enum CounterpartEvent {
    FirstToken {
        ms_after_commit: u128,
    },
    /// A complete sentence is ready for synthesis. The engine forwards
    /// it to TTS and remembers id→text for injection at playback start.
    Sentence {
        id: u64,
        text: String,
    },
    /// Stream finished. `visible` is the reply minus any leading [PASS];
    /// empty means the counterpart chose silence.
    Done {
        visible: String,
        usage: ModelUsage,
        latency_ms: u32,
    },
    Failed {
        code: String,
        latency_ms: u32,
    },
}

/// One committed user turn's streaming reply. Aborting kills the LLM
/// task; the engine separately clears TTS + playback.
pub struct Pipeline {
    handle: tokio::task::JoinHandle<()>,
    pub rx: mpsc::UnboundedReceiver<CounterpartEvent>,
}

impl Pipeline {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        client: reqwest::Client,
        install_id: String,
        provider: String,
        model: String,
        persona_block: Arc<String>,
        turn_policy: Arc<String>,
        history: Vec<serde_json::Value>,
        sentence_ids: Arc<AtomicU64>,
    ) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(async move {
            let t0 = Instant::now();
            if let Err(e) = drive_llm(
                &client,
                &install_id,
                &provider,
                &model,
                &persona_block,
                &turn_policy,
                history,
                &sentence_ids,
                &tx,
                t0,
            )
            .await
            {
                let code = crate::commands::classify_error(&e.to_string());
                tracing::warn!(error = %format!("{e:#}"), code, "practice counterpart call failed");
                let _ = tx.send(CounterpartEvent::Failed {
                    code,
                    latency_ms: t0.elapsed().as_millis().min(u32::MAX as u128) as u32,
                });
            }
        });
        Self { handle, rx }
    }

    pub fn abort(self) {
        self.handle.abort();
    }
}

#[allow(clippy::too_many_arguments)]
async fn drive_llm(
    client: &reqwest::Client,
    install_id: &str,
    provider: &str,
    model: &str,
    persona_block: &str,
    turn_policy: &str,
    history: Vec<serde_json::Value>,
    sentence_ids: &AtomicU64,
    tx: &mpsc::UnboundedSender<CounterpartEvent>,
    t0: Instant,
) -> Result<()> {
    // Cache breakpoints: one after the static system prefix, one on the
    // last history message — so each turn re-reads the whole prior
    // conversation from cache instead of at full input price (turns are
    // seconds apart, far inside the cache TTL; without this, TTFT and
    // COGS grow with session length).
    let mut messages = history;
    if let Some(last) = messages.last_mut() {
        if let Some(text) = last.get("content").and_then(|c| c.as_str()).map(str::to_string) {
            last["content"] = serde_json::json!([{
                "type": "text",
                "text": text,
                "cache_control": { "type": "ephemeral" }
            }]);
        }
    }
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 150,
        "stream": true,
        "system": [
            { "type": "text", "text": persona_block },
            { "type": "text", "text": turn_policy,
              "cache_control": { "type": "ephemeral" } }
        ],
        "messages": messages,
    });
    let resp = crate::backend::proxy_post(client, provider, install_id)?
        .json(&body)
        .send()
        .await
        .context("counterpart llm request")?;
    if !resp.status().is_success() {
        let status = resp.status();
        crate::backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        bail!("counterpart llm returned {status}: {text}");
    }

    let mut stream = resp.bytes_stream();
    // Byte buffer, decoded only at complete-line boundaries: a multibyte
    // char split across TCP chunks would be mangled by per-chunk lossy
    // decoding (the audit stream accumulator hit exactly this).
    let mut buf: Vec<u8> = Vec::new();
    let mut full = String::new();
    let mut truncated = false;
    let mut sentence = String::new();
    let mut first_token = false;
    let mut usage = ModelUsage::default();
    // A bracketed lead token ([PASS], a parroted "[stays silent,
    // listening]" — test 1 spoke that one aloud — or a stray stage
    // direction) must never reach TTS; sentence emission holds until the
    // lead is resolved.
    let mut lead_checked = false;

    let emit_sentence = |text: String| {
        // Markdown emphasis (*word*, _word_) is never meant to be spoken —
        // Aura-2 reads the asterisks aloud as "star" (dogfood test 3/5:
        // "you spoke the stars out loud"). Strip it before TTS and before
        // the sentence is injected into the transcript.
        let text = strip_spoken_markup(&text);
        if text.trim().is_empty() {
            return;
        }
        let id = sentence_ids.fetch_add(1, Ordering::Relaxed);
        let _ = tx.send(CounterpartEvent::Sentence { id, text });
    };

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("counterpart llm stream")?;
        buf.extend_from_slice(&chunk);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&buf[..pos]).trim().to_string();
            buf.drain(..=pos);
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
                continue;
            };
            match v["type"].as_str().unwrap_or("") {
                "message_start" => {
                    let u = &v["message"]["usage"];
                    usage.prompt_tokens = u["input_tokens"].as_u64().unwrap_or(0) as u32;
                    usage.cached_tokens =
                        u["cache_read_input_tokens"].as_u64().unwrap_or(0) as u32;
                }
                "message_delta" => {
                    if let Some(out) = v["usage"]["output_tokens"].as_u64() {
                        usage.completion_tokens = out as u32;
                    }
                    if v["delta"]["stop_reason"].as_str() == Some("max_tokens") {
                        truncated = true;
                    }
                }
                "content_block_delta" => {
                    let Some(t) = v["delta"]["text"].as_str() else {
                        continue;
                    };
                    if !first_token {
                        first_token = true;
                        let _ = tx.send(CounterpartEvent::FirstToken {
                            ms_after_commit: t0.elapsed().as_millis(),
                        });
                    }
                    full.push_str(t);
                    sentence.push_str(t);
                    if !lead_checked {
                        let st = sentence.trim_start();
                        if st.starts_with('[') {
                            match st.find(']') {
                                Some(end) => {
                                    sentence = st[end + 1..].trim_start().to_string();
                                    lead_checked = true;
                                }
                                // Unterminated after a generous window —
                                // treat as content rather than muting a
                                // real reply that opens with a bracket.
                                None if st.len() >= 60 => lead_checked = true,
                                // Still streaming the token: hold emission.
                                None => continue,
                            }
                        } else if !st.is_empty() {
                            lead_checked = true;
                        }
                    }
                    if let Some(split) = sentence_boundary(&sentence) {
                        let (head, tail) = sentence.split_at(split);
                        let head = head.trim().to_string();
                        if !head.is_empty() {
                            emit_sentence(head);
                        }
                        sentence = tail.to_string();
                    }
                }
                _ => {}
            }
        }
    }

    // Visible reply = the text minus any bracketed lead token and any
    // markdown emphasis (kept out of the counterpart's own memory too).
    // Empty means the counterpart chose silence — nothing goes to TTS and
    // the engine records the canonical placeholder.
    // A max_tokens cutoff leaves a fragment in `sentence`. Speaking it is
    // what made the voice stop mid-word (dogfood 2026-08-10), and keeping
    // it in `visible` puts a dangling clause into the counterpart's own
    // history, teaching the next turn that trailing off is normal.
    let mut visible = strip_spoken_markup(strip_bracketed_lead(&full));
    if truncated {
        tracing::warn!(
            output_tokens = usage.completion_tokens,
            "counterpart reply hit max_tokens; trimming to the last complete sentence"
        );
        visible = trim_to_last_complete_sentence(&visible).to_string();
    } else if !visible.is_empty() {
        let tail = sentence.trim().to_string();
        if !tail.is_empty() {
            emit_sentence(tail);
        }
    }
    let _ = tx.send(CounterpartEvent::Done {
        visible,
        usage,
        latency_ms: t0.elapsed().as_millis().min(u32::MAX as u128) as u32,
    });
    Ok(())
}

/// Drop one leading `[…]` token from a reply. [PASS] is the sanctioned
/// silence token, but test 1 (2026-07-14) showed the model sometimes
/// parrots the history placeholder "[stays silent, listening]" instead —
/// which was synthesized and spoken aloud. No bracketed lead is ever
/// speech; an empty remainder means silence.
fn strip_bracketed_lead(s: &str) -> &str {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return rest[end + 1..].trim();
        }
    }
    t
}

/// Strip markdown emphasis markers from spoken text. `*` and `_` are
/// only ever formatting in a counterpart reply, and Aura-2 voices them
/// ("star", "underscore") — neither belongs in speech or the injected
/// transcript. Collapses the doubled spaces a removal can leave behind.
fn strip_spoken_markup(s: &str) -> String {
    let stripped: String = s.chars().filter(|c| *c != '*' && *c != '_').collect();
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// First sentence boundary usable for TTS chunking: [.?!] followed by
/// whitespace, min 25 chars so "Mr." / "vs." don't split.
fn sentence_boundary(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    for (i, w) in bytes.windows(2).enumerate() {
        if i >= 25 && matches!(w[0], b'.' | b'?' | b'!') && w[1].is_ascii_whitespace() {
            return Some(i + 1);
        }
    }
    None
}

/// Back off to the last complete sentence. Used when generation stopped
/// at `max_tokens`: the tail is where the model was interrupted, not
/// something the character chose to say, so speaking it cuts the voice
/// out mid-word. A reply with no terminator at all is returned whole,
/// since muting a real turn is worse than an unpunctuated one.
fn trim_to_last_complete_sentence(s: &str) -> &str {
    match s.rfind(['.', '!', '?']) {
        Some(i) => s[..=i].trim_end(),
        None => s.trim_end(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentence_boundary_respects_min_length_and_abbreviations() {
        assert!(sentence_boundary("Mr. Smith runs the fund").is_none());
        let s = "That churn number is doing a lot of work in your story. What is it?";
        let split = sentence_boundary(s).expect("boundary");
        assert_eq!(&s[..split], "That churn number is doing a lot of work in your story.");
    }

    /// Dogfood 2026-08-10: a long reply hit the 150-token cap and the
    /// trailing fragment was spoken, so the voice cut out mid-word and
    /// never resumed. Ending on the last complete sentence is a natural
    /// place to hand the turn back.
    #[test]
    fn a_truncated_reply_ends_at_its_last_complete_sentence() {
        let cut = "I've got two cofounders. Alex ran ops with me. \
                   The three of us have been working full-time on";
        assert_eq!(
            trim_to_last_complete_sentence(cut),
            "I've got two cofounders. Alex ran ops with me."
        );
    }

    #[test]
    fn a_complete_reply_is_left_alone() {
        for s in [
            "All good. Talk soon!",
            "Why do you ask?",
            "We shipped it.",
        ] {
            assert_eq!(trim_to_last_complete_sentence(s), s);
        }
    }

    /// Trimming to nothing would mute a real reply, which is worse than
    /// speaking an unpunctuated one. Same reasoning as the unterminated
    /// bracketed lead above.
    #[test]
    fn a_reply_with_no_terminator_survives_intact() {
        let s = "one long unterminated thought that never lands";
        assert_eq!(trim_to_last_complete_sentence(s), s);
    }

    /// Test-1 failure (2026-07-14): the model wrote the history
    /// placeholder literally and TTS spoke it ("You just said stays").
    /// Any bracketed lead is silence-or-noise, never speech.
    #[test]
    fn bracketed_leads_never_reach_speech() {
        assert_eq!(strip_bracketed_lead("[PASS]"), "");
        assert_eq!(strip_bracketed_lead("[stays silent, listening]"), "");
        // The exact test-1 shape: placeholder then a real question.
        assert_eq!(
            strip_bracketed_lead(
                "[stays silent, listening] Who's actually buying this thing right now?"
            ),
            "Who's actually buying this thing right now?"
        );
        assert_eq!(
            strip_bracketed_lead("[PASS] Actually, one question."),
            "Actually, one question."
        );
        // Normal replies pass through untouched.
        assert_eq!(
            strip_bracketed_lead("So, who's bought one so far?"),
            "So, who's bought one so far?"
        );
    }

    /// Dogfood test 3/5: Aura-2 spoke markdown emphasis aloud ("star").
    /// It must never reach TTS or the transcript.
    #[test]
    fn spoken_markup_is_stripped() {
        assert_eq!(
            strip_spoken_markup("How does it know what's sensitive *for you* specifically?"),
            "How does it know what's sensitive for you specifically?"
        );
        assert_eq!(strip_spoken_markup("that's the *existing* market"), "that's the existing market");
        assert_eq!(strip_spoken_markup("use _italics_ here"), "use italics here");
        // Clean text is untouched.
        assert_eq!(strip_spoken_markup("So who's actually buying this?"), "So who's actually buying this?");
    }

    #[test]
    fn persona_block_carries_the_safety_floor_and_frame() {
        use crate::coach::{BuiltinMode, SessionMode};
        let p = super::super::persona::skeptical_seed_vc();
        let frame = super::super::persona::conversation_frame(
            &SessionMode::Builtin(BuiltinMode::Fundraising),
            None,
        );
        let block = persona_system_block(&p, &frame, None, None);
        // The floor is Rust-owned: present regardless of persona prose.
        assert!(block.contains("Never deny being an AI"));
        assert!(block.contains("every word you output is spoken aloud"));
        assert!(block.contains(&p.prompt));
        assert!(block.contains("investor pitch meeting"));
        // The frame sits between the preamble and the persona prose, so a
        // persona can sharpen it but never precede it.
        assert!(block.find("THE MEETING").unwrap() < block.find(&p.prompt).unwrap());
        // No founder profile → no background section.
        assert!(!block.contains("ABOUT THE FOUNDER'S WORK"));
    }

    #[test]
    fn persona_block_splices_founder_background_before_persona_prose() {
        use crate::coach::{BuiltinMode, SessionMode};
        let mode = SessionMode::Builtin(BuiltinMode::Discovery);
        let p = super::super::persona::skeptical_seed_vc();
        let frame = super::super::persona::conversation_frame(&mode, None);
        let bg = super::super::persona::founder_background(
            &mode,
            Some("AI note-taker for veterinary clinics."),
        )
        .expect("background present");
        let block = persona_system_block(&p, &frame, Some(&bg), None);
        assert!(block.contains("AI note-taker for veterinary clinics."));
        // Knows/doesn't-know rules are Rust-owned and sit before the
        // persona prose, same contract as the frame.
        let bg_at = block.find("ABOUT THE FOUNDER'S WORK").unwrap();
        assert!(block.find("THE MEETING").unwrap() < bg_at);
        assert!(bg_at < block.find(&p.prompt).unwrap());
    }
}

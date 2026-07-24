//! Deterministic lexical "avoid" matcher for custom-mode rules.
//!
//! Some custom-mode rules are literal "flag every time I say X" rules
//! (filler words, banned jargon). Those don't belong on the 12s LLM
//! coach tick — which, combined with the ~90s same-rule debounce, fires
//! them at most once or twice a call. Instead we match the patterns
//! against each finalized utterance in real time and fire a count-aware
//! nudge immediately, with a short per-rule debounce so a stutter-repeat
//! doesn't machine-gun the pill.
//!
//! This path is custom-mode only and additive: semantic rules (no
//! `lexical_match`) stay entirely on the existing LLM loop, and the
//! built-in modes never produce lexical rules.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::coach::coach_loop::Nudge;
use crate::coach::custom_mode::{CustomMode, LexicalSpeaker};
use crate::transcribe::SpeakerId;

/// Minimum gap between two fires of the same rule. Short enough that
/// repeated offenses still register (the count keeps climbing), long
/// enough that saying a word three times in one breath is one nudge.
const DEBOUNCE: Duration = Duration::from_secs(4);

/// Evidence-quote cap so a long utterance doesn't bloat the nudge.
const QUOTE_CAP: usize = 140;

struct LexRule {
    rule_id: String,
    name: String,
    emoji: String,
    nudge_action: String,
    /// Lowercased, non-empty patterns.
    patterns: Vec<String>,
    speaker: LexicalSpeaker,
}

struct RuleState {
    /// Cumulative occurrences across the whole call.
    count: u32,
    last_fired: Option<Instant>,
}

pub struct LexicalMatcher {
    rules: Vec<LexRule>,
    state: HashMap<String, RuleState>,
}

impl LexicalMatcher {
    /// Build a matcher from a custom mode, picking up only the rules that
    /// carry a `lexical_match`. Returns an empty matcher for modes with
    /// none (cheap no-op on every utterance).
    pub fn from_mode(mode: &CustomMode) -> Self {
        let rules = mode
            .coach_rules
            .iter()
            .filter_map(|r| {
                let lm = r.lexical_match.as_ref()?;
                let patterns: Vec<String> = lm
                    .patterns
                    .iter()
                    .map(|p| p.trim().to_lowercase())
                    .filter(|p| !p.is_empty())
                    .collect();
                if patterns.is_empty() {
                    return None;
                }
                Some(LexRule {
                    rule_id: r.id.clone(),
                    name: r.name.clone(),
                    emoji: if r.emoji_default.trim().is_empty() {
                        "🛑".to_string()
                    } else {
                        r.emoji_default.clone()
                    },
                    nudge_action: r.nudge_action.clone(),
                    patterns,
                    speaker: lm.speaker,
                })
            })
            .collect();
        Self {
            rules,
            state: HashMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Run every lexical rule against one finalized utterance. Returns the
    /// nudges to fire now (count-aware, debounced per rule).
    pub fn on_utterance(&mut self, text: &str, speaker: SpeakerId, t_anchor: f64) -> Vec<Nudge> {
        if self.rules.is_empty() {
            return Vec::new();
        }
        let lower = text.to_lowercase();
        let now = Instant::now();
        let mut out = Vec::new();

        for rule in &self.rules {
            if !speaker_matches(rule.speaker, speaker) {
                continue;
            }
            let hits: u32 = rule
                .patterns
                .iter()
                .map(|p| count_word_matches(&lower, p))
                .sum();
            if hits == 0 {
                continue;
            }

            let st = self.state.entry(rule.rule_id.clone()).or_insert(RuleState {
                count: 0,
                last_fired: None,
            });
            st.count += hits;

            let debounced = st
                .last_fired
                .is_some_and(|t| now.duration_since(t) < DEBOUNCE);
            if debounced {
                continue;
            }
            st.last_fired = Some(now);

            let total = st.count;
            let body = if total > 1 {
                format!("×{total} — {}", rule.nudge_action)
            } else {
                rule.nudge_action.clone()
            };

            out.push(Nudge {
                emoji: rule.emoji.clone(),
                label: rule.name.clone(),
                text: body,
                severity: "warn".to_string(),
                rule: rule.rule_id.clone(),
                evidence_quote: snippet(text),
                t_anchor,
                // Lexical count-updates are their own deterministic
                // surface, not one of the five coaching moves.
                nudge_type: None,
            });
        }
        out
    }
}

fn speaker_matches(want: LexicalSpeaker, got: SpeakerId) -> bool {
    match want {
        LexicalSpeaker::User => got == SpeakerId::Founder,
        LexicalSpeaker::Counterpart => got == SpeakerId::Prospect,
        LexicalSpeaker::Any => true,
    }
}

fn snippet(text: &str) -> String {
    let t = text.trim();
    if t.chars().count() > QUOTE_CAP {
        let capped: String = t.chars().take(QUOTE_CAP).collect();
        format!("{capped}…")
    } else {
        t.to_string()
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Count non-overlapping whole-word occurrences of `pat` in `hay` (both
/// already lowercase). A match is "whole-word" when the chars on either
/// side are not word bytes; non-ASCII bytes count as word bytes so we
/// never split mid-UTF-8. Multi-word patterns ("circle back") match with
/// boundaries only at the outer edges.
fn count_word_matches(hay: &str, pat: &str) -> u32 {
    if pat.is_empty() || pat.len() > hay.len() {
        return 0;
    }
    let hb = hay.as_bytes();
    let plen = pat.len();
    let mut count = 0u32;
    let mut from = 0usize;
    while let Some(rel) = hay[from..].find(pat) {
        let pos = from + rel;
        let before_ok = pos == 0 || !is_word_byte(hb[pos - 1]);
        let after_idx = pos + plen;
        let after_ok = after_idx >= hb.len() || !is_word_byte(hb[after_idx]);
        if before_ok && after_ok {
            count += 1;
        }
        from = pos + plen;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_word_only() {
        assert_eq!(count_word_matches("synergy synergy", "synergy"), 2);
        // substring inside another word must not match
        assert_eq!(count_word_matches("synergistic energy", "synergy"), 0);
        assert_eq!(count_word_matches("we have great synergy!", "synergy"), 1);
    }

    #[test]
    fn multi_word_phrase() {
        assert_eq!(
            count_word_matches("let's circle back on that", "circle back"),
            1
        );
        assert_eq!(count_word_matches("circleback", "circle back"), 0);
    }

    #[test]
    fn case_insensitive_via_lowered_input() {
        // callers lowercase before calling; emulate that here
        assert_eq!(count_word_matches(&"SYNERGY".to_lowercase(), "synergy"), 1);
    }
}

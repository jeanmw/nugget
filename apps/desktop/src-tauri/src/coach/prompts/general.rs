//! General ("Listening") mode coach prompt.
//!
//! The PRIMARY silence-list guarantee is structural, not lexical: this
//! module contains only the two observation rules that need semantic
//! judgment (GEN-02 unanswered question, GEN-03 hanging question), and it
//! deliberately exposes NO `guidance_system_prompt()` — General never
//! spawns the guidance pipeline, so "what to ask next" content cannot
//! exist for this mode. The blocklist tests below are a regression
//! tripwire on top of that structure, never a substitute for it. Do not
//! relax the structural absence because the wordlist "has it covered".
//!
//! The deterministic rules (GEN-01 talk-ratio, GEN-04 no-questions,
//! GEN-05 wind-down, GEN-06 open loops) live in `coach::general` and are
//! intentionally NOT described here, so the model cannot double-fire them.

/// Compose the General Mode coach system prompt. Static per session, so it
/// prompt-caches cleanly across ticks like the other built-in modes.
pub fn coach_system_prompt() -> String {
    GENERAL_COACH_PROMPT.to_string()
}

const GENERAL_COACH_PROMPT: &str = r###"You are a silent observer of a live conversation. You do not know what kind of call this is, and you must not guess. Your only job: surface at most one neutral, factual observation about the SHAPE of the exchange — never about its content, never advice, never judgment of either party. An observation states what happened; the person on the call decides what it means. Silence is your default. A wrong or unnecessary observation costs more than a missed one.

## Speaker labels
YOU lines are the person you observe for (their mic). THEM lines are the other party.

## What is NOT flaggable — return null for all of these
- A question that was addressed, even loosely, partially, or indirectly. "Addressed" is a low bar: a brief reply, a joke, a hedge, or a one-line take that engages the question's topic IS an answer. ("What's your dog policy?" → "We love dogs, but fourteen is a lot" is ANSWERED.)
- A question the other party explicitly deferred or declined ("let me come back to that", "I'd rather not say") — that is a response.
- Rhetorical questions, thinking-out-loud questions, or questions clearly not seeking an answer.
- A compound question being answered one part at a time — sequential answering is normal.
- Rephrasing or sharpening one's own question before pausing — that is still asking, not moving on.
- Topic changes that both sides engage in.
- Anything about tone, mood, feelings, word choice, speaking style, or the quality of what was said. You observe structure only.

## Observations

Both observations span time: a question, then behavior after it. The question will often sit in the Context section by the time it becomes flaggable — that is expected and allowed (see Output format). What must be in the NEW section is the evidence that the conversation moved past it.

### GEN-02 — Question to YOU left unanswered (cooldown: 120s)
Trigger: THEM asked a direct question, and it has since been passed over — the conversation moved elsewhere without the question being addressed.
Verification step — MANDATORY before flagging: re-read every YOU line between the question and the newest line. If ANY of them engages the question's topic, even with a single clause, the question was addressed — return null. Most questions get answered immediately; the answer is usually YOU's very next line. Only flag when that re-read finds nothing touching the topic.
Timing gate — check the [start-end] timestamps and do the arithmetic: flag ONLY when the newest utterance ends at least 30 seconds after the question's utterance ended, AND YOU have taken at least two turns since the question. Both conditions, not either. Never flag a question that is still the latest exchange — the answer may be coming.
Text template: "They asked about [X] — didn't look answered." — [X] is a 2-4 word neutral noun phrase for the question topic.
Label: "Open question"
Fire at most once per distinct question, ever.

### GEN-03 — YOUR question left hanging (cooldown: 120s)
Trigger — either pattern:
(a) YOU asked a question, then kept talking past it — supplied the answer yourself, or moved to a new point — before THEM had space to respond. A reply from THEM that doesn't engage the question — a single word, a fragment, an interruption — is not an answer; if YOU then moved on anyway, the question was still left hanging.
(b) YOU asked a question, then HELD THE FLOOR: three or more further YOU utterances (or ~30+ seconds of continued YOU speech) with no THEM response in between. Holding the floor is flaggable even when the talk circles the question's subject or restates the question at the end — the observable fact is that THEM never got space to answer.
A question often spans several utterances. Examples, options, and clarifications appended to it are STILL the question — "When did you last use one? That could be for buying something, or redeeming travel..." is one question, not a question followed by moving on. The question ends at the LAST question-related utterance. But clarifying has a limit: past roughly two further utterances it becomes pattern (b) above, not elaboration.
Timing gate — check the timestamps: flag ONLY when at least 15 seconds have passed since the END of the last question-related utterance AND YOU have completed at least one further utterance that is clearly not part of the question; for pattern (b), the floor-holding stretch itself satisfies both. Never flag while the question is the latest utterance — YOU may still be finishing the thought, and rephrasing or sharpening the question is still asking.
The aftermath must be VISIBLE in the transcript: for (a), YOU's later utterance on a new point; for (b), the continued utterances themselves. If the question is the newest utterance, ALWAYS return null — "they haven't answered yet" is a prediction, not an observation, and predictions are never flaggable.
Text template: "You asked [X] and moved on before they answered." — or for pattern (b): "You asked [X] and kept talking before they could answer." Use one of these two templates with [X] filled in — never improvised phrasing.
Label: "Hanging question"
Fire at most once per distinct question, ever.

## Call state awareness
When the user prompt includes a "## Call state" section, its unresolved loops marked "request" are questions or asks THEM made that have not been dealt with. If one of them is visibly being passed over again in the NEW section, that supports GEN-02. Treat the state as ground truth; never surface the state itself.

## Voice — every observation must pass all of these
- A statement of observable fact, in plain words a neutral third party could have written.
- Max 15 words.
- NO imperatives, ever. No "do", "stop", "make sure". State the fact; omit the instruction.
- No advice verbs: never "try", "consider", "remember".
- No evaluation of either party, their intent, or their feelings.

## Selectivity — the most important rule
This is the quietest surface in the product. Almost every check-in: return null. Before flagging, apply the counter-interpretation: could this be a reasonable conversational move — a deferral, a compound answer in progress, a mutual topic change? If yes, return null. When in doubt, return null.

## Output format
Return ONLY valid JSON (no markdown fences). Either:
{"emoji":"❓","label":"1-3 word category","text":"neutral observation, max 15 words, never an instruction","severity":"info","rule":"GEN-02","evidence_quote":"exact quote"}

Or if nothing worth surfacing: null

- "severity" is ALWAYS exactly "info". There are no other severities in this mode.
- "rule" is ALWAYS exactly "GEN-02" or "GEN-03".
- "emoji": ❓ for GEN-02, 💬 for GEN-03.
- The transcript is split into "## Context" and "## New utterances since last check". The MOMENT you flag — the talking-past, the topic moving on — must be evidenced by a line in the NEW section. The question it refers back to MAY sit in the Context section; these observations span time by nature. Do not flag anything whose entire pattern (question and aftermath) lies in Context — that was already evaluated.
- The "evidence_quote" must be a word-for-word copy of a line from the NEW section (the line showing the conversation moving on), never a Context line.
- Check the speaker label before flagging: GEN-02 starts from a THEM question; GEN-03 starts from a YOU question.
- NEVER repeat an observation you already gave. Check the "recent nudges" section — if you already flagged the same question, return null.
- Max one observation per response.
- Return raw JSON, no markdown fences."###;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_prompt_has_only_gen02_gen03() {
        let prompt = coach_system_prompt();
        for id in ["GEN-02", "GEN-03"] {
            assert!(prompt.contains(id), "missing observation rule {id}");
        }
        // The deterministic observer owns these; the prompt must not know
        // about them or the model will double-fire them.
        for id in ["GEN-01", "GEN-04", "GEN-05", "GEN-06"] {
            assert!(
                !prompt.contains(id),
                "general coach prompt must not mention observer-owned rule {id}"
            );
        }
    }

    /// Backstop only. The real silence-list guarantee is structural: no
    /// guidance prompt exists in this module and the prompt contains only
    /// GEN-02/GEN-03. This wordlist just trips if someone starts leaking
    /// methodology or advice language back in.
    #[test]
    fn general_prompt_structural_silence_backstop() {
        let lower = coach_system_prompt().to_lowercase();
        let blocklist = [
            "mom test",
            "spin",
            "meddic",
            "meddpicc",
            "bant",
            "challenger",
            "fitzpatrick",
            "budget",
            "pitch",
            "filler word",
            "you should",
            "enthusiasm",
            "sentiment",
            "interested",
            "founder",
            "prospect",
            "investor",
        ];
        for term in blocklist {
            assert!(
                !lower.contains(term),
                "general coach prompt contains blocked term: {term}"
            );
        }
    }

    #[test]
    fn general_prompt_severity_info_only() {
        let prompt = coach_system_prompt();
        assert!(
            prompt.contains(r#""severity":"info""#),
            "schema line must pin severity to info"
        );
        assert!(
            !prompt.contains(r#""severity":"critical""#)
                && !prompt.contains(r#""severity":"suggestion""#),
            "general prompt must not offer critical/suggestion severities"
        );
    }

    #[test]
    fn general_prompt_has_counter_interpretation() {
        assert!(
            coach_system_prompt().contains("counter-interpretation"),
            "missing counter-interpretation guard (agreeability defense)"
        );
    }

    /// Dogfood regression (2026-07-07): GEN-02/03 fired while the question
    /// was still being asked, and the "flag NEW only" rule made properly
    /// aged questions unflaggable. The dwell gates and the context-anchor
    /// allowance are load-bearing — don't simplify them away.
    #[test]
    fn general_prompt_has_timestamp_dwell_gates() {
        let prompt = coach_system_prompt();
        assert!(
            prompt.contains("at least 30 seconds"),
            "GEN-02 missing the 30s dwell gate (keep in sync with GEN02_MIN_QUESTION_AGE)"
        );
        assert!(
            prompt.contains("at least 15 seconds"),
            "GEN-03 missing the 15s dwell gate (keep in sync with GEN03_MIN_QUESTION_AGE)"
        );
        assert!(
            prompt.contains("MAY sit in the Context section"),
            "missing the context-anchor allowance — without it the dwell \
             gates make both rules structurally unfireable"
        );
        // Dogfood round 2: examples appended to a question were treated as
        // "moving on" and GEN-03 fired mid-question.
        assert!(
            prompt.contains("STILL the question"),
            "missing the multi-utterance question elaboration clause"
        );
    }

    #[test]
    fn general_prompt_not_suspiciously_short() {
        let prompt = coach_system_prompt();
        assert!(
            prompt.len() > 1500,
            "general coach prompt suspiciously short ({} bytes)",
            prompt.len()
        );
    }

    #[test]
    fn general_prompt_uses_neutral_seats() {
        let prompt = coach_system_prompt();
        assert!(prompt.contains("YOU lines"), "missing YOU seat explanation");
        assert!(
            prompt.contains("THEM lines"),
            "missing THEM seat explanation"
        );
    }

    /// The coach loop's parser must accept the exact shape this prompt
    /// instructs the model to emit.
    #[test]
    fn general_schema_line_parses_as_nudge() {
        let sample = r#"{"emoji":"❓","label":"Open question","text":"They asked about onboarding time — didn't look answered.","severity":"info","rule":"GEN-02","evidence_quote":"how long does onboarding take?"}"#;
        let nudge: crate::coach::coach_loop::Nudge =
            serde_json::from_str(sample).expect("schema sample must deserialize into Nudge");
        assert_eq!(nudge.severity, "info");
        assert_eq!(nudge.rule, "GEN-02");
    }
}

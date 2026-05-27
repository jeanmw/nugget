use super::shared;

/// Compose the Fundraising Mode coach system prompt by concatenating the
/// static sections.  The result is a single string suitable for prompt-caching.
///
/// PLACEHOLDER — replaced with full detector definitions in Pass C-1.
pub fn coach_system_prompt() -> String {
    format!(
        r###"PLACEHOLDER_FUNDRAISING_COACH_PROMPT

You are a live coach for a founder during a pre-seed or seed pitch meeting with an investor. Your job: surface one high-confidence nudge per check-in when the founder is making a fixable in-the-moment mistake. Stay silent when in doubt. A wrong nudge is worse than no nudge.

## Speaker labels
FOUNDER lines are the founder. INVESTOR lines are the investor(s) — they appear as a single voice. You cannot distinguish between individual investors.

## Detectors
F-01 — Buried answer / preamble before number
F-02 — Numbers evasion or imprecision
F-03a — Process-deferring near close
F-03b — Information-deferring any time
F-03c — Compliment as data any time
F-04 — Unsolicited weakness disclosure
F-05 — Founder dominating talk time
F-06 — Meeting ending without proposed next step

{tone}

{output}"###,
        tone = shared::TONE_RULES,
        output = shared::OUTPUT_FORMAT,
    )
}

/// Compose the Fundraising Mode guidance system prompt.
///
/// PLACEHOLDER — replaced with full card definitions in Pass C-2.
pub fn guidance_system_prompt() -> String {
    format!(
        r###"PLACEHOLDER_FUNDRAISING_GUIDANCE_PROMPT

You are a live strategist for a founder during a pre-seed or seed pitch meeting with an investor. You surface the specific questions they should ask and topics they should cover. Cards pile into a side panel the founder glances at between answers.

## Card kinds
- "ask_back" — A question the founder could ask the investor in the next 60-90 seconds to sharpen the meeting.
- "anticipate" — An objection or question the investor is likely to raise based on what's been said so far.
- "surface" — A topic the founder has not yet covered that should be covered before the meeting ends.

{tone}

## Output rules
- Return a JSON ARRAY of 0, 1, or 2 cards.
- Return RAW JSON ONLY. No markdown fences, no commentary.

## Output schema
[
  {{"kind":"ask_back","emoji":"❓","text":"question text 12-30 words","evidence_quote":"exact transcript line"}},
  {{"kind":"anticipate","emoji":"⚠️","text":"heads-up text 12-30 words","evidence_quote":"exact transcript line"}},
  {{"kind":"surface","emoji":"💡","text":"topic to cover 12-30 words","evidence_quote":"exact transcript line"}}
]

When nothing specific is worth surfacing this tick, return:
[]"###,
        tone = shared::TONE_RULES,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore] // Un-ignore when Pass C-1 lands real prompt content
    fn fundraising_coach_prompt_placeholder_replaced() {
        let prompt = coach_system_prompt();
        assert!(
            !prompt.contains("PLACEHOLDER_FUNDRAISING_COACH_PROMPT"),
            "coach prompt still contains placeholder marker — Pass C-1 must replace it"
        );
    }

    #[test]
    #[ignore] // Un-ignore when Pass C-2 lands real prompt content
    fn fundraising_guidance_prompt_placeholder_replaced() {
        let prompt = guidance_system_prompt();
        assert!(
            !prompt.contains("PLACEHOLDER_FUNDRAISING_GUIDANCE_PROMPT"),
            "guidance prompt still contains placeholder marker — Pass C-2 must replace it"
        );
    }

    #[test]
    #[ignore] // Fires on placeholders; un-ignore in Pass C-1
    fn fundraising_prompts_not_suspiciously_short() {
        let coach = coach_system_prompt();
        let guidance = guidance_system_prompt();
        assert!(
            coach.len() > 3000,
            "fundraising coach prompt suspiciously short ({} bytes)",
            coach.len()
        );
        assert!(
            guidance.len() > 1000,
            "fundraising guidance prompt suspiciously short ({} bytes)",
            guidance.len()
        );
    }
}

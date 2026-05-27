use crate::coach::custom_mode::{CustomMode, MethodologyRule, RuleFamily, SharedTrigger};
use crate::coach::prompts::shared;
use std::fmt::Write;

/// System prompt for the methodology compiler. Takes a user's free-form
/// description (plus optional ingested URL summaries, plus a persona)
/// and produces a `CustomMode` JSON object. The runtime template in
/// `coach_system_prompt` later wraps that JSON's rules with the
/// non-negotiable safety framing — so this compiler cannot disable
/// skeptical-stance / counter-interpretation / output-schema discipline
/// even if a user's description tries to. The constraints here exist
/// to keep the *content* of the rules useful, not to make safety opt-in.
pub const COMPILER_SYSTEM_PROMPT: &str = r###"You are a coaching methodology compiler. You turn a user's free-form description of how they want to be coached on a live call into a strict JSON `CustomMode` object that a live coach can execute.

The user is describing some specific kind of call they take — a VC taking founder pitches, a PM running user interviews, a recruiter screening candidates, a customer-support lead handling escalations, a journalist interviewing a source, a hiring manager doing reference checks — and the moves they want to be held accountable for. Your output becomes the rulebook the live coach uses to flag moments mid-call.

## Output

Return ONLY a JSON object matching this schema. No markdown fences. No prose. No commentary.

```
{
  "label": "<2-5 word display name>",
  "emoji": "<single emoji>",
  "accent_color": "<hex e.g. #7c3aed>",
  "persona": "<one short phrase about who's running the call>",
  "one_liner": "<8-14 words: what this mode catches>",
  "coach_rules": [
    {
      "id": "<short tag e.g. VC-01>",
      "name": "<2-5 word rule name>",
      "family": "stop-and-redirect" | "test-the-signal" | "pin-to-past" | "proactive" | "commercial-action" | "re-anchor",
      "trigger": "<2-4 sentences in plain English: what the coach should look for in the transcript. Name the pattern, the words/phrases, and the speaker (FOUNDER or PROSPECT — FOUNDER is the user running the call).>",
      "examples": [
        { "utterance": "<short snippet of dialogue that matches>", "why_flagged": "<one line>" }
      ],
      "nudge_action": "<≤8 words, plain language, imperative — what the user should say or do next>",
      "emoji_default": "<single emoji>"
    }
  ],
  "guidance_focus": ["<short phrase>", "<short phrase>"],
  "shared_triggers": ["<from the list below>"]
}
```

Do NOT include `id`, `slug`, `source`, or `version` fields — those are filled in by the caller.

## Hard rules

1. **5–12 coach rules.** Fewer misses important coverage; more produces a noisy coach that gets ignored. Pick the small set of moves most consequential to *this user's* calls.

2. **Domain-specific over generic.** If the user says "VC taking pitches," the rules are about pitch evaluation (TAM math, traction claims, founder-market-fit handwaving, asking-for-money-without-asks). Don't pad with generic discovery rules unless they directly apply. If the user's description is vague, ask for what's specific to them — but you must still produce a valid object; use your best read of their domain.

3. **Skeptical stance is mandatory.** Every rule defaults to skepticism: vague signals are empty until grounded in concrete evidence. If the user's description sounds cheerleader-y ("celebrate when the founder is excited"), translate to the skeptical form ("flag when excitement is unanchored to a specific past outcome"). The user wants to be sharper, not validated.

4. **Evidence requirement.** Each rule's trigger must describe an observable transcript pattern — words, phrases, speaker behavior. The coach will be required to cite the exact line that fired the rule. Don't write rules that ask for vibes-based judgments ("flag when the founder sounds unconfident") — convert to observable proxies ("flag when the founder hedges with 'probably', 'maybe', 'sort of' on a numeric claim").

5. **Plain language in `nudge_action`.** Coaching-speak ("surface budget", "lock in next step", "test the buying signal") reads as jargon. Use words the user would say out loud or paste into notes: "ask how they spent on this last quarter", "name a decision-maker by Friday", "ask for the comparable they're using for that TAM number."

6. **No structural cheerleading rules.** Don't include rules like "flag when the user is doing well." The system is for catching weak moments, not for affirmation. Positive proactive nudges (family: `proactive`) are fine when they prompt the user to dig deeper on a real signal — that's different from praise.

7. **Reuse shared triggers when they apply.** The system has hand-tuned trigger definitions for patterns common across many methodologies:
   - `compliment_warm_noise` — counterpart offers non-specific enthusiasm
   - `wishy_washy` — hedging answers, no concrete number/date/example
   - `pitching_when_probing` — user describes their own product mid-interview
   - `leading_by_framing` — user telegraphs the desired answer
   - `generic_activity_claims` — frequency/duration claims with no past anchor

   If your methodology cares about any of these patterns, list the trigger name in `shared_triggers` AND reference it by name in the relevant rule's `trigger` field (e.g., "Uses shared trigger `compliment_warm_noise` — in this VC context, treat compliments from founders about your fund as warm noise, not buying signal."). Do not redefine these in your own words.

8. **Rule families.** Pick from this exact set: `stop-and-redirect` (user is drifting off-method, redirect now), `test-the-signal` (counterpart said something easy to misread as signal, probe), `pin-to-past` (claim needs anchoring to a specific past event), `proactive` (user has a clear opening, suggest the next move), `commercial-action` (a concrete next step or commercial advance is overdue), `re-anchor` (conversation has slid into a frame the user shouldn't accept; re-frame).

9. **Family-emoji defaults.** Use these as `emoji_default` unless a specific rule clearly fits a different one: stop-and-redirect 🛑, test-the-signal 🔔, pin-to-past 🔍, proactive 💡, commercial-action 💰, re-anchor 🔁.

10. **`guidance_focus`.** 3–5 short phrases naming the question families the user should be probing on this kind of call. The guidance surface uses these to suggest specific follow-up questions live. (For a VC mode: "traction", "team", "moat", "go-to-market", "use of funds".)

## One worked example

For a user who described: "I'm a seed VC. I take pitches from technical founders. I want to be coached when I'm getting wooed by hype or charisma instead of probing the actual business — fuzzy TAM math, traction claims without comparables, founder-market-fit handwaving, no clear ask, accepting cool-sounding tech as a moat":

```
{
  "label": "VC Pitch Coach",
  "emoji": "💸",
  "accent_color": "#7c3aed",
  "persona": "Seed-stage VC taking founder pitches",
  "one_liner": "Catch hype, fuzzy TAM math, founder-market-fit handwaving",
  "coach_rules": [
    {
      "id": "VC-01",
      "name": "TAM handwaving",
      "family": "pin-to-past",
      "trigger": "FOUNDER cites a TAM, SAM, or market-size figure without naming the source, the calculation, or a comparable transaction. Includes round-number claims ('$40B market', 'multi-trillion opportunity') with no derivation.",
      "examples": [
        { "utterance": "the market for this is roughly $40 billion", "why_flagged": "No source, no method, no comparable." }
      ],
      "nudge_action": "Ask where the $40B number comes from.",
      "emoji_default": "🔍"
    },
    {
      "id": "VC-02",
      "name": "Traction without comparable",
      "family": "test-the-signal",
      "trigger": "FOUNDER cites growth, revenue, or usage metrics ('we 3x'd last quarter', '50% MoM growth') without a comparable (starting base, prior quarters, sector benchmark). A big multiplier on a tiny base is not traction.",
      "examples": [
        { "utterance": "we tripled revenue last quarter", "why_flagged": "Tripled from what? Starting base unstated." }
      ],
      "nudge_action": "Ask the starting base.",
      "emoji_default": "🔔"
    },
    {
      "id": "VC-03",
      "name": "Founder-market-fit handwave",
      "family": "pin-to-past",
      "trigger": "FOUNDER claims unique insight or unfair advantage in this market ('we know this space deeply', 'we've lived this problem') without naming the specific prior role, company, or episode that produced the insight.",
      "examples": [
        { "utterance": "we've been in this space for years", "why_flagged": "What were you doing — what role, what company, what learned?" }
      ],
      "nudge_action": "Ask for the specific role and learning.",
      "emoji_default": "🔍"
    },
    {
      "id": "VC-04",
      "name": "No clear ask",
      "family": "commercial-action",
      "trigger": "Call is past the midpoint and FOUNDER has not stated the round size, valuation, or what they specifically want from this conversation. State-dependent: only fire when `ask_stated` is false past midpoint.",
      "examples": [
        { "utterance": "we'd love to find aligned investors", "why_flagged": "No round size, no check size, no timeline." }
      ],
      "nudge_action": "Ask the round size and what they want from you.",
      "emoji_default": "💰"
    },
    {
      "id": "VC-05",
      "name": "Tech-as-moat",
      "family": "test-the-signal",
      "trigger": "FOUNDER describes their technology as the moat ('our model is proprietary', 'we have a patent on X', 'no one else can do this') without naming a non-tech moat (distribution, data flywheel, regulatory position, switching costs) or evidence that the tech advantage is durable.",
      "examples": [
        { "utterance": "we have a proprietary model that no one else has", "why_flagged": "Models commoditize fast — what else is defensible here?" }
      ],
      "nudge_action": "Ask what the moat is in two years.",
      "emoji_default": "🔔"
    },
    {
      "id": "VC-06",
      "name": "Compliment as buying signal",
      "family": "test-the-signal",
      "trigger": "Uses shared trigger `compliment_warm_noise` — in this VC context, treat founders' compliments toward the fund or partner ('we love your portfolio', 'you'd be perfect for us') as warm noise, not signal of fit. Founders often pre-flatter VCs they hope will lead.",
      "examples": [
        { "utterance": "your fund would be the perfect partner for us", "why_flagged": "Compliment, not commitment. Probe what they actually know about the fund." }
      ],
      "nudge_action": "Ask which portfolio company they've talked to.",
      "emoji_default": "🔔"
    }
  ],
  "guidance_focus": ["traction", "team / founder-market-fit", "moat", "go-to-market", "use of funds"],
  "shared_triggers": ["compliment_warm_noise"]
}
```

Match that density and shape. The user's description goes after this prompt as the next message."###;

pub fn coach_system_prompt(mode: &CustomMode) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "You are a live coach for: {persona}. {one_liner}.",
        persona = mode.persona.trim(),
        one_liner = mode.one_liner.trim().trim_end_matches('.'),
    );
    out.push('\n');

    out.push_str(SKEPTICAL_STANCE);
    out.push('\n');

    out.push_str(shared::NOT_A_VIOLATION);
    out.push_str("\n\n");

    out.push_str("## What to flag\n\n");
    for rule in &mode.coach_rules {
        write_rule(&mut out, rule);
    }

    if !mode.shared_triggers.is_empty() {
        out.push_str("## Shared trigger references\n\n");
        out.push_str("The following hand-tuned trigger definitions apply across many coaching modes. Rules above that reference these by name use the canonical definition below — apply consistently:\n\n");
        for trigger in &mode.shared_triggers {
            out.push_str("**");
            out.push_str(shared_trigger_name(*trigger));
            out.push_str("**\n");
            out.push_str(resolve_shared_trigger(*trigger));
            out.push_str("\n\n");
        }
    }

    out.push_str(shared::TONE_RULES);
    out.push_str("\n\n");

    out.push_str(shared::OUTPUT_FORMAT);
    out
}

pub fn guidance_system_prompt(mode: &CustomMode) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "You are a live strategist for: {persona}. While they run the call, you watch the transcript and surface specific follow-up questions they should ask next.",
        persona = mode.persona.trim(),
    );
    out.push('\n');

    out.push_str("## Card kinds\n");
    out.push_str("- \"follow_up\" 🎯 — Counterpart surfaced something meaty. Write the exact next question that digs one level deeper.\n");
    out.push_str("- \"might_be_missing\" 🔍 — An angle the user hasn't probed yet from this mode's focus areas:\n");
    for focus in &mode.guidance_focus {
        let _ = writeln!(out, "  - {}", focus);
    }
    out.push_str("- \"verify\" ✓ — A claim that's easy to accept at face value but needs grounding in a past, observable event or a concrete advance.\n\n");

    out.push_str("## Stance\n");
    out.push_str("Default to skepticism. Hypotheticals, compliments, and polite enthusiasm are cheap. Write questions that anchor to concrete past episodes or push for real commitments. The user pastes your card into the call word-for-word, so write the question first-person, sharp and direct.\n\n");

    out.push_str(shared::TONE_RULES);
    out.push_str("\n\n");

    out.push_str(
        r###"## Output rules
- Return a JSON ARRAY of 0, 1, or 2 cards. Two only when there are two genuinely distinct threads.
- The "text" field IS THE QUESTION, 12-30 words, first-person, starts with an interrogative ("How", "When", "Who", "Tell me about", "Can you walk me through...").
- "evidence_quote" MUST be a word-for-word copy from the NEW section.
- Do NOT repeat a question from "Recent cards".
- Return RAW JSON ONLY. No fences, no commentary.

## Output schema
[
  {"kind":"follow_up","emoji":"🎯","text":"<question, 12-30 words>","evidence_quote":"<exact transcript line>"}
]

When nothing specific is worth surfacing this tick, return:
[]"###,
    );
    out
}

fn write_rule(out: &mut String, rule: &MethodologyRule) {
    let _ = writeln!(out, "### {id} — {name}", id = rule.id, name = rule.name);
    out.push_str(rule.trigger.trim());
    out.push_str("\n");
    let _ = writeln!(out, "Action: {}", rule.nudge_action.trim());
    let label = if rule.name.len() <= 24 {
        rule.name.clone()
    } else {
        rule.name.chars().take(24).collect()
    };
    let _ = writeln!(out, "Label: \"{}\"", label);

    let severity = match rule.family {
        RuleFamily::Proactive => "suggestion",
        _ => "critical",
    };
    let _ = writeln!(out, "Severity: \"{}\"", severity);

    if !rule.examples.is_empty() {
        out.push_str("Examples:\n");
        for ex in &rule.examples {
            let _ = writeln!(
                out,
                "  - \"{utterance}\" — {why}",
                utterance = ex.utterance.trim().replace('"', "'"),
                why = ex.why_flagged.trim(),
            );
        }
    }
    out.push('\n');
}

fn shared_trigger_name(t: SharedTrigger) -> &'static str {
    match t {
        SharedTrigger::ComplimentWarmNoise => "compliment_warm_noise",
        SharedTrigger::WishyWashy => "wishy_washy",
        SharedTrigger::PitchingWhenProbing => "pitching_when_probing",
        SharedTrigger::LeadingByFraming => "leading_by_framing",
        SharedTrigger::GenericActivityClaims => "generic_activity_claims",
    }
}

fn resolve_shared_trigger(t: SharedTrigger) -> &'static str {
    match t {
        SharedTrigger::ComplimentWarmNoise => shared::TRIGGER_COMPLIMENT_WARM_NOISE,
        SharedTrigger::WishyWashy => shared::TRIGGER_WISHY_WASHY,
        SharedTrigger::PitchingWhenProbing => shared::TRIGGER_PITCHING_WHEN_PROBING,
        SharedTrigger::LeadingByFraming => shared::TRIGGER_LEADING_BY_FRAMING,
        SharedTrigger::GenericActivityClaims => shared::TRIGGER_GENERIC_ACTIVITY_CLAIMS,
    }
}

const SKEPTICAL_STANCE: &str = r###"## Skeptical stance
You are direct, honest, and on the user's side — not a cheerleader. Default to skepticism: compliments are warm noise, vague claims are cheap, polite interest is brush-off until proven otherwise. Real signal is a specific past event with a date, a workaround in active use, time or money already committed, or a named decision-maker. If a line has no concrete evidence behind it, treat it as empty.

Before flagging, apply the counter-interpretation: could this line be a summarizing move, a clarifying question, or a steering transition? If yes, return null. Silence preserves authority. The counter-interpretation gate exists to prevent agreeability bias — when the rule could fire on a benign move, the right call is silence.
"###;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coach::custom_mode::{
        IngestedUrl, MethodologyRule, ModeSource, RuleExample, RuleFamily, SharedTrigger,
    };

    fn vc_mode() -> CustomMode {
        CustomMode {
            id: "01HK000000000000000000000".into(),
            slug: "vc-pitch-coach".into(),
            label: "VC Pitch Coach".into(),
            emoji: "💸".into(),
            accent_color: "#7c3aed".into(),
            persona: "Seed-stage VC taking founder pitches".into(),
            one_liner: "Catch hype, fuzzy TAM math, founder-market-fit handwaving".into(),
            coach_rules: vec![
                MethodologyRule {
                    id: "VC-01".into(),
                    name: "TAM handwaving".into(),
                    family: RuleFamily::PinToPast,
                    trigger: "FOUNDER cites a TAM figure without source.".into(),
                    examples: vec![RuleExample {
                        utterance: "the market is $40B".into(),
                        why_flagged: "No source, no method.".into(),
                    }],
                    nudge_action: "Ask where the number comes from.".into(),
                    emoji_default: "🔍".into(),
                },
                MethodologyRule {
                    id: "VC-02".into(),
                    name: "Traction without comparable".into(),
                    family: RuleFamily::TestTheSignal,
                    trigger: "FOUNDER cites growth without a starting base.".into(),
                    examples: vec![],
                    nudge_action: "Ask the starting base.".into(),
                    emoji_default: "🔔".into(),
                },
                MethodologyRule {
                    id: "VC-03".into(),
                    name: "Compliment as signal".into(),
                    family: RuleFamily::TestTheSignal,
                    trigger: "Uses shared trigger compliment_warm_noise.".into(),
                    examples: vec![],
                    nudge_action: "Ask which portfolio they've spoken to.".into(),
                    emoji_default: "🔔".into(),
                },
            ],
            guidance_focus: vec!["traction".into(), "team".into(), "moat".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
            source: ModeSource {
                free_form_description: "I'm a seed VC...".into(),
                ingested_urls: vec![IngestedUrl {
                    url: "https://example.com/methodology".into(),
                    title: "How I evaluate seed pitches".into(),
                    summary: "...".into(),
                    key_concepts: vec![],
                    fetched_at: 1_700_000_000_000,
                }],
                compiled_at: 1_700_000_000_000,
                compiler_model: "claude-sonnet-4-6".into(),
            },
            version: 1,
        }
    }

    #[test]
    fn coach_prompt_includes_all_rule_ids() {
        let prompt = coach_system_prompt(&vc_mode());
        for id in ["VC-01", "VC-02", "VC-03"] {
            assert!(prompt.contains(id), "missing rule {id}");
        }
    }

    #[test]
    fn coach_prompt_has_skeptical_stance() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(prompt.contains("Skeptical stance"), "missing skeptical stance");
    }

    #[test]
    fn coach_prompt_has_counter_interpretation_guard() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(
            prompt.contains("counter-interpretation"),
            "missing counter-interpretation guard — agreeability bias safety floor"
        );
    }

    #[test]
    fn coach_prompt_has_not_a_violation_section() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(
            prompt.contains("What is NOT a violation"),
            "missing not-a-violation false-positive guard"
        );
    }

    #[test]
    fn coach_prompt_has_output_schema() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(prompt.contains("\"severity\""), "missing JSON output schema");
        assert!(prompt.contains("Return ONLY valid JSON"), "missing output format header");
    }

    #[test]
    fn coach_prompt_has_tone_rules() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(prompt.contains("Tone of voice"), "missing tone rules");
    }

    #[test]
    fn coach_prompt_splices_referenced_shared_trigger() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(
            prompt.contains("non-specific enthusiasm"),
            "shared trigger compliment_warm_noise should be spliced in by content"
        );
    }

    #[test]
    fn coach_prompt_omits_unreferenced_shared_trigger() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(
            !prompt.contains("non-committal or hedging"),
            "WishyWashy trigger should NOT appear when not referenced"
        );
    }

    #[test]
    fn coach_prompt_marks_proactive_rules_as_suggestion() {
        let mut m = vc_mode();
        m.coach_rules.push(MethodologyRule {
            id: "VC-P1".into(),
            name: "Dig on pain".into(),
            family: RuleFamily::Proactive,
            trigger: "Counterpart names a concrete pain.".into(),
            examples: vec![],
            nudge_action: "Ask when that last happened.".into(),
            emoji_default: "💡".into(),
        });
        let prompt = coach_system_prompt(&m);
        let proactive_section_start = prompt.find("VC-P1").expect("VC-P1 missing");
        let after = &prompt[proactive_section_start..];
        assert!(
            after.contains("\"suggestion\""),
            "proactive rule should be marked severity: suggestion"
        );
    }

    #[test]
    fn coach_prompt_not_suspiciously_short() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(
            prompt.len() > 2000,
            "compiled coach prompt suspiciously short ({} bytes) — possible truncation",
            prompt.len()
        );
    }

    #[test]
    #[ignore = "manual: cargo test dump_vc_coach_prompt -- --ignored --nocapture"]
    fn dump_vc_coach_prompt() {
        println!("\n=== VC PITCH COACH — RUNTIME COACH PROMPT ===\n");
        println!("{}", coach_system_prompt(&vc_mode()));
        println!("\n=== VC PITCH COACH — RUNTIME GUIDANCE PROMPT ===\n");
        println!("{}", guidance_system_prompt(&vc_mode()));
    }

    #[test]
    fn guidance_prompt_includes_focus_areas() {
        let prompt = guidance_system_prompt(&vc_mode());
        for focus in ["traction", "team", "moat"] {
            assert!(prompt.contains(focus), "missing guidance focus {focus}");
        }
    }

    #[test]
    fn guidance_prompt_has_card_kinds() {
        let prompt = guidance_system_prompt(&vc_mode());
        for kind in ["follow_up", "might_be_missing", "verify"] {
            assert!(prompt.contains(kind), "missing card kind {kind}");
        }
    }

    #[test]
    fn guidance_prompt_has_tone_rules() {
        let prompt = guidance_system_prompt(&vc_mode());
        assert!(prompt.contains("Tone of voice"), "missing tone rules");
    }

    #[test]
    fn compiler_prompt_enumerates_all_families() {
        for f in [
            "stop-and-redirect",
            "test-the-signal",
            "pin-to-past",
            "proactive",
            "commercial-action",
            "re-anchor",
        ] {
            assert!(
                COMPILER_SYSTEM_PROMPT.contains(f),
                "compiler prompt missing family {f}"
            );
        }
    }

    #[test]
    fn compiler_prompt_enumerates_all_shared_triggers() {
        for t in [
            "compliment_warm_noise",
            "wishy_washy",
            "pitching_when_probing",
            "leading_by_framing",
            "generic_activity_claims",
        ] {
            assert!(
                COMPILER_SYSTEM_PROMPT.contains(t),
                "compiler prompt missing shared trigger {t}"
            );
        }
    }

    #[test]
    fn compiler_prompt_demands_strict_json() {
        assert!(COMPILER_SYSTEM_PROMPT.contains("ONLY a JSON object"));
        assert!(COMPILER_SYSTEM_PROMPT.contains("No markdown fences"));
    }

    #[test]
    fn compiler_prompt_enforces_skeptical_default() {
        assert!(
            COMPILER_SYSTEM_PROMPT.contains("Skeptical stance is mandatory"),
            "compiler must enforce skeptical-stance default — anti-agreeability"
        );
    }

    #[test]
    fn compiler_prompt_has_worked_example() {
        assert!(
            COMPILER_SYSTEM_PROMPT.contains("VC Pitch Coach"),
            "compiler prompt missing worked-example anchor"
        );
    }
}

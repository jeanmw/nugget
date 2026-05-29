use crate::coach::custom_mode::{CustomMode, MethodologyRule, RuleFamily, SharedTrigger};
use crate::coach::prompts::shared;
use std::fmt::Write;

// The compiler system prompt used to live here, but the desktop no
// longer calls Anthropic directly for compilation — that path moved
// to the backend's `/v1/modes/compile`. The canonical prompt is now
// in `services/backend/src/lib/custom_mode_compiler_prompt.ts`.
// `coach_system_prompt` and `guidance_system_prompt` below still need
// to run on the desktop at session start to render the runtime
// coach/guidance prompts for a stored `CustomMode`.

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
                    lexical_match: None,
                },
                MethodologyRule {
                    id: "VC-02".into(),
                    name: "Traction without comparable".into(),
                    family: RuleFamily::TestTheSignal,
                    trigger: "FOUNDER cites growth without a starting base.".into(),
                    examples: vec![],
                    nudge_action: "Ask the starting base.".into(),
                    emoji_default: "🔔".into(),
                    lexical_match: None,
                },
                MethodologyRule {
                    id: "VC-03".into(),
                    name: "Compliment as signal".into(),
                    family: RuleFamily::TestTheSignal,
                    trigger: "Uses shared trigger compliment_warm_noise.".into(),
                    examples: vec![],
                    nudge_action: "Ask which portfolio they've spoken to.".into(),
                    emoji_default: "🔔".into(),
                    lexical_match: None,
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
        assert!(
            prompt.contains("Skeptical stance"),
            "missing skeptical stance"
        );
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
        assert!(
            prompt.contains("\"severity\""),
            "missing JSON output schema"
        );
        assert!(
            prompt.contains("Return ONLY valid JSON"),
            "missing output format header"
        );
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
            lexical_match: None,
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
}

use crate::coach::custom_mode::{
    CustomMode, MethodologyRule, RuleTarget, SharedTrigger, DEFAULT_COUNTERPART_LABEL,
    DEFAULT_USER_LABEL,
};
#[cfg(test)]
use crate::coach::custom_mode::RuleFamily;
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
    let level = mode.nudge_level.clamp(1, 5);
    let user_label = mode.user_label_or_default();
    let counterpart_label = mode.counterpart_label_or_default();
    // The seat-aware path activates when a rule the MODEL will actually
    // see targets the counterpart (timer rules are excluded below, so
    // they must not flip the guardrails on their own), or when the mode
    // renames either seat. Performer-seat modes with the historical
    // FOUNDER/PROSPECT labels render exactly as before.
    let seat_aware = mode
        .llm_coach_rules()
        .any(|r| matches!(r.target, RuleTarget::Counterpart | RuleTarget::Any))
        || user_label != DEFAULT_USER_LABEL
        || counterpart_label != DEFAULT_COUNTERPART_LABEL;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "You are a live coach for: {persona}. {one_liner}.",
        persona = mode.persona.trim(),
        one_liner = mode.one_liner.trim().trim_end_matches('.'),
    );
    if seat_aware {
        let _ = writeln!(
            out,
            "You are coaching {user_label}; the other party on the call is {counterpart_label}. \
             Each rule names which of them it watches — flag a line ONLY when it matches a rule \
             AND is spoken by that rule's target speaker."
        );
    }
    out.push('\n');

    out.push_str(SKEPTICAL_STANCE);
    out.push('\n');

    out.push_str(nudge_sensitivity_block(level));
    out.push('\n');

    out.push_str(shared::NOT_A_VIOLATION);
    out.push_str("\n\n");

    out.push_str("## What to flag\n\n");
    // Timer rules are served by the deterministic transcript-time observer
    // (`coach::timers`) — the model cannot measure elapsed time and
    // fabricates durations when asked to, so they never reach the prompt.
    for rule in mode.llm_coach_rules() {
        write_rule(&mut out, rule, seat_aware, user_label, counterpart_label);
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

    out.push_str(if seat_aware {
        shared::TONE_RULES_SEATED
    } else {
        shared::TONE_RULES
    });
    out.push_str("\n\n");

    out.push_str(if seat_aware {
        shared::OUTPUT_FORMAT_SEATED
    } else {
        shared::OUTPUT_FORMAT
    });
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
        r###"## Selectivity — the most important rule
You are not a running commentary. MOST check-ins should produce nothing. Return an empty array `[]` unless a card would change the user's very next move. One card maximum — never two. A card the user doesn't act on is noise that trains them to ignore the panel, so silence is the default and a card is the exception. When unsure, return `[]`.

## Priority
Tag every card you emit:
- "high" — time-sensitive AND high-confidence AND outcome-changing right now. Reserve "high" for the rare card worth interrupting the user for.
- "normal" — genuinely useful, but fine if not acted on this instant.
Default to "normal". If you find yourself tagging most cards "high", you are miscalibrated.

## Output rules
- Return a JSON ARRAY of 0 or 1 card.
- The "text" field IS THE QUESTION, ≤20 words, first-person, starts with an interrogative ("How", "When", "Who", "Tell me about", "Can you walk me through...").
- "evidence_quote" MUST be a word-for-word copy from the NEW section.
- Do NOT repeat a question from "Recent cards", and do NOT raise something the user is already addressing.
- Return RAW JSON ONLY. No fences, no commentary.

## Output schema
[
  {"kind":"follow_up","priority":"normal","emoji":"🎯","text":"<question, ≤20 words>","evidence_quote":"<exact transcript line>"}
]

Almost every tick, nothing clears that bar — return:
[]"###,
    );
    out
}

fn nudge_sensitivity_block(level: u8) -> &'static str {
    match level {
        1 => {
            r###"## Nudge sensitivity: minimal
Only flag clear, high-confidence violations where the evidence is unambiguous. When in doubt, stay silent — one well-placed nudge is worth more than several uncertain ones. Apply the counter-interpretation generously: if there is any reasonable non-violating reading of the line, return null. Reserve nudges for moments that genuinely risk derailing the conversation.
"###
        }
        2 => {
            r###"## Nudge sensitivity: low
Flag violations when you have strong confidence, but lean toward silence on borderline cases. Apply the counter-interpretation fairly: if a reasonable alternative reading exists, return null. Better to miss a minor issue than to interrupt with a marginal nudge.
"###
        }
        // 3 is the default — balanced
        3 => {
            r###"## Nudge sensitivity: balanced
Flag clear violations with high confidence, but keep the default posture conservative. Apply the counter-interpretation honestly: if the line could reasonably be a summarizing move, a steering transition, a clarifying question, or normal conversational setup, return null. Prefer fewer, higher-signal nudges over frequent marginal coaching. When the evidence is solid and useful in the moment, flag it. When it's ambiguous, stay silent.
"###
        }
        4 => {
            r###"## Nudge sensitivity: active
Flag violations with moderate confidence — you don't need to be certain to nudge, but you still need evidence in the transcript. Apply the counter-interpretation, but don't stretch for excuses: if the dominant reading looks like a violation, flag it even if a charitable interpretation exists. Surface patterns early before they become habits.
"###
        }
        _ => {
            r###"## Nudge sensitivity: maximum
Flag any plausible violation — surface issues early and often so the user can course-correct in real time. Still apply the rules as written and still require an evidence_quote from the transcript, but lower your threshold for what counts as a clear violation. When a line could go either way, flag it. The user prefers more coaching over more silence.
"###
        }
    }
}

fn write_rule(
    out: &mut String,
    rule: &MethodologyRule,
    seat_aware: bool,
    user_label: &str,
    counterpart_label: &str,
) {
    let _ = writeln!(out, "### {id} — {name}", id = rule.id, name = rule.name);
    out.push_str(rule.trigger.trim());
    out.push_str("\n");
    if seat_aware {
        let watch = match rule.target {
            RuleTarget::User => format!("{user_label} (the person you're coaching)"),
            RuleTarget::Counterpart => format!("{counterpart_label} (the other party)"),
            RuleTarget::Any => "either speaker".to_string(),
        };
        let _ = writeln!(out, "Watch: {watch}");
    }
    let _ = writeln!(out, "Action: {}", rule.nudge_action.trim());
    let label = if rule.name.len() <= 24 {
        rule.name.clone()
    } else {
        rule.name.chars().take(24).collect()
    };
    let _ = writeln!(out, "Label: \"{}\"", label);

    // Severity is no longer written into the prompt: it derives from the
    // rule FAMILY in Rust (`coach::nudge_type::TypingPolicy` — same map
    // as before: only StopAndRedirect and CommercialAction interrupt),
    // because the model's self-labelled severity carried no signal (96%
    // critical, 2026-07 review).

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
        IngestedUrl, LexicalMatch, LexicalSpeaker, MethodologyRule, ModeSource, RuleExample,
        RuleFamily, RuleTarget, SharedTrigger,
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
                    target: RuleTarget::User,
                    lexical_match: None,
                    timer_match: None,
                },
                MethodologyRule {
                    id: "VC-02".into(),
                    name: "Traction without comparable".into(),
                    family: RuleFamily::TestTheSignal,
                    trigger: "FOUNDER cites growth without a starting base.".into(),
                    examples: vec![],
                    nudge_action: "Ask the starting base.".into(),
                    emoji_default: "🔔".into(),
                    target: RuleTarget::User,
                    lexical_match: None,
                    timer_match: None,
                },
                MethodologyRule {
                    id: "VC-03".into(),
                    name: "Compliment as signal".into(),
                    family: RuleFamily::TestTheSignal,
                    trigger: "Uses shared trigger compliment_warm_noise.".into(),
                    examples: vec![],
                    nudge_action: "Ask which portfolio they've spoken to.".into(),
                    emoji_default: "🔔".into(),
                    target: RuleTarget::User,
                    lexical_match: None,
                    timer_match: None,
                },
            ],
            guidance_focus: vec!["traction".into(), "team".into(), "moat".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
            nudge_level: 3,
            user_label: None,
            counterpart_label: None,
            source: ModeSource {
                free_form_description: "I'm a seed VC...".into(),
                ingested_urls: vec![IngestedUrl {
                    url: "https://example.com/methodology".into(),
                    title: "How I evaluate seed pitches".into(),
                    summary: "...".into(),
                    key_concepts: vec![],
                    fetched_at: 1_700_000_000_000,
                    insufficient_content: false,
                }],
                compiled_at: 1_700_000_000_000,
                compiler_model: "claude-sonnet-4-6".into(),
            },
            version: 1,
        }
    }

    // ── Seat orientation ──

    #[test]
    fn performer_mode_renders_legacy_guardrails_byte_for_byte() {
        // All rules target the user + default labels = the historical
        // performer seat. This MUST render exactly as before seat support
        // existed, so every shipped mode is untouched.
        let mut m = vc_mode();
        for r in &mut m.coach_rules {
            r.target = RuleTarget::User;
        }
        m.user_label = None;
        m.counterpart_label = None;
        let p = coach_system_prompt(&m);
        // Legacy guardrails present verbatim.
        assert!(p.contains("Do not flag a FOUNDER line for something the PROSPECT said"));
        assert!(p.contains("Critique the founder's *move*, not the prospect's character"));
        // No seat-aware additions leak into the performer path.
        assert!(!p.contains("Watch:"));
        assert!(!p.contains("the other party on the call"));
    }

    #[test]
    fn counterpart_rule_switches_to_seat_aware_guardrails() {
        let mut m = vc_mode();
        m.coach_rules[0].target = RuleTarget::Counterpart;
        let p = coach_system_prompt(&m);
        // The prohibitive "don't flag the counterpart" instruction is gone.
        assert!(!p.contains("Do not flag a FOUNDER line for something the PROSPECT said"));
        assert!(!p.contains("Critique the founder's *move*, not the prospect's character"));
        // Per-rule target annotation is present.
        assert!(p.contains("Watch:"));
        // Output schema still intact.
        assert!(p.contains("Return ONLY valid JSON"));
    }

    #[test]
    fn seat_aware_header_and_watch_lines_use_mode_labels() {
        let mut m = vc_mode();
        m.coach_rules[0].target = RuleTarget::Counterpart;
        m.user_label = Some("YOU".into());
        m.counterpart_label = Some("FOUNDER".into());
        let p = coach_system_prompt(&m);
        assert!(p.contains("You are coaching YOU"));
        assert!(p.contains("the other party on the call is FOUNDER"));
        // The counterpart-targeted rule names FOUNDER as the watched speaker.
        assert!(p.contains("Watch: FOUNDER"));
    }

    #[test]
    fn custom_labels_alone_trigger_seat_aware_path() {
        // Even with all user-targeted rules, non-default labels must render
        // the seat-aware header so the labels are explained to the model.
        let mut m = vc_mode();
        for r in &mut m.coach_rules {
            r.target = RuleTarget::User;
        }
        m.user_label = Some("INTERVIEWER".into());
        m.counterpart_label = Some("CANDIDATE".into());
        let p = coach_system_prompt(&m);
        assert!(p.contains("You are coaching INTERVIEWER"));
        assert!(p.contains("Watch: INTERVIEWER"));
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
            prompt.contains("\"evidence_quote\""),
            "missing JSON output schema"
        );
        assert!(
            prompt.contains("Return ONLY valid JSON"),
            "missing output format header"
        );
        // Track A: severity died as a model field — it derives from the
        // rule family in Rust (TypingPolicy), so the prompt must not ask
        // the model for it (96% self-labelled critical carried no signal).
        assert!(
            !prompt.contains("\"severity\""),
            "severity must not be model-authored"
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
            target: RuleTarget::User,
            lexical_match: None,
                    timer_match: None,
        });
        let prompt = coach_system_prompt(&m);
        assert!(prompt.contains("VC-P1"), "VC-P1 missing");
        // Severity moved out of the prompt entirely (Track A) — the
        // family→tier map lives in TypingPolicy and is tested there.
        assert!(
            !prompt.contains("Severity:"),
            "per-rule severity lines must not be in the prompt"
        );
    }

    #[test]
    fn severity_maps_families_to_interrupt_vs_ambient() {
        // Phase 1 item 7's map, now enforced in Rust (Track A): only the
        // act-NOW families render critical — and it no longer depends on
        // the model honoring a prompt instruction at all. This guards
        // the TypingPolicy wiring for custom modes end to end.
        let mut m = vc_mode();
        m.coach_rules[0].family = RuleFamily::StopAndRedirect;
        m.coach_rules[1].family = RuleFamily::TestTheSignal;
        m.coach_rules[2].family = RuleFamily::CommercialAction;
        let typing =
            crate::coach::nudge_type::TypingPolicy::for_mode(&format!("custom:{}", m.id), Some(&m));
        let mut check = |idx: usize, severity: &str, slug: &str| {
            let mut n = crate::coach::coach_loop::Nudge {
                emoji: "🎯".into(),
                label: m.coach_rules[idx].name.clone(),
                text: "Ask them the question now.".into(),
                severity: "critical".into(),
                rule: crate::coach::suppress::normalize_rule(&m.coach_rules[idx].id),
                evidence_quote: String::new(),
                t_anchor: 1.0,
                nudge_type: None,
            };
            typing.apply(&mut n);
            assert_eq!(n.severity, severity, "rule {}", m.coach_rules[idx].id);
            assert_eq!(n.nudge_type.as_deref(), Some(slug));
        };
        check(0, "critical", "flag");
        check(1, "suggestion", "pin");
        check(2, "critical", "commit");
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

    // ── Nudge-level test fixtures ──

    fn no_synergy_mode(level: u8) -> CustomMode {
        CustomMode {
            id: "01SYNERGY0000000000000000".into(),
            slug: "no-synergy".into(),
            label: "No Synergy".into(),
            emoji: "🚫".into(),
            accent_color: "#ef4444".into(),
            persona: "Business meeting participant".into(),
            one_liner: "Flag any use of the word synergy".into(),
            coach_rules: vec![MethodologyRule {
                id: "NS-01".into(),
                name: "Synergy banned".into(),
                family: RuleFamily::StopAndRedirect,
                trigger:
                    "FOUNDER uses the word synergy or any inflection (synergies, synergistic)."
                        .into(),
                examples: vec![
                    RuleExample {
                        utterance: "there's a lot of synergy between our teams".into(),
                        why_flagged: "Used the banned word synergy.".into(),
                    },
                    RuleExample {
                        utterance: "we see synergistic opportunities here".into(),
                        why_flagged: "Synergistic is an inflection of synergy.".into(),
                    },
                ],
                nudge_action: "Rephrase without the word synergy.".into(),
                emoji_default: "🚫".into(),
                target: RuleTarget::User,
                lexical_match: Some(LexicalMatch {
                    patterns: vec!["synergy".into(), "synergies".into(), "synergistic".into()],
                    speaker: LexicalSpeaker::User,
                }),
                    timer_match: None,
            }],
            guidance_focus: vec![],
            shared_triggers: vec![],
            nudge_level: level,
            user_label: None,
            counterpart_label: None,
            source: ModeSource {
                free_form_description: "Don't say synergy.".into(),
                ingested_urls: vec![],
                compiled_at: 1_700_000_000_000,
                compiler_model: "claude-sonnet-4-6".into(),
            },
            version: 1,
        }
    }

    fn product_interview_mode(level: u8) -> CustomMode {
        CustomMode {
            id: "01PRODINT0000000000000000".into(),
            slug: "product-interview-guide".into(),
            label: "Product Interview Guide".into(),
            emoji: "📋".into(),
            accent_color: "#3b82f6".into(),
            persona: "Product manager running a user research interview".into(),
            one_liner: "Keep the conversation on real past behavior, not hypotheticals".into(),
            coach_rules: vec![
                MethodologyRule {
                    id: "PI-01".into(),
                    name: "Hypothetical question".into(),
                    family: RuleFamily::TestTheSignal,
                    trigger: "FOUNDER asks a would-you / could-you / hypothetical question instead of grounding in past behavior.".into(),
                    examples: vec![RuleExample {
                        utterance: "would you use a tool that does X?".into(),
                        why_flagged: "Hypothetical — ask about the last time they actually needed X.".into(),
                    }],
                    nudge_action: "Reframe as a past-behavior question.".into(),
                    emoji_default: "🔔".into(),
                    target: RuleTarget::User,
                    lexical_match: None,
                    timer_match: None,
                },
                MethodologyRule {
                    id: "PI-02".into(),
                    name: "Leading question".into(),
                    family: RuleFamily::StopAndRedirect,
                    trigger: "FOUNDER frames the question in a way that telegraphs the desired answer.".into(),
                    examples: vec![RuleExample {
                        utterance: "don't you think it would be better if...".into(),
                        why_flagged: "Leading — let the interviewee describe their own experience.".into(),
                    }],
                    nudge_action: "Ask an open-ended question instead.".into(),
                    emoji_default: "🛑".into(),
                    target: RuleTarget::User,
                    lexical_match: None,
                    timer_match: None,
                },
                MethodologyRule {
                    id: "PI-03".into(),
                    name: "Pitching solution".into(),
                    family: RuleFamily::StopAndRedirect,
                    trigger: "FOUNDER describes their product or solution instead of asking about the user's world.".into(),
                    examples: vec![],
                    nudge_action: "Stop pitching — ask about their current workflow.".into(),
                    emoji_default: "🛑".into(),
                    target: RuleTarget::User,
                    lexical_match: None,
                    timer_match: None,
                },
            ],
            guidance_focus: vec![
                "workflow and process".into(),
                "pain points and workarounds".into(),
                "frequency and recency of the problem".into(),
            ],
            shared_triggers: vec![
                SharedTrigger::PitchingWhenProbing,
                SharedTrigger::LeadingByFraming,
            ],
            nudge_level: level,
            user_label: None,
            counterpart_label: None,
            source: ModeSource {
                free_form_description: "Product manager user interview — stay on real behavior.".into(),
                ingested_urls: vec![],
                compiled_at: 1_700_000_000_000,
                compiler_model: "claude-sonnet-4-6".into(),
            },
            version: 1,
        }
    }

    fn combined_mode(level: u8) -> CustomMode {
        let mut m = product_interview_mode(level);
        m.id = "01COMBINED000000000000000".into();
        m.slug = "combined-no-synergy-interview".into();
        m.label = "Interview (no synergy)".into();
        m.emoji = "📋".into();
        m.one_liner = "Product interview guide that also bans the word synergy".into();
        let synergy_rule = no_synergy_mode(level)
            .coach_rules
            .into_iter()
            .next()
            .unwrap();
        m.coach_rules.push(synergy_rule);
        m
    }

    // ── Nudge-level: sensitivity block present and correct ──

    #[test]
    fn nudge_level_default_is_balanced() {
        let prompt = coach_system_prompt(&vc_mode());
        assert!(
            prompt.contains("Nudge sensitivity: balanced"),
            "default nudge_level=3 should produce 'balanced'"
        );
    }

    #[test]
    fn nudge_level_1_is_minimal() {
        let mut m = vc_mode();
        m.nudge_level = 1;
        let prompt = coach_system_prompt(&m);
        assert!(
            prompt.contains("Nudge sensitivity: minimal"),
            "level 1 should produce 'minimal'"
        );
        assert!(
            prompt.contains("high-confidence violations"),
            "level 1 should instruct for high-confidence only"
        );
    }

    #[test]
    fn nudge_level_5_is_maximum() {
        let mut m = vc_mode();
        m.nudge_level = 5;
        let prompt = coach_system_prompt(&m);
        assert!(
            prompt.contains("Nudge sensitivity: maximum"),
            "level 5 should produce 'maximum'"
        );
        assert!(
            prompt.contains("lower your threshold"),
            "level 5 should instruct to lower threshold"
        );
    }

    #[test]
    fn nudge_level_clamped_above_5() {
        let mut m = vc_mode();
        m.nudge_level = 255;
        let prompt = coach_system_prompt(&m);
        assert!(
            prompt.contains("Nudge sensitivity: maximum"),
            "out-of-range level should clamp to 5/maximum"
        );
    }

    #[test]
    fn nudge_level_clamped_below_1() {
        let mut m = vc_mode();
        m.nudge_level = 0;
        let prompt = coach_system_prompt(&m);
        assert!(
            prompt.contains("Nudge sensitivity: minimal"),
            "zero should clamp to 1/minimal"
        );
    }

    // ── No-synergy mode: nudge level respects the lexical rule ──

    #[test]
    fn no_synergy_mode_has_lexical_rule_at_all_levels() {
        for level in 1..=5 {
            let prompt = coach_system_prompt(&no_synergy_mode(level));
            assert!(
                prompt.contains("NS-01"),
                "level {level}: no-synergy mode must include rule NS-01"
            );
            assert!(
                prompt.contains("synergy"),
                "level {level}: prompt must mention 'synergy'"
            );
        }
    }

    #[test]
    fn no_synergy_mode_sensitivity_varies_by_level() {
        let p1 = coach_system_prompt(&no_synergy_mode(1));
        let p5 = coach_system_prompt(&no_synergy_mode(5));
        assert!(p1.contains("minimal"), "level 1 should be minimal");
        assert!(p5.contains("maximum"), "level 5 should be maximum");
    }

    #[test]
    fn no_synergy_mode_preserves_core_guardrails() {
        let prompt = coach_system_prompt(&no_synergy_mode(5));
        assert!(
            prompt.contains("counter-interpretation"),
            "even at max level, counter-interpretation gate must be present"
        );
        assert!(
            prompt.contains("What is NOT a violation"),
            "even at max level, not-a-violation section must be present"
        );
        assert!(
            prompt.contains("Skeptical stance"),
            "even at max level, skeptical stance must be present"
        );
    }

    // ── Product interview guide: nudge level with shared triggers ──

    #[test]
    fn product_interview_has_all_rules_at_all_levels() {
        for level in 1..=5 {
            let prompt = coach_system_prompt(&product_interview_mode(level));
            for id in ["PI-01", "PI-02", "PI-03"] {
                assert!(
                    prompt.contains(id),
                    "level {level}: product interview mode must include rule {id}"
                );
            }
        }
    }

    #[test]
    fn product_interview_has_shared_triggers() {
        let prompt = coach_system_prompt(&product_interview_mode(3));
        assert!(
            prompt.contains("pitching_when_probing"),
            "should include pitching_when_probing shared trigger"
        );
        assert!(
            prompt.contains("leading_by_framing"),
            "should include leading_by_framing shared trigger"
        );
    }

    #[test]
    fn product_interview_preserves_guardrails_at_max() {
        let prompt = coach_system_prompt(&product_interview_mode(5));
        assert!(
            prompt.contains("What is NOT a violation"),
            "not-a-violation section must survive at max nudge level"
        );
        assert!(
            prompt.contains("counter-interpretation"),
            "counter-interpretation gate must survive at max nudge level"
        );
    }

    #[test]
    fn product_interview_guidance_unaffected_by_nudge_level() {
        let g1 = guidance_system_prompt(&product_interview_mode(1));
        let g5 = guidance_system_prompt(&product_interview_mode(5));
        assert_eq!(
            g1, g5,
            "guidance prompt should be identical regardless of nudge level"
        );
    }

    // ── Combined mode: both rule sets + nudge level ──

    #[test]
    fn combined_mode_has_all_rules() {
        let prompt = coach_system_prompt(&combined_mode(3));
        for id in ["PI-01", "PI-02", "PI-03", "NS-01"] {
            assert!(prompt.contains(id), "combined mode must include rule {id}");
        }
    }

    #[test]
    fn combined_mode_sensitivity_varies() {
        let p1 = coach_system_prompt(&combined_mode(1));
        let p3 = coach_system_prompt(&combined_mode(3));
        let p5 = coach_system_prompt(&combined_mode(5));
        assert!(p1.contains("minimal"));
        assert!(p3.contains("balanced"));
        assert!(p5.contains("maximum"));
    }

    #[test]
    fn combined_mode_preserves_shared_triggers() {
        let prompt = coach_system_prompt(&combined_mode(3));
        assert!(
            prompt.contains("pitching_when_probing"),
            "combined mode should carry pitching_when_probing from interview rules"
        );
    }

    #[test]
    fn combined_mode_preserves_synergy_ban_at_min() {
        let prompt = coach_system_prompt(&combined_mode(1));
        assert!(
            prompt.contains("synergy"),
            "synergy ban must be present even at minimal nudge level"
        );
        assert!(
            prompt.contains("NS-01"),
            "NS-01 rule must be present at minimal nudge level"
        );
    }

    #[test]
    fn combined_mode_preserves_all_guardrails() {
        for level in [1, 3, 5] {
            let prompt = coach_system_prompt(&combined_mode(level));
            assert!(
                prompt.contains("Skeptical stance"),
                "level {level}: skeptical stance must be present"
            );
            assert!(
                prompt.contains("counter-interpretation"),
                "level {level}: counter-interpretation must be present"
            );
            assert!(
                prompt.contains("What is NOT a violation"),
                "level {level}: not-a-violation must be present"
            );
            assert!(
                prompt.contains("Tone of voice"),
                "level {level}: tone rules must be present"
            );
            assert!(
                prompt.contains("Return ONLY valid JSON"),
                "level {level}: output format must be present"
            );
        }
    }

    #[test]
    fn combined_mode_not_suspiciously_short_at_any_level() {
        for level in 1..=5 {
            let prompt = coach_system_prompt(&combined_mode(level));
            assert!(
                prompt.len() > 2000,
                "level {level}: combined prompt suspiciously short ({} bytes)",
                prompt.len()
            );
        }
    }
}

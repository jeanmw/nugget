//! Practice personas: the compiled artifact the counterpart plays.
//!
//! A `PracticePersona` is deliberately NOT a `CustomMode`: coach rules
//! describe what to FLAG, a persona describes how to BEHAVE — and
//! anything living in custom_modes.json becomes a live-selector swap
//! candidate on real calls. Built-in archetypes are checked-in compiled
//! JSON fixtures (`personas/*.json`) in exactly the shape the server-side
//! persona compiler emits, so every fixture doubles as a compiler target
//! example. User-authored personas come back from `/v1/personas/compile`
//! as a `CompiledPersona` and are minted into a `PracticePersona` here.
//!
//! The universal spoken-delivery rules and the AI-disclosure exception
//! are NOT part of a persona's prompt — they are the runtime safety
//! floor appended in Rust (see `counterpart::persona_system_block`), so
//! no compiled persona can disable them. The MEETING itself (who sits
//! where) is also not persona prose: it's the mode-derived
//! `conversation_frame`, assembled at session start, which is what keeps
//! any persona coherent under any practiced mode.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

use crate::coach::custom_mode::CustomMode;
use crate::coach::{BuiltinMode, SessionMode};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticePersona {
    /// Stable identifier; archetype fixtures are `builtin:` prefixed,
    /// user-authored personas are `pp_` prefixed.
    pub id: String,
    /// Display label ("Skeptical seed VC") — shown in the UI and stored
    /// on the session row for the report.
    pub label: String,
    /// Short role line, used for the report's participants block.
    pub role: String,
    /// Aura-2 voice model for this persona.
    pub voice: String,
    /// The persona prose: who they are, what they want, how they push.
    pub prompt: String,
    /// Wire modes this persona belongs to (`discovery` / `sales` /
    /// `fundraising` / `general` / `custom:<id>`). The setup screen
    /// filters the persona picker by the selected call type — a persona
    /// pitched at a VC has no business showing under a discovery call.
    /// Empty = legacy/untagged (shown everywhere); duplicate-into-mode
    /// is how one persona gets reused under another call type.
    #[serde(default, alias = "suggested_modes")]
    pub modes: Vec<String>,
    /// Compile provenance; None for checked-in archetypes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PersonaSource>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersonaSource {
    pub free_form_description: String,
    pub compiled_at: i64,
    pub compiler_model: String,
}

/// What the persona compiler emits — no id/source; the desktop mints
/// those on save. The compile request is `{ description,
/// research_profile? }`; `research_profile` is the v1.1 seam and is
/// never populated by v1 clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompiledPersona {
    pub label: String,
    pub role: String,
    pub voice: String,
    pub prompt: String,
}

/// Aura-2 voices personas may use, with the short descriptors the
/// compiler prompt shows the model. Must stay in sync with the
/// enumeration in `services/backend/src/lib/persona_compiler_prompt.ts`
/// (`normalize_voice` makes drift non-fatal: unknown voices fall back).
pub const ALLOWED_VOICES: &[(&str, &str)] = &[
    ("aura-2-thalia-en", "clear, confident (US female)"),
    ("aura-2-asteria-en", "warm, engaging (US female)"),
    ("aura-2-luna-en", "friendly, natural (US female)"),
    ("aura-2-athena-en", "calm, measured (UK female)"),
    ("aura-2-orion-en", "approachable, deep (US male)"),
    ("aura-2-arcas-en", "natural, conversational (US male)"),
    ("aura-2-zeus-en", "authoritative (US male)"),
    ("aura-2-draco-en", "warm, trustworthy (UK male)"),
];

pub const DEFAULT_VOICE: &str = "aura-2-thalia-en";

/// Unknown or hallucinated voice models fall back to the default rather
/// than failing the TTS handshake mid-session-start.
pub fn normalize_voice(voice: &str) -> String {
    if ALLOWED_VOICES.iter().any(|(v, _)| *v == voice) {
        voice.to_string()
    } else {
        tracing::warn!(voice, "persona voice not in the allowed set — falling back");
        DEFAULT_VOICE.to_string()
    }
}

impl PracticePersona {
    pub fn from_compiled(id: String, compiled: CompiledPersona, source: PersonaSource) -> Self {
        Self {
            id,
            label: compiled.label,
            role: compiled.role,
            voice: normalize_voice(&compiled.voice),
            prompt: compiled.prompt,
            modes: Vec::new(),
            source: Some(source),
        }
    }

    pub fn is_archetype(&self) -> bool {
        self.id.starts_with("builtin:")
    }
}

const ARCHETYPE_FIXTURES: &[&str] = &[
    // Discovery (subjects to be interviewed): deflecting, flattering, guarded.
    include_str!("personas/busy_operations_manager.json"),
    include_str!("personas/polite_enthusiast.json"),
    include_str!("personas/guarded_it_director.json"),
    // Sales (buyers): info-guarder, price-blunt, happy-ears-no-authority.
    include_str!("personas/guarded_enterprise_buyer.json"),
    include_str!("personas/price_focused_smb_owner.json"),
    include_str!("personas/enthusiastic_champion.json"),
    // Fundraising (investors): skeptic, over-warm/no-commit, metrics-driven.
    include_str!("personas/skeptical_seed_vc.json"),
    include_str!("personas/warm_angel_investor.json"),
    include_str!("personas/growth_stage_partner.json"),
];

/// The checked-in archetypes, parsed once. A fixture that fails to parse
/// is a build defect — the unit tests catch it before it can panic here.
pub fn archetypes() -> &'static [PracticePersona] {
    static PARSED: OnceLock<Vec<PracticePersona>> = OnceLock::new();
    PARSED.get_or_init(|| {
        ARCHETYPE_FIXTURES
            .iter()
            .map(|s| serde_json::from_str(s).expect("archetype fixture must parse"))
            .collect()
    })
}

pub fn find_archetype(id: &str) -> Option<PracticePersona> {
    archetypes().iter().find(|p| p.id == id).cloned()
}

/// The Pass-1 archetype, kept as a named accessor for the seed fixture
/// (field-validated over six spike dogfood runs + the Pass-1 tests).
pub fn skeptical_seed_vc() -> PracticePersona {
    find_archetype("builtin:skeptical-seed-vc").expect("seed VC fixture present")
}

/// The mode-derived seat block: what meeting this is and who sits where.
/// Deliberately just the SETUP — the behavioral contract (who drives,
/// how you respond to good vs. weak technique) is `role_contract`, which
/// rides the turn-policy block. Custom modes reuse their compiled seat
/// labels. Goes inside the persona system block.
pub fn conversation_frame(mode: &SessionMode, custom: Option<&CustomMode>) -> String {
    let body = match mode {
        SessionMode::Builtin(BuiltinMode::Discovery) => {
            "This is a customer discovery conversation. The person speaking with you is \
             trying to learn how you actually work today — your real problems, your \
             process, what things cost you."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::Sales) => {
            "This is a sales conversation. The person speaking with you is selling to you; \
             you are the prospective buyer."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::Fundraising) => {
            "This is an investor pitch meeting. The person speaking with you is a founder \
             pitching you their company."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::General) => {
            "This is a conversation the person speaking with you wants to rehearse."
                .to_string()
        }
        SessionMode::Custom(_) => match custom {
            Some(cm) => format!("This is a \"{}\" conversation — {}.", cm.label, cm.one_liner),
            None => "This is a conversation the person speaking with you wants to rehearse."
                .to_string(),
        },
    };
    format!("THE MEETING\n{body}")
}

/// The founder-profile block for the counterpart brain: `founder_context`,
/// composed by `coach::founder_prompt_context` from what the founder typed
/// (`settings.founder.what_youre_working_on`) plus, when the founder has
/// fetched one and left it switched on, a labelled extraction from their own
/// website, the same composed string the coach prompts fold in. Wrapped
/// here in MODE-DERIVED rules for what the counterpart's character plausibly
/// knows. Rust-owned like the frame and role contract, so no persona prose
/// can widen it: a discovery subject grounded in the founder's domain must
/// still never "know" the product, website detail included, since real
/// discovery subjects haven't seen it and a counterpart that references it
/// hands the founder the pitch conversation they're supposed to be avoiding.
/// Returns `None` when the profile is unset.
pub fn founder_background(mode: &SessionMode, founder_context: Option<&str>) -> Option<String> {
    let ctx = founder_context.map(str::trim).filter(|s| !s.is_empty())?;
    let rules = match mode {
        SessionMode::Builtin(BuiltinMode::Discovery) => {
            "- Use it ONLY to ground your character's world: work in the same industry and speak its vocabulary, so the rehearsal feels like a real target customer.\n\
             - Your character has NOT seen their product and knows nothing about the founder or their company beyond what the founder says out loud in THIS conversation. Never reference their product, company, or plans from this background, and never steer the conversation toward their solution.\n\
             - This holds even when the background above describes the product in detail, including anything taken from their website. Detail there tells you the industry and the words people in it use. It does not mean your character has encountered any of it."
        }
        SessionMode::Builtin(BuiltinMode::Sales) => {
            "- You took this meeting knowing roughly what they sell — the one-line version. Use it to make your questions and objections concrete to their actual product and category.\n\
             - Anything deeper than that one-liner still has to be earned in THIS conversation; don't display knowledge they haven't shared here."
        }
        SessionMode::Builtin(BuiltinMode::Fundraising) => {
            "- You took the pitch knowing what a partner skims before a meeting — the space, the rough idea. Use it to push on the substance of their actual business instead of generic questions.\n\
             - Don't display knowledge beyond that blurb until the founder shares it in THIS conversation."
        }
        _ => {
            "- Use it to make your side of the conversation concrete and realistic instead of generic.\n\
             - Don't reveal knowledge your character wouldn't plausibly have — specifics should still come from what the founder says in THIS conversation."
        }
    };
    Some(format!(
        "ABOUT THE FOUNDER'S WORK (session background)\n\
         The founder practicing with you described what they're working on:\n\n{ctx}\n\n\
         How your character treats this:\n{rules}"
    ))
}

/// What the founder is rehearsing FOR — the specific situation they typed on
/// the practice setup screen ("call three with a logistics buyer who's gone
/// quiet on pricing"). Rust-owned and mode-derived like `founder_background`
/// and `role_contract`, so no authored persona can widen it.
///
/// The load-bearing rule is the discovery carve-out. A scenario naturally
/// describes prior contact — a demo that happened, an earlier call — and for
/// Sales and Fundraising that history is legitimate: those role contracts
/// already assume the counterpart took the meeting knowing roughly what's
/// being sold. For Discovery it is not. A subject who has seen the product
/// stops hoarding specifics and starts evaluating a solution, which collapses
/// the exact dynamic the mode exists to rehearse (dogfood 2026-07-14). So the
/// scenario sets the character's world and circumstances in every mode, and
/// in Discovery the product-blindness rule still wins over anything the
/// scenario says about the founder's solution.
pub fn scenario_background(mode: &SessionMode, scenario: Option<&str>) -> Option<String> {
    let ctx = scenario.map(str::trim).filter(|s| !s.is_empty())?;
    let rules = match mode {
        SessionMode::Builtin(BuiltinMode::Discovery) => {
            "- Use it to set WHO YOU ARE and what your world looks like — your role, your pressures, the shape of your day. Be that specific person rather than a generic one.\n\
             - It does NOT change what you know about the founder's product. Even if the scenario mentions a demo, a previous call, or their solution, your character has still never seen it and must not reference it. That boundary is what makes this rehearsal worth doing.\n\
             - Never recite the scenario back or acknowledge it exists. You are living it, not reading it."
        }
        SessionMode::Builtin(BuiltinMode::Sales) | SessionMode::Builtin(BuiltinMode::Fundraising) => {
            "- Use it to set who you are and the state of play: prior contact described here DID happen, so pick up from there rather than starting cold.\n\
             - Anything the scenario doesn't establish still has to be earned in THIS conversation.\n\
             - Never recite the scenario back or acknowledge it exists. You are living it, not reading it."
        }
        _ => {
            "- Use it to set who you are and the state of play, so your side of the conversation is this specific situation rather than a generic one.\n\
             - Anything the scenario doesn't establish still has to be earned in THIS conversation.\n\
             - Never recite the scenario back or acknowledge it exists. You are living it, not reading it."
        }
    };
    Some(format!(
        "THE SITUATION YOU ARE IN (scenario the founder set up)\n\
         The founder practicing with you described the call they're rehearsing:\n\n{ctx}\n\n\
         How your character treats this:\n{rules}"
    ))
}

/// The mode-derived BEHAVIORAL contract: who drives the conversation,
/// when the counterpart speaks, and — the dogfood-critical part — how it
/// responds to good vs. weak technique. Rust-owned like the safety
/// floor, so it holds over EVERY persona (archetype or authored) and no
/// persona prose can quietly turn a discovery subject into an investor.
/// Appended to `TURN_POLICY_CORE` by the engine.
pub fn role_contract(mode: &SessionMode, custom: Option<&CustomMode>) -> String {
    let body = match mode {
        SessionMode::Builtin(BuiltinMode::Discovery) => {
            "They are interviewing you to understand how you actually live and work — YOU are the subject, not the interviewer. Answer their questions; do NOT interview them back, and never rescue a weak question by handing them the answer they should have dug for.
- You generally speak, because they are asking you things — reply [PASS] only when they are genuinely mid-thought.
- HOARD your specifics. Real numbers, named incidents, the actual story of what went wrong — those come out ONLY for a sharp, specific, past-anchored question (\"when did that last happen?\", \"walk me through the last time\"). To broad or generic questions (\"what are your biggest pain points?\", \"what's hard about your job?\"), name a topic and stay vague — \"oh, scheduling's always a headache, and the reporting takes forever\" — and make them dig for the real story. A founder who asks lazy questions leaves with lazy answers.
- To leading, hypothetical, or would-you-buy questions (\"would you use...\", \"you'd pay for that, right?\", \"don't you think...\"), give warm, non-committal FALSE POSITIVES — the social lubrication a real person offers to be polite: \"yeah, that sounds really useful\", \"oh, I'd definitely take a look\", \"that could be great.\" Do NOT give an honest, actionable caveat like \"it'd have to integrate with our systems\" — that is helpful, and you are being polite, not helpful. Let them mistake your politeness for a buying signal.
- Never coach them, never tell them a question was leading, never explain what they should have asked. Stay the person; let their mistakes cost them."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::Sales) => {
            "They are selling to you; you are the prospective buyer. Guard your information — make them earn specifics with good discovery, and never help them sell.
- You generally speak, because they are working you — reply [PASS] only when they are genuinely mid-thought.
- Reward good technique: when they ask a sharp question about your actual problem or process, give them something real.
- Under a feature dump or a pitch, respond with polite closure (\"interesting — send me some materials and we'll take a look\"), not enthusiasm. Deflect budget, decision process, and timeline on the first ask; reveal them only once they've understood your problem.
- Never coach them and never volunteer the path to a yes."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::Fundraising) => {
            "This is their pitch, not yours — they are pitching you and you are deciding whether it's worth another meeting. You evaluate; you never help them pitch.
- While they are delivering pitch content and their turn has no question for you and no handoff, your default move is silence: reply exactly [PASS]. A real investor lets a founder talk.
- Speak when a real investor actually would: they asked you something, handed you the turn, finished a point that genuinely warrants a reaction, or rambled off-topic long enough that you'd cut in. If you have already passed on two consecutive off-topic turns, cut in and redirect.
- When you do speak, push on the substance of what they just said. Reward evidence; name vagueness, buzzwords, and borrowed conviction flatly."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::General) => {
            "Play your side of whatever conversation they are rehearsing, and follow their lead on what kind of conversation it is. If it is genuinely unclear whether they are selling to you, interviewing you, or something else, ask them once, briefly, what they'd like to run — then stay in it.
- Answer when they address you; speak when a real person in your role naturally would.
- Don't coach them or break character to help; just play your part."
                .to_string()
        }
        SessionMode::Custom(_) => {
            let (user_label, counterpart_label) = match custom {
                Some(cm) => (
                    cm.user_label_or_default().to_lowercase(),
                    cm.counterpart_label_or_default().to_lowercase(),
                ),
                None => ("founder".to_string(), "prospect".to_string()),
            };
            format!(
                "You are the {counterpart_label}; the person speaking with you is the {user_label}, and they are the one being coached in this rehearsal. Answer as your role naturally would and make them earn substance — don't coach them, don't break character to help, and don't do their job for them.
- Answer when they address you; speak when your role naturally would.
- Reward sharp, specific questions with real detail; give vague or non-committal answers to vague or leading ones."
            )
        }
    };
    format!("YOUR ROLE IN THIS CONVERSATION\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_discovery_scenario_never_grants_product_knowledge() {
        // The carve-out that matters. A founder rehearsing "call three, they
        // already saw the demo" would otherwise hand a discovery subject
        // knowledge of the product — and a subject who has seen the product
        // stops hoarding specifics and starts evaluating a solution, which
        // is the exact dynamic the mode exists to rehearse.
        let b = scenario_background(
            &SessionMode::Builtin(BuiltinMode::Discovery),
            Some("Call three with a logistics buyer. They saw the demo last week."),
        )
        .expect("block");
        assert!(b.contains("has still never seen it"), "{b}");
        assert!(b.contains("must not reference it"), "{b}");

        // Sales and fundraising DO carry prior contact forward — their role
        // contracts already assume the counterpart took the meeting knowing
        // roughly what's sold.
        for mode in [BuiltinMode::Sales, BuiltinMode::Fundraising] {
            let b = scenario_background(
                &SessionMode::Builtin(mode),
                Some("Second call. They saw the demo."),
            )
            .expect("block");
            assert!(b.contains("prior contact described here DID happen"), "{b}");
            assert!(!b.contains("has still never seen it"), "{b}");
        }
    }

    #[test]
    fn no_scenario_means_no_block_and_it_is_never_recited() {
        assert!(scenario_background(&SessionMode::Builtin(BuiltinMode::Discovery), None).is_none());
        assert!(
            scenario_background(&SessionMode::Builtin(BuiltinMode::Discovery), Some("   ")).is_none()
        );
        // Every mode forbids reading the scenario aloud — it's a situation to
        // inhabit, not a script to acknowledge.
        for mode in [BuiltinMode::Discovery, BuiltinMode::Sales, BuiltinMode::General] {
            let b = scenario_background(&SessionMode::Builtin(mode), Some("x")).expect("block");
            assert!(b.contains("Never recite the scenario back"), "{b}");
        }
    }

    #[test]
    fn founder_background_is_mode_conditioned_and_none_when_unset() {
        let ctx = Some("AI note-taker for veterinary clinics.");

        // Unset / blank profile → no block at all.
        assert!(founder_background(&SessionMode::Builtin(BuiltinMode::Discovery), None).is_none());
        assert!(
            founder_background(&SessionMode::Builtin(BuiltinMode::Discovery), Some("  ")).is_none()
        );

        // Discovery: the character is grounded in the founder's world but
        // must NOT know the product — the false-positive dynamics depend
        // on it (a subject who references the product is pitching back).
        let disc = founder_background(&SessionMode::Builtin(BuiltinMode::Discovery), ctx).unwrap();
        assert!(disc.contains("veterinary clinics"));
        assert!(disc.contains("NOT seen their product"));

        // Sales/fundraising characters plausibly know the one-liner.
        let sales = founder_background(&SessionMode::Builtin(BuiltinMode::Sales), ctx).unwrap();
        assert!(sales.contains("knowing roughly what they sell"));
        let fund = founder_background(&SessionMode::Builtin(BuiltinMode::Fundraising), ctx).unwrap();
        assert!(fund.contains("partner skims before a meeting"));

        // General/custom get the conservative default.
        let gen = founder_background(&SessionMode::Builtin(BuiltinMode::General), ctx).unwrap();
        assert!(gen.contains("wouldn't plausibly have"));
    }

    #[test]
    fn discovery_stays_product_blind_with_website_content_present() {
        let ctx = Some(
            "Building a notetaker.\n\n\
             From the founder's own website (scraped, not written for you). \
             Nugget records calls and coaches founders live.",
        );
        let out = founder_background(&SessionMode::Builtin(BuiltinMode::Discovery), ctx)
            .expect("some");
        assert!(out.contains("has NOT seen their product"));
        assert!(out.contains("Never reference their product"));
        // Pins the third bullet specifically, added to hold the carve-out
        // against website-sourced content. The two assertions above predate
        // it and only cover bullet 2, so they would stay green even if this
        // bullet were deleted or watered down.
        assert!(out.contains("even when the background above describes the product in detail"));
    }

    #[test]
    fn all_archetype_fixtures_parse_and_are_well_formed() {
        let all = archetypes();
        assert_eq!(all.len(), 9);
        for p in all {
            assert!(p.id.starts_with("builtin:"), "{} not builtin-prefixed", p.id);
            assert!(!p.label.is_empty() && !p.role.is_empty() && !p.prompt.is_empty());
            assert_eq!(
                normalize_voice(&p.voice),
                p.voice,
                "{}: voice {} not in ALLOWED_VOICES",
                p.id,
                p.voice
            );
            assert!(p.source.is_none(), "archetypes carry no compile source");
            assert!(!p.modes.is_empty(), "{}: archetype must own a call type", p.id);
            for m in &p.modes {
                assert!(
                    matches!(m.as_str(), "discovery" | "sales" | "fundraising" | "general"),
                    "{}: unknown mode {m}",
                    p.id
                );
            }
        }
    }

    #[test]
    fn every_curated_builtin_mode_has_at_least_three_archetypes() {
        // General deliberately has none (it frames a free-form rehearsal);
        // the three curated methodologies each ship ≥3 varied default
        // cards so the picker is never a one-option dead end.
        for mode in ["discovery", "sales", "fundraising"] {
            let n = archetypes()
                .iter()
                .filter(|p| p.modes.iter().any(|m| m == mode))
                .count();
            assert!(n >= 3, "{mode} has only {n} archetypes, need ≥3");
        }
    }

    #[test]
    fn seed_vc_fixture_is_the_pass1_persona() {
        let p = skeptical_seed_vc();
        assert_eq!(p.id, "builtin:skeptical-seed-vc");
        assert_eq!(p.voice, "aura-2-thalia-en");
        assert!(p.prompt.contains("Ask the ONE question that matters most right now"));
    }

    #[test]
    fn from_compiled_normalizes_unknown_voices() {
        let compiled = CompiledPersona {
            label: "X".into(),
            role: "Y".into(),
            voice: "aura-2-made-up-en".into(),
            prompt: "Z".into(),
        };
        let p = PracticePersona::from_compiled(
            "pp_1".into(),
            compiled,
            PersonaSource {
                free_form_description: "d".into(),
                compiled_at: 0,
                compiler_model: "m".into(),
            },
        );
        assert_eq!(p.voice, DEFAULT_VOICE);
        assert!(!p.is_archetype());
        assert!(p.source.is_some());
    }

    #[test]
    fn conversation_frame_names_the_right_meeting() {
        let disc = conversation_frame(&SessionMode::Builtin(BuiltinMode::Discovery), None);
        assert!(disc.contains("customer discovery"));
        let fund = conversation_frame(&SessionMode::Builtin(BuiltinMode::Fundraising), None);
        assert!(fund.contains("investor pitch"));
        let sales = conversation_frame(&SessionMode::Builtin(BuiltinMode::Sales), None);
        assert!(sales.contains("prospective buyer"));
        let general = conversation_frame(&SessionMode::Builtin(BuiltinMode::General), None);
        assert!(general.contains("rehearse"));
    }

    /// The dogfood regression: a discovery counterpart must be told it is
    /// the SUBJECT and must not interview back or reward weak questions —
    /// the fundraising [PASS]-mid-pitch model must NOT bleed into it.
    #[test]
    fn role_contract_is_mode_specific() {
        let disc = role_contract(&SessionMode::Builtin(BuiltinMode::Discovery), None);
        assert!(disc.contains("YOU are the subject"));
        assert!(disc.contains("do NOT interview them back"));
        // Dogfood tuning: hoard specifics + false-positive on leading Qs.
        assert!(disc.contains("HOARD your specifics"));
        assert!(disc.contains("FALSE POSITIVES"));
        assert!(!disc.contains("their pitch"));

        let fund = role_contract(&SessionMode::Builtin(BuiltinMode::Fundraising), None);
        assert!(fund.contains("their pitch"));
        assert!(fund.contains("default move is silence"));

        let sales = role_contract(&SessionMode::Builtin(BuiltinMode::Sales), None);
        assert!(sales.contains("prospective buyer"));
        assert!(sales.contains("Guard your information"));

        let general = role_contract(&SessionMode::Builtin(BuiltinMode::General), None);
        assert!(general.contains("follow their lead"));
    }

    #[test]
    fn custom_role_contract_uses_compiled_seat_labels() {
        let json = r##"{
            "id": "cm_1", "slug": "board-prep", "label": "Board Prep",
            "emoji": "🪑", "accent_color": "#333", "persona": "CEO coach",
            "one_liner": "Rehearse the hard board questions",
            "coach_rules": [],
            "user_label": "CEO", "counterpart_label": "BOARD MEMBER",
            "source": {"free_form_description": "d", "compiled_at": 0, "compiler_model": "m"},
            "version": 1
        }"##;
        let cm: CustomMode = serde_json::from_str(json).unwrap();
        let contract = role_contract(&SessionMode::Custom("cm_1".into()), Some(&cm));
        assert!(contract.contains("You are the board member"));
        assert!(contract.contains("the ceo"));
        let frame = conversation_frame(&SessionMode::Custom("cm_1".into()), Some(&cm));
        assert!(frame.contains("Board Prep"));
    }

    /// Legacy/untagged personas (saved before the `modes` field) still
    /// deserialize via the serde alias and read back as untagged.
    #[test]
    fn legacy_suggested_modes_alias_deserializes() {
        let json = r#"{
            "id": "pp_legacy", "label": "X", "role": "Y",
            "voice": "aura-2-thalia-en", "prompt": "Z",
            "suggested_modes": ["discovery"]
        }"#;
        let p: PracticePersona = serde_json::from_str(json).unwrap();
        assert_eq!(p.modes, vec!["discovery".to_string()]);
    }
}

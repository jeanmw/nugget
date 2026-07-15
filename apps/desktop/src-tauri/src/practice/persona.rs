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
    /// Built-in wire modes this persona is surfaced under in the setup
    /// screen. UI grouping only — any persona can practice any mode.
    #[serde(default)]
    pub suggested_modes: Vec<String>,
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
            suggested_modes: Vec::new(),
            source: Some(source),
        }
    }

    pub fn is_archetype(&self) -> bool {
        self.id.starts_with("builtin:")
    }
}

const ARCHETYPE_FIXTURES: &[&str] = &[
    include_str!("personas/skeptical_seed_vc.json"),
    include_str!("personas/busy_operations_manager.json"),
    include_str!("personas/polite_enthusiast.json"),
    include_str!("personas/guarded_enterprise_buyer.json"),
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
/// Personas are mode-agnostic prose, so this frame is what makes
/// "Skeptical seed VC practiced under discovery mode" still coherent —
/// the practiced mode decides the meeting, the persona decides the
/// person. Custom modes reuse their compiled seat labels.
pub fn conversation_frame(mode: &SessionMode, custom: Option<&CustomMode>) -> String {
    let body = match mode {
        SessionMode::Builtin(BuiltinMode::Discovery) => {
            "This is a customer discovery conversation. The person speaking with you is a \
             founder trying to learn how you actually work today — your problems, your \
             process, what things cost you. Answer as your character would: from lived \
             experience, with specifics only when they're asked for. You are not here to \
             evaluate their idea; you're a busy person giving them some of your time."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::Sales) => {
            "This is a sales conversation. The person speaking with you is selling to you; \
             you are the prospective buyer. Your time and budget are real — make them earn \
             specifics."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::Fundraising) => {
            "This is an investor pitch meeting. The person speaking with you is a founder \
             pitching you their company. You decide whether this is worth another meeting."
                .to_string()
        }
        SessionMode::Builtin(BuiltinMode::General) => {
            "This is a conversation the person speaking with you wants to rehearse. Play \
             your character's side of it naturally and let them drive where it goes."
                .to_string()
        }
        SessionMode::Custom(_) => match custom {
            Some(cm) => format!(
                "This is a \"{}\" conversation — {}. The person speaking with you plays \
                 the {}; you are the {}.",
                cm.label,
                cm.one_liner,
                cm.user_label_or_default().to_lowercase(),
                cm.counterpart_label_or_default().to_lowercase(),
            ),
            None => "This is a conversation the person speaking with you wants to \
                     rehearse. Play your character's side of it naturally."
                .to_string(),
        },
    };
    format!("THE MEETING\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_archetype_fixtures_parse_and_are_well_formed() {
        let all = archetypes();
        assert_eq!(all.len(), 4);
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
            for m in &p.suggested_modes {
                assert!(
                    matches!(m.as_str(), "discovery" | "sales" | "fundraising" | "general"),
                    "{}: unknown suggested mode {m}",
                    p.id
                );
            }
        }
    }

    #[test]
    fn every_builtin_coach_mode_has_a_suggested_archetype() {
        // General deliberately has none (it frames a free-form rehearsal);
        // the three curated methodologies each need a default card.
        for mode in ["discovery", "sales", "fundraising"] {
            assert!(
                archetypes()
                    .iter()
                    .any(|p| p.suggested_modes.iter().any(|m| m == mode)),
                "no archetype suggested for {mode}"
            );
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
    fn conversation_frame_names_the_right_seats() {
        let disc = conversation_frame(&SessionMode::Builtin(BuiltinMode::Discovery), None);
        assert!(disc.contains("customer discovery"));
        let fund = conversation_frame(&SessionMode::Builtin(BuiltinMode::Fundraising), None);
        assert!(fund.contains("investor pitch"));
        let sales = conversation_frame(&SessionMode::Builtin(BuiltinMode::Sales), None);
        assert!(sales.contains("prospective buyer"));
        let general = conversation_frame(&SessionMode::Builtin(BuiltinMode::General), None);
        assert!(general.contains("rehearse"));
    }

    #[test]
    fn custom_mode_frame_uses_compiled_seat_labels() {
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
        let frame = conversation_frame(&SessionMode::Custom("cm_1".into()), Some(&cm));
        assert!(frame.contains("Board Prep"));
        assert!(frame.contains("plays the ceo"));
        assert!(frame.contains("you are the board member"));
    }
}

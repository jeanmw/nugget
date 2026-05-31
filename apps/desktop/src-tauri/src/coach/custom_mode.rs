use serde::{Deserialize, Serialize};

/// Subset of `CustomMode` that the compiler LLM produces. The caller
/// fills in `id`, `slug`, `source`, and `version` when persisting.
/// Same wire shape as the backend's `/v1/modes/compile` response under
/// the `compiled` key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompiledMode {
    pub label: String,
    pub emoji: String,
    pub accent_color: String,
    pub persona: String,
    pub one_liner: String,
    pub coach_rules: Vec<MethodologyRule>,
    #[serde(default)]
    pub guidance_focus: Vec<String>,
    #[serde(default)]
    pub shared_triggers: Vec<SharedTrigger>,
    #[serde(default = "default_nudge_level")]
    pub nudge_level: u8,
}

/// Model identifier reported in `ModeSource.compiler_model` when the
/// desktop persists a freshly compiled mode. Mirrors the backend's
/// pinned model in `services/backend/src/routes/modes.ts`. Drift here
/// only affects the audit-trail field; the actual compile call is
/// driven by the backend.
pub const COMPILER_MODEL: &str = "claude-opus-4-8";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomMode {
    pub id: String,
    pub slug: String,
    pub label: String,
    pub emoji: String,
    pub accent_color: String,
    pub persona: String,
    pub one_liner: String,
    pub coach_rules: Vec<MethodologyRule>,
    #[serde(default)]
    pub guidance_focus: Vec<String>,
    #[serde(default)]
    pub shared_triggers: Vec<SharedTrigger>,
    #[serde(default = "default_nudge_level")]
    pub nudge_level: u8,
    pub source: ModeSource,
    pub version: u32,
}

fn default_nudge_level() -> u8 {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MethodologyRule {
    pub id: String,
    pub name: String,
    pub family: RuleFamily,
    pub trigger: String,
    #[serde(default)]
    pub examples: Vec<RuleExample>,
    pub nudge_action: String,
    pub emoji_default: String,
    /// Present only for deterministic "avoid these words/phrases" rules.
    /// When set, the coach matches these literal patterns against each
    /// finalized utterance in real time (count-aware), bypassing the 12s
    /// LLM tick and the same-rule debounce. Emitted only by the
    /// custom-mode compiler; built-in modes never set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lexical_match: Option<LexicalMatch>,
}

/// A deterministic lexical "avoid" matcher attached to a rule. Each
/// occurrence of any pattern (whole-word, case-insensitive) is a
/// countable violation the live coach flags immediately.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LexicalMatch {
    /// Literal words / short phrases to flag, including inflections
    /// (e.g. "synergy", "synergistic", "synergies"). Matched lowercase.
    pub patterns: Vec<String>,
    /// Whose speech to scan. Defaults to the user (the person running
    /// the call).
    #[serde(default)]
    pub speaker: LexicalSpeaker,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LexicalSpeaker {
    #[default]
    User,
    Counterpart,
    Any,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuleExample {
    pub utterance: String,
    pub why_flagged: String,
}

/// Closed enum of rule families. The runtime template uses this to pick
/// a default emoji when a rule omits one and to group rules in the
/// rendered prompt. Adding a new family means updating
/// `family_default_emoji` and the compiler prompt's enumeration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RuleFamily {
    StopAndRedirect,
    TestTheSignal,
    PinToPast,
    Proactive,
    CommercialAction,
    ReAnchor,
}

impl RuleFamily {
    pub fn default_emoji(self) -> &'static str {
        match self {
            RuleFamily::StopAndRedirect => "🛑",
            RuleFamily::TestTheSignal => "🔔",
            RuleFamily::PinToPast => "🔍",
            RuleFamily::Proactive => "💡",
            RuleFamily::CommercialAction => "💰",
            RuleFamily::ReAnchor => "🔁",
        }
    }
}

/// Names of trigger constants in `coach::prompts::shared`. The compiler
/// emits these by name when a custom rule should reuse a hand-tuned
/// detector instead of redefining it. Unknown variants are ignored at
/// runtime — adding a new shared trigger means extending this enum
/// AND the resolver in `prompts::custom::resolve_shared_trigger`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharedTrigger {
    ComplimentWarmNoise,
    WishyWashy,
    PitchingWhenProbing,
    LeadingByFraming,
    GenericActivityClaims,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModeSource {
    pub free_form_description: String,
    #[serde(default)]
    pub ingested_urls: Vec<IngestedUrl>,
    pub compiled_at: i64,
    pub compiler_model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IngestedUrl {
    pub url: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub key_concepts: Vec<String>,
    pub fetched_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> CustomMode {
        CustomMode {
            id: "01HK000000000000000000000".into(),
            slug: "vc-pitch-coach".into(),
            label: "VC Pitch Coach".into(),
            emoji: "💸".into(),
            accent_color: "#7c3aed".into(),
            persona: "VC taking pitches from founders".into(),
            one_liner: "Catch hype, fuzzy TAM math, founder-market-fit handwaving".into(),
            coach_rules: vec![MethodologyRule {
                id: "VC-01".into(),
                name: "TAM handwaving".into(),
                family: RuleFamily::PinToPast,
                trigger: "Founder cites a TAM figure without naming the source, calculation, or comparable.".into(),
                examples: vec![RuleExample {
                    utterance: "the market is roughly $40 billion".into(),
                    why_flagged: "No source, no method, no comparable.".into(),
                }],
                nudge_action: "Ask where the $40B number comes from.".into(),
                emoji_default: "🔍".into(),
                lexical_match: None,            }],
            guidance_focus: vec!["traction".into(), "team".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
            nudge_level: 3,
            source: ModeSource {
                free_form_description: "I'm a seed VC...".into(),
                ingested_urls: vec![],
                compiled_at: 1_700_000_000_000,
                compiler_model: "claude-sonnet-4-6".into(),
            },
            version: 1,
        }
    }

    #[test]
    fn round_trip_json() {
        let m = fixture();
        let json = serde_json::to_string(&m).unwrap();
        let back: CustomMode = serde_json::from_str(&json).unwrap();
        assert_eq!(m, back);
    }

    #[test]
    fn family_serializes_kebab_case() {
        let json = serde_json::to_string(&RuleFamily::StopAndRedirect).unwrap();
        assert_eq!(json, "\"stop-and-redirect\"");
    }

    #[test]
    fn shared_trigger_serializes_snake_case() {
        let json = serde_json::to_string(&SharedTrigger::ComplimentWarmNoise).unwrap();
        assert_eq!(json, "\"compliment_warm_noise\"");
    }

    #[test]
    fn compiled_mode_round_trips() {
        let m = CompiledMode {
            label: "VC".into(),
            emoji: "💸".into(),
            accent_color: "#7c3aed".into(),
            persona: "VC".into(),
            one_liner: "Catch hype".into(),
            coach_rules: vec![],
            guidance_focus: vec!["traction".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
            nudge_level: 3,
        };
        let json = serde_json::to_string(&m).unwrap();
        let back: CompiledMode = serde_json::from_str(&json).unwrap();
        assert_eq!(m, back);
    }

    #[test]
    fn missing_nudge_level_defaults_to_balanced_for_legacy_modes() {
        let json = r##"{
            "id": "01HK000000000000000000000",
            "slug": "vc-pitch-coach",
            "label": "VC Pitch Coach",
            "emoji": "M",
            "accent_color": "#7c3aed",
            "persona": "VC",
            "one_liner": "Catch hype",
            "coach_rules": [],
            "guidance_focus": [],
            "shared_triggers": [],
            "source": {
                "free_form_description": "legacy mode",
                "ingested_urls": [],
                "compiled_at": 1700000000000,
                "compiler_model": "claude-sonnet-4-6"
            },
            "version": 1
        }"##;
        let mode: CustomMode = serde_json::from_str(json).unwrap();
        assert_eq!(mode.nudge_level, 3);
    }

    #[test]
    fn family_default_emoji_covers_all_variants() {
        for f in [
            RuleFamily::StopAndRedirect,
            RuleFamily::TestTheSignal,
            RuleFamily::PinToPast,
            RuleFamily::Proactive,
            RuleFamily::CommercialAction,
            RuleFamily::ReAnchor,
        ] {
            assert!(!f.default_emoji().is_empty());
        }
    }
}

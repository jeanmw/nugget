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
    /// Display token for the user's own (mic) channel. `None` falls back to
    /// the historical `FOUNDER`. Evaluator-seat modes set `YOU`.
    #[serde(default)]
    pub user_label: Option<String>,
    /// Display token for the counterpart (system-audio) channel. `None`
    /// falls back to the historical `PROSPECT`. Set to a domain label
    /// (`FOUNDER`, `CANDIDATE`, `SOURCE`…) by the compiler.
    #[serde(default)]
    pub counterpart_label: Option<String>,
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
    /// See `CompiledMode::user_label`. `None` → `FOUNDER`.
    #[serde(default)]
    pub user_label: Option<String>,
    /// See `CompiledMode::counterpart_label`. `None` → `PROSPECT`.
    #[serde(default)]
    pub counterpart_label: Option<String>,
    pub source: ModeSource,
    pub version: u32,
}

fn default_nudge_level() -> u8 {
    3
}

/// Historical defaults — the tokens every surface rendered before per-mode
/// seat labels existed. Resolving through these keeps legacy/built-in modes
/// byte-identical.
pub const DEFAULT_USER_LABEL: &str = "FOUNDER";
pub const DEFAULT_COUNTERPART_LABEL: &str = "PROSPECT";

impl CustomMode {
    /// The single CompiledMode→CustomMode assembly, shared by mode saving,
    /// the live selector's ephemeral generated coaches, and the eval
    /// harness — the compiled shape is driven by the server-side compiler
    /// prompt and grows fields; three hand-copied struct literals would
    /// silently drop new ones.
    pub fn from_compiled(
        id: String,
        slug: String,
        compiled: CompiledMode,
        source: ModeSource,
        version: u32,
    ) -> Self {
        Self {
            id,
            slug,
            label: compiled.label,
            emoji: compiled.emoji,
            accent_color: compiled.accent_color,
            persona: compiled.persona,
            one_liner: compiled.one_liner,
            coach_rules: compiled.coach_rules,
            guidance_focus: compiled.guidance_focus,
            shared_triggers: compiled.shared_triggers,
            nudge_level: compiled.nudge_level,
            user_label: compiled.user_label,
            counterpart_label: compiled.counterpart_label,
            source,
            version,
        }
    }

    /// Effective label for the user's (mic) channel — the mode's
    /// `user_label` or the historical `FOUNDER` fallback.
    pub fn user_label_or_default(&self) -> &str {
        self.user_label.as_deref().unwrap_or(DEFAULT_USER_LABEL)
    }

    /// Effective label for the counterpart (system-audio) channel — the
    /// mode's `counterpart_label` or the historical `PROSPECT` fallback.
    pub fn counterpart_label_or_default(&self) -> &str {
        self.counterpart_label
            .as_deref()
            .unwrap_or(DEFAULT_COUNTERPART_LABEL)
    }

    /// True when any coach rule watches the counterpart (or either side) —
    /// the runtime uses this to switch on the seat-aware coach guardrails.
    pub fn has_counterpart_rules(&self) -> bool {
        self.coach_rules
            .iter()
            .any(|r| matches!(r.target, RuleTarget::Counterpart | RuleTarget::Any))
    }

    /// The rules an LLM surface may be asked to EXECUTE (judge/fire):
    /// timer rules are excluded — they are served by the deterministic
    /// timer observer (`coach::timers`), and a model asked to judge
    /// elapsed time fabricates it (0/28 valid timer fires, 2026-07
    /// review). Every prompt that renders custom rules for execution must
    /// go through this, so a new surface can't reintroduce the failure.
    /// (Surfaces that only display rule *names* as metadata — e.g. the
    /// live selector's mode-match candidates — legitimately use
    /// `coach_rules` directly.)
    pub fn llm_coach_rules(&self) -> impl Iterator<Item = &MethodologyRule> {
        self.coach_rules.iter().filter(|r| r.timer_match.is_none())
    }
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
    /// Which side of the call this rule watches. Defaults to `User` so
    /// legacy rules (and performer-seat modes) keep firing on the mic
    /// channel. The compiler sets `Counterpart` for evaluator-seat modes.
    #[serde(default)]
    pub target: RuleTarget,
    /// Present only for deterministic "avoid these words/phrases" rules.
    /// When set, the coach matches these literal patterns against each
    /// finalized utterance in real time (count-aware), bypassing the 12s
    /// LLM tick and the same-rule debounce. Emitted only by the
    /// custom-mode compiler; built-in modes never set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lexical_match: Option<LexicalMatch>,
    /// Present only for deterministic elapsed-time / continuous-speech
    /// rules ("flag when I've been talking 3+ minutes"). When set, the
    /// rule is served by the transcript-time timer observer
    /// (`coach::timers`) and EXCLUDED from the LLM coach prompt — the
    /// model cannot measure time and fabricates durations when asked to
    /// (0/28 valid timer fires in the 2026-07 review). Emitted only by
    /// the custom-mode compiler.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer_match: Option<TimerMatch>,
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

/// A deterministic continuous-speech timer attached to a rule. The timer
/// observer (`coach::timers`) computes voiced seconds over a trailing
/// transcript-time window and fires when `speaker` has held the floor for
/// `threshold_secs` while the other party said almost nothing — the same
/// mechanics as General mode's GEN-01a, parameterized. All other tuning
/// (window slack, re-arm, min gap) is derived in Rust so the compiler
/// only ever states the user's intent: who, and how long.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimerMatch {
    /// Continuous-speech threshold in whole seconds (e.g. 180 for "3+
    /// minutes"). Deserialized leniently (floats round, numeric strings
    /// parse) because a compiler-LLM emitting `90.5` must degrade to a
    /// rounded threshold, not reject the user's entire compiled mode.
    #[serde(deserialize_with = "de_threshold_secs")]
    pub threshold_secs: u32,
    /// Whose continuous speech to measure. `Any` expands to both sides
    /// (one timer per seat) in `coach::timers::specs_from_rule`.
    #[serde(default)]
    pub speaker: LexicalSpeaker,
}

fn de_threshold_secs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    use serde::de::Error;
    let v = serde_json::Value::deserialize(d)?;
    let n = match &v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    match n {
        Some(f) if f.is_finite() && f >= 0.0 => Ok(f.round().min(u32::MAX as f64) as u32),
        _ => Err(D::Error::custom(format!(
            "timer_match.threshold_secs must be a non-negative number, got {v}"
        ))),
    }
}

/// Which side of the call a coach rule fires on. Defaults to `User` (the
/// person on the mic running the call) so legacy rules and performer-seat
/// modes keep today's behavior. `Counterpart` lets evaluator-seat modes
/// (a VC taking a pitch, a recruiter screening a candidate) flag the OTHER
/// party's claims. Kept distinct from `LexicalSpeaker` — they happen to
/// share a shape today but model different axes (a rule's subject vs. a
/// literal matcher's scan target) and may diverge.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RuleTarget {
    #[default]
    User,
    Counterpart,
    Any,
}

impl RuleTarget {
    /// True when a rule with this target may fire on the given speaker.
    /// Mirrors `lexical::speaker_matches`: User→Founder, Counterpart→Prospect.
    pub fn matches(self, speaker: crate::transcribe::SpeakerId) -> bool {
        use crate::transcribe::SpeakerId;
        match self {
            RuleTarget::User => speaker == SpeakerId::Founder,
            RuleTarget::Counterpart => speaker == SpeakerId::Prospect,
            RuleTarget::Any => speaker == SpeakerId::Founder || speaker == SpeakerId::Prospect,
        }
    }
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
    /// Backend reported the page carried nothing usable (JS shell, cookie
    /// wall). `summary` is empty in that case and must not be stored — a
    /// blank block is better than one the model inferred from the domain.
    /// Absent on the mode_reference path, hence the default.
    #[serde(default)]
    pub insufficient_content: bool,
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
                target: RuleTarget::Counterpart,
                lexical_match: None,
                    timer_match: None,            }],
            guidance_focus: vec!["traction".into(), "team".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
            nudge_level: 3,
            user_label: None,
            counterpart_label: None,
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
            user_label: None,
            counterpart_label: None,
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
    fn rule_target_defaults_to_user_for_legacy_rules() {
        let json = r##"{
            "id": "R1",
            "name": "x",
            "family": "pin-to-past",
            "trigger": "t",
            "nudge_action": "a",
            "emoji_default": "X"
        }"##;
        let r: MethodologyRule = serde_json::from_str(json).unwrap();
        assert_eq!(r.target, RuleTarget::User);
    }

    #[test]
    fn rule_target_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&RuleTarget::Counterpart).unwrap(),
            "\"counterpart\""
        );
    }

    #[test]
    fn rule_target_matches_speaker_like_lexical() {
        use crate::transcribe::SpeakerId;
        assert!(RuleTarget::User.matches(SpeakerId::Founder));
        assert!(!RuleTarget::User.matches(SpeakerId::Prospect));
        assert!(RuleTarget::Counterpart.matches(SpeakerId::Prospect));
        assert!(!RuleTarget::Counterpart.matches(SpeakerId::Founder));
        assert!(RuleTarget::Any.matches(SpeakerId::Founder));
        assert!(RuleTarget::Any.matches(SpeakerId::Prospect));
        // Unknown channel is never the target of a seat-specific rule.
        assert!(!RuleTarget::User.matches(SpeakerId::Unknown));
        assert!(!RuleTarget::Counterpart.matches(SpeakerId::Unknown));
    }

    #[test]
    fn seat_labels_absent_in_legacy_modes_resolve_to_defaults() {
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
        assert_eq!(mode.user_label, None);
        assert_eq!(mode.counterpart_label, None);
        // The runtime always reads through the resolvers, which fall back to
        // the historical FOUNDER/PROSPECT tokens so legacy modes are byte-identical.
        assert_eq!(mode.user_label_or_default(), "FOUNDER");
        assert_eq!(mode.counterpart_label_or_default(), "PROSPECT");
    }

    #[test]
    fn seat_labels_round_trip_when_present() {
        let mut m = fixture();
        m.user_label = Some("YOU".into());
        m.counterpart_label = Some("FOUNDER".into());
        let json = serde_json::to_string(&m).unwrap();
        let back: CustomMode = serde_json::from_str(&json).unwrap();
        assert_eq!(back.user_label_or_default(), "YOU");
        assert_eq!(back.counterpart_label_or_default(), "FOUNDER");
    }

    #[test]
    fn timer_match_threshold_deserializes_leniently() {
        // A compiler-LLM emitting a float or numeric string must not
        // reject the user's whole compiled mode.
        let t: TimerMatch = serde_json::from_str(r#"{"threshold_secs": 180}"#).unwrap();
        assert_eq!(t.threshold_secs, 180);
        assert_eq!(t.speaker, LexicalSpeaker::User);
        let t: TimerMatch =
            serde_json::from_str(r#"{"threshold_secs": 90.5, "speaker": "counterpart"}"#).unwrap();
        assert_eq!(t.threshold_secs, 91);
        assert_eq!(t.speaker, LexicalSpeaker::Counterpart);
        let t: TimerMatch = serde_json::from_str(r#"{"threshold_secs": "240"}"#).unwrap();
        assert_eq!(t.threshold_secs, 240);
        // Garbage still fails (the rule, and thus the mode, is malformed).
        assert!(serde_json::from_str::<TimerMatch>(r#"{"threshold_secs": "soon"}"#).is_err());
        assert!(serde_json::from_str::<TimerMatch>(r#"{"threshold_secs": -5}"#).is_err());
    }

    #[test]
    fn llm_coach_rules_excludes_timer_rules() {
        let mut m = fixture();
        m.coach_rules.push(MethodologyRule {
            id: "VC-T1".into(),
            name: "Monologue watch".into(),
            family: RuleFamily::StopAndRedirect,
            trigger: "USER talks 3+ minutes continuously.".into(),
            examples: vec![],
            nudge_action: "Pause — hand the floor back.".into(),
            emoji_default: "🛑".into(),
            target: RuleTarget::User,
            lexical_match: None,
            timer_match: Some(TimerMatch {
                threshold_secs: 180,
                speaker: LexicalSpeaker::User,
            }),
        });
        let ids: Vec<&str> = m.llm_coach_rules().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["VC-01"], "timer rules must never reach a live LLM surface");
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

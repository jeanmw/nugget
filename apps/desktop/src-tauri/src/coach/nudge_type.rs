//! Typed nudge vocabulary (Phase 2 Track A, strategy §8.3).
//!
//! Five types, fixed labels, no free-form categories — recognition
//! replaces reading. The type is a pure function of RULE IDENTITY,
//! computed here in Rust: the model never picks it (model-authored
//! labels are how severity ended up 96% "critical"), and severity is
//! now DERIVED from the type/family instead of parsed from the model.
//!
//! Label policy (approved 2026-07-22, A3 refinement): builtin modes and
//! machine-GENERATED coaches (live auto-select compiles, id prefix
//! `generated:` — the user never wrote those rules) render the five
//! fixed labels; user-AUTHORED custom modes keep the author's own rule
//! names on the chip (they know their rules; a "define industry jargon"
//! mode must stay legible as itself). Types are still computed for
//! authored modes — the slug rides the row for analytics and the
//! severity derivation — the fixed label is what's skipped.
//!
//! "They asked you…" (`unanswered`) is deliberately absent from every
//! LLM mapping: it is a deterministic dwell detector by design (GEN-02
//! mechanics), shipping as its own Rust detector later. Mapping an LLM
//! rule to it would launder model inference as determinism.

use std::collections::HashMap;

use crate::coach::coach_loop::Nudge;
use crate::coach::custom_mode::{CustomMode, RuleFamily};
use crate::coach::suppress::normalize_rule;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NudgeType {
    LetThemTalk,
    LockItIn,
    PinItDown,
    TheyAskedYou,
    HeadsUp,
}

impl NudgeType {
    /// Plain-word chip label — the five strings users learn to recognize.
    /// Renamed 2026-07-23 (Pass-2.1 dogfood): the action-verb names read
    /// as instantly-actionable instructions where the old idioms needed
    /// decoding mid-call ("Lock it in" — lock what in? "Heads up" —
    /// about what?). "Let them talk" already passed that test.
    pub fn label(self) -> &'static str {
        match self {
            NudgeType::LetThemTalk => "Let them talk",
            NudgeType::LockItIn => "Confirm next steps",
            NudgeType::PinItDown => "Get specific",
            NudgeType::TheyAskedYou => "They asked you…",
            NudgeType::HeadsUp => "Pause",
        }
    }

    /// Fixed per-type emoji — one glyph per family, everywhere (Pass-2.1:
    /// the model-chosen emoji column rendered the SAME family as 🎯/🛑/🔒/💰
    /// across one day's calls, destroying the recognition the fixed labels
    /// exist to build).
    pub fn emoji(self) -> &'static str {
        match self {
            NudgeType::LetThemTalk => "👂",
            NudgeType::LockItIn => "📅",
            NudgeType::PinItDown => "🔎",
            NudgeType::TheyAskedYou => "❓",
            NudgeType::HeadsUp => "⚠️",
        }
    }

    /// Stable machine slug (DB column, wire field, analytics).
    pub fn slug(self) -> &'static str {
        match self {
            NudgeType::LetThemTalk => "pacing",
            NudgeType::LockItIn => "commit",
            NudgeType::PinItDown => "pin",
            NudgeType::TheyAskedYou => "unanswered",
            NudgeType::HeadsUp => "flag",
        }
    }

    /// Tier the type earns for BUILTIN modes: pacing and commitment
    /// moments interrupt (deterministic-or-momentum-critical, §8.3);
    /// everything else is ambient. Custom modes derive severity from the
    /// author's rule FAMILY instead (see `TypingPolicy::for_custom`) —
    /// a StopAndRedirect stays an interrupt even though its type is
    /// Heads up, because that's the author saying "interrupt me".
    fn builtin_severity(self) -> &'static str {
        match self {
            NudgeType::LetThemTalk | NudgeType::LockItIn => "critical",
            _ => "suggestion",
        }
    }
}

/// Family for a GUIDANCE card — same four-word vocabulary as nudges
/// (Pass-2.1: cards rendered untitled with model-chosen emoji, and the
/// feedback read them as "nudges with no title"; one vocabulary, every
/// surface). Conversion-shaped cards are commitment moves regardless of
/// kind; "anticipate" warns about what's coming; everything else is an
/// ask-next dig.
pub fn card_family(kind: &str, text: &str) -> NudgeType {
    if crate::coach::phase::is_conversion_card(text) {
        NudgeType::LockItIn
    } else if kind == "anticipate" {
        NudgeType::HeadsUp
    } else {
        NudgeType::PinItDown
    }
}

/// Whether a guidance card should be DEFERRED to post-call advice rather
/// than surfaced live (Pass-2.3). The `anticipate` genre ("They'll push
/// on X", "They just asked Y — answer it") is reflective coaching, not a
/// live intervention: every such card across the 2026-07-24 dogfood was
/// rated "good post-call, not worth live attention" — predicting a
/// question the founder can't newly answer mid-call isn't actionable, and
/// the genre flooded a Q&A-heavy pitch while starving the close. A
/// conversion-shaped anticipate card is a commit move and stays live.
/// `shape_enforced` scopes this to builtin coaches; authored custom modes
/// keep their guidance behavior.
pub fn card_defers_to_post_call(shape_enforced: bool, kind: &str, text: &str) -> bool {
    shape_enforced && kind == "anticipate" && !crate::coach::phase::is_conversion_card(text)
}

fn family_type(family: RuleFamily) -> NudgeType {
    match family {
        RuleFamily::StopAndRedirect | RuleFamily::ReAnchor => NudgeType::HeadsUp,
        RuleFamily::TestTheSignal | RuleFamily::PinToPast | RuleFamily::Proactive => {
            NudgeType::PinItDown
        }
        RuleFamily::CommercialAction => NudgeType::LockItIn,
    }
}

fn family_severity(family: RuleFamily) -> &'static str {
    // Phase 1 item 7's deliberate map, unchanged: only StopAndRedirect
    // and CommercialAction render at interrupt tier for custom modes.
    match family {
        RuleFamily::StopAndRedirect | RuleFamily::CommercialAction => "critical",
        _ => "suggestion",
    }
}

/// Per-mode typing policy, applied to every LLM coach nudge after rule
/// normalization (live loop AND eval replay — one code path).
#[derive(Debug, Clone, Default)]
pub struct TypingPolicy {
    map: HashMap<String, (NudgeType, &'static str)>,
    /// `None` = policy inactive (General: its observations keep their
    /// own labels/severities — the typed vocabulary is a coached-mode
    /// concept and retyping General risks the observation-only invariant).
    default: Option<(NudgeType, &'static str)>,
    fixed_labels: bool,
    /// Teleprompter body-shape enforcement (builtins only: authored
    /// custom bodies follow the author's own register — the jargon-
    /// definition mode's "body" is an explanation, not a next sentence).
    pub shape_enforced: bool,
}

impl TypingPolicy {
    pub fn for_mode(mode_wire: &str, custom: Option<&CustomMode>) -> Self {
        use NudgeType::*;
        fn put(
            map: &mut HashMap<String, (NudgeType, &'static str)>,
            ids: &[&str],
            ty: NudgeType,
        ) {
            for id in ids {
                map.insert(normalize_rule(id), (ty, ty.builtin_severity()));
            }
        }
        let mut map: HashMap<String, (NudgeType, &'static str)> = HashMap::new();
        match mode_wire {
            "discovery" => {
                put(&mut map, &["soft_commit"], LockItIn);
                put(
                    &mut map,
                    &["vague_answer", "hypothetical", "no_past_example", "proactive"],
                    PinItDown,
                );
                put(
                    &mut map,
                    &["pitching", "leading", "approval_seeking", "compliment"],
                    HeadsUp,
                );
                // Damage prevention keeps interrupt tier despite its Pause
                // type — same author-says-interrupt arm as F-04 (2 seconds
                // to not finish a damaging sentence).
                map.insert(normalize_rule("unforced_error"), (HeadsUp, "critical"));
            }
            "sales" => {
                put(&mut map, &["S-04", "S-09", "S-11", "S-12b"], LockItIn);
                put(&mut map, &["S-05", "S-06", "S-07"], PinItDown);
                put(
                    &mut map,
                    &["S-01", "S-02", "S-03", "S-08", "S-10", "S-12a"],
                    HeadsUp,
                );
                map.insert(normalize_rule("unforced_error"), (HeadsUp, "critical"));
            }
            "fundraising" => {
                put(&mut map, &["F-03a", "F-03b", "F-06"], LockItIn);
                put(&mut map, &["F-02", "F-03c"], PinItDown);
                put(&mut map, &["F-01"], HeadsUp);
                // F-05 is the turn-structure rule — the pacing family's
                // LLM half in the one mode without a standard PACE-01.
                put(&mut map, &["F-05"], LetThemTalk);
                // F-04 (unsolicited weakness disclosure) keeps interrupt
                // tier despite its Heads-up type: the rulebook ranks it
                // top priority ("2 seconds to not finish a damaging
                // sentence") — the §8.3 author-says-interrupt arm,
                // mode-authored by us.
                map.insert(normalize_rule("F-04"), (HeadsUp, "critical"));
            }
            "general" => {
                return Self::default();
            }
            _ => {}
        }
        if let Some(cm) = custom {
            for r in &cm.coach_rules {
                map.insert(
                    normalize_rule(&r.id),
                    (family_type(r.family), family_severity(r.family)),
                );
            }
            return Self {
                map,
                default: Some((HeadsUp, "suggestion")),
                // The user never wrote a generated coach's rules, so the
                // five fixed labels carry the meaning; authored modes
                // keep the author's names.
                fixed_labels: cm.id.starts_with("generated:"),
                shape_enforced: false,
            };
        }
        let active = !map.is_empty();
        Self {
            map,
            default: active.then_some((HeadsUp, "suggestion")),
            fixed_labels: active,
            shape_enforced: active,
        }
    }

    /// Overwrite the model-authored severity (dead as a signal — 96%
    /// self-labeled critical) and stamp the type; fixed-label modes get
    /// the five recognizable titles AND the fixed per-type emoji (the
    /// model-chosen emoji varied within one family — Pass-2.1). Authored
    /// customs keep the author's label and emoji_default.
    pub fn apply(&self, nudge: &mut Nudge) {
        let Some(default) = self.default else {
            return;
        };
        let (ty, severity) = self.map.get(&nudge.rule).copied().unwrap_or(default);
        nudge.severity = severity.to_string();
        nudge.nudge_type = Some(ty.slug().to_string());
        if self.fixed_labels {
            nudge.label = ty.label().to_string();
            nudge.emoji = ty.emoji().to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nudge(rule: &str, label: &str, severity: &str) -> Nudge {
        Nudge {
            emoji: "🎯".into(),
            label: label.into(),
            text: "Ask what that cost them last week.".into(),
            severity: severity.into(),
            rule: rule.into(),
            evidence_quote: String::new(),
            t_anchor: 10.0,
            nudge_type: None,
        }
    }

    #[test]
    fn builtin_types_override_model_severity_and_label() {
        let p = TypingPolicy::for_mode("discovery", None);
        // The model self-labels critical (96% of the time — the review's
        // dead-signal finding); the type decides instead.
        let mut n = nudge("pitching", "Pitching", "critical");
        p.apply(&mut n);
        assert_eq!(n.severity, "suggestion");
        assert_eq!(n.label, "Pause");
        assert_eq!(n.emoji, "⚠️");
        assert_eq!(n.nudge_type.as_deref(), Some("flag"));

        let mut n = nudge("soft_commit", "Soft commit", "suggestion");
        p.apply(&mut n);
        assert_eq!(n.severity, "critical");
        assert_eq!(n.label, "Confirm next steps");
        assert_eq!(n.emoji, "📅");
        assert_eq!(n.nudge_type.as_deref(), Some("commit"));

        // Unknown ids land on the ambient flag default.
        let mut n = nudge("made_up_rule", "X", "critical");
        p.apply(&mut n);
        assert_eq!(n.severity, "suggestion");
        assert_eq!(n.nudge_type.as_deref(), Some("flag"));
        assert!(p.shape_enforced);
    }

    #[test]
    fn sales_and_fundraising_maps_cover_the_rulebooks() {
        let p = TypingPolicy::for_mode("sales", None);
        let mut n = nudge("S-09", "No next step", "critical");
        p.apply(&mut n);
        assert_eq!((n.severity.as_str(), n.label.as_str()), ("critical", "Confirm next steps"));
        let mut n = nudge("S-02", "Premature pitch", "critical");
        p.apply(&mut n);
        assert_eq!((n.severity.as_str(), n.label.as_str()), ("suggestion", "Pause"));

        let p = TypingPolicy::for_mode("fundraising", None);
        let mut n = nudge("F-05", "Monologue", "critical");
        p.apply(&mut n);
        assert_eq!((n.severity.as_str(), n.label.as_str()), ("critical", "Let them talk"));
        let mut n = nudge("F-02", "Numbers evasion", "critical");
        p.apply(&mut n);
        assert_eq!((n.severity.as_str(), n.label.as_str()), ("suggestion", "Get specific"));
        // F-04 keeps interrupt tier despite its Heads-up type — the
        // rulebook's top-priority stop-mid-sentence rule (§8.3
        // author-says-interrupt arm).
        let mut n = nudge("F-04", "Unforced error", "suggestion");
        p.apply(&mut n);
        assert_eq!((n.severity.as_str(), n.label.as_str()), ("critical", "Pause"));
    }

    #[test]
    fn anticipate_cards_defer_to_post_call_in_builtin_modes_only() {
        // Reflective anticipation → post-call (the 2026-07-24 fundraising
        // flood: 6 of 8 live items were anticipate cards, all rated
        // post-call).
        assert!(card_defers_to_post_call(true, "anticipate", "They'll push on traction next"));
        // A conversion-shaped anticipate card is a commit move — stays live.
        assert!(!card_defers_to_post_call(
            true,
            "anticipate",
            "Ask to book the follow-up call Thursday"
        ));
        // Actionable genres (Get specific / ask-back) always stay live.
        assert!(!card_defers_to_post_call(true, "follow_up", "What did that cost you last quarter?"));
        assert!(!card_defers_to_post_call(true, "verify", "Has security ever blocked a purchase?"));
        // Custom/generated coaches keep their authored guidance behavior.
        assert!(!card_defers_to_post_call(false, "anticipate", "They'll push on traction next"));
    }

    #[test]
    fn general_is_exempt_from_typing() {
        let p = TypingPolicy::for_mode("general", None);
        let mut n = nudge("GEN-02", "Unanswered", "info");
        p.apply(&mut n);
        assert_eq!(n.severity, "info");
        assert_eq!(n.label, "Unanswered");
        assert_eq!(n.nudge_type, None);
        assert!(!p.shape_enforced);
    }

    fn custom_fixture() -> CustomMode {
        use crate::coach::custom_mode::{MethodologyRule, ModeSource};
        CustomMode {
            id: "cm_test".into(),
            slug: "test".into(),
            label: "Test Mode".into(),
            emoji: "🧪".into(),
            accent_color: "#fff".into(),
            persona: "p".into(),
            one_liner: "o".into(),
            coach_rules: vec![MethodologyRule {
                id: "JW-01".into(),
                name: "Jargon watch".into(),
                family: RuleFamily::StopAndRedirect,
                trigger: "industry jargon came up".into(),
                examples: vec![],
                nudge_action: "Here's what that term means in context.".into(),
                emoji_default: "🛑".into(),
                target: Default::default(),
                lexical_match: None,
                timer_match: None,
            }],
            guidance_focus: vec![],
            shared_triggers: vec![],
            nudge_level: 3,
            user_label: None,
            counterpart_label: None,
            source: ModeSource {
                free_form_description: "d".into(),
                ingested_urls: vec![],
                compiled_at: 0,
                compiler_model: "m".into(),
            },
            version: 1,
        }
    }

    #[test]
    fn authored_customs_keep_author_labels_generated_get_fixed() {
        let mut cm = custom_fixture();
        let rule_id = normalize_rule(&cm.coach_rules[0].id);
        let author_name = "Jargon watch";

        let p = TypingPolicy::for_mode(&format!("custom:{}", cm.id), Some(&cm));
        let mut n = nudge(&rule_id, author_name, "suggestion");
        p.apply(&mut n);
        // Family map: StopAndRedirect = author-sanctioned interrupt,
        // typed "flag", label untouched (the author knows their rules).
        assert_eq!(n.severity, "critical");
        assert_eq!(n.label, author_name);
        assert_eq!(n.nudge_type.as_deref(), Some("flag"));
        assert!(!p.shape_enforced, "authored bodies follow the author's register");

        // A live-generated coach: the user never wrote these rules — the
        // fixed vocabulary carries the meaning.
        cm.id = "generated:session-123".into();
        let p = TypingPolicy::for_mode("custom:generated", Some(&cm));
        let mut n = nudge(&rule_id, "Some Rule Name", "suggestion");
        p.apply(&mut n);
        assert_eq!(n.label, "Pause");
        assert_eq!(n.emoji, "⚠️");
    }
}

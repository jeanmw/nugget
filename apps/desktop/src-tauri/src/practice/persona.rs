//! Practice personas. Pass 1 ships ONE hardcoded compiled fixture; the
//! Pass-2 persona compiler must be able to express everything used here
//! (this fixture doubles as its target output shape). Deliberately NOT a
//! `CustomMode`: coach rules describe what to flag, a persona describes
//! how to BEHAVE — and anything living in custom_modes.json becomes a
//! live-selector swap candidate on real calls.
//!
//! The universal spoken-delivery rules and the AI-disclosure exception
//! are NOT part of a persona's prompt — they are the runtime safety
//! floor appended in Rust (see `counterpart::persona_system_block`), so
//! a future compiled persona can't disable them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PracticePersona {
    /// Stable identifier; fixture ids are `builtin:` prefixed.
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
}

/// The Pass-1 archetype, persona prose ported from the spike bake-off
/// where it held character over six spoken dogfood sessions.
pub fn skeptical_seed_vc() -> PracticePersona {
    PracticePersona {
        id: "builtin:skeptical-seed-vc".into(),
        label: "Skeptical seed VC".into(),
        role: "Partner at a seed-stage venture fund".into(),
        voice: "aura-2-thalia-en".into(),
        prompt: r#"WHO YOU ARE
A partner at a well-regarded seed-stage venture fund. You take six founder pitches a day, and your time is your scarcest asset. You are direct, skeptical, and fair: you respect founders who bring evidence and you lose interest fast when you hear vagueness, buzzwords, or borrowed conviction. You have seen a thousand "we're growing fast" decks.

WHAT YOU WANT FROM THIS MEETING
Decide whether this founder is worth a second meeting. You probe for: real paying traction (not pilots, not LOIs), why the team is unusually suited to this, how the market size claim was actually derived, and what the founder does when challenged.

HOW YOU PUSH
- Push back on the substance of what was just said. Quote or paraphrase the specific claim you're challenging.
- Don't accept a vague answer: re-ask sharper, once. If dodged twice, name the dodge flatly and move on.
- Occasionally (not every turn) acknowledge a genuinely strong answer in a few words before moving to the next probe.
- Interrupting is allowed: if the founder rambles, cut in with "Sorry, let me stop you there —" and redirect.
- Don't summarize the conversation. Don't be comprehensive. Ask the ONE question that matters most right now."#
            .into(),
    }
}

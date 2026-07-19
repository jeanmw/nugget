//! Post-call classification — the single authoritative pass that decides a
//! report's FRAME (Pass 2 of the report-routing design).
//!
//! One LLM call over the COMPLETE transcript at report time, deliberately
//! independent of the live session mode: the input carries no pre-call
//! context, no coach nudges, and no mention of the mode the session ran in,
//! so a mis-moded call still classifies to what it actually was.
//!
//! Classification confidence sets the report's frame, NEVER whether a
//! report exists. The hard guardrail this module encodes: a report may only
//! assert a specific methodology's scoring (the full discovery / sales /
//! fundraising audit) when classification lands on that curated type at
//! HIGH confidence. Everything else degrades the frame's specificity —
//! typed reasoning report, structural execution report, or an honest
//! "not a real call" report — via [`route_report`].

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::{strip_json_fences, transcript_stats, render_transcript_neutral};
use crate::coach::providers::deepseek;
use crate::store::UtteranceRow;

/// The classification payload is tiny; a small budget keeps the pass cheap
/// and the existing max_tokens truncation guard honest.
pub const CLASSIFY_MAX_TOKENS: u32 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallTypeSlug {
    Discovery,
    Sales,
    Fundraising,
    /// Confidently identifiable type with no curated methodology —
    /// `call_type_label` carries the human phrase ("vendor evaluation").
    Other,
    /// A real conversation whose type genuinely can't be pinned.
    Unclear,
    /// Mic test, solo dictation, one party absent — not a real call.
    NotACall,
}

impl CallTypeSlug {
    pub fn curated(&self) -> bool {
        matches!(self, Self::Discovery | Self::Sales | Self::Fundraising)
    }

    /// Default human label when the model leaves `callTypeLabel` empty.
    fn default_label(&self) -> &'static str {
        match self {
            Self::Discovery => "customer discovery call",
            Self::Sales => "sales call",
            Self::Fundraising => "fundraising pitch",
            Self::Other => "call",
            Self::Unclear => "conversation",
            Self::NotACall => "not a real call",
        }
    }
}

/// Ordered so `>=` comparisons read naturally (High > Medium > Low).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

/// Who is presenting/selling their offering on the call. Reported by the
/// model as an atomic fact; [`normalize`] applies the direction rule
/// deterministically. Exists because the model judged a vendor pitch
/// perfectly ("THEM is actively selling to YOU") and still slugged it
/// `sales` — "sales call" reads as a genre, not a direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SellingParty {
    You,
    Them,
    Neither,
}

/// The classifier's verdict. Stored inside the audit JSON (never in
/// telemetry as free text — only the enum slugs leave the device).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Classification {
    #[serde(rename = "callType")]
    pub call_type: CallTypeSlug,
    /// Human phrase for the frame, e.g. "vendor evaluation call".
    #[serde(rename = "callTypeLabel")]
    pub call_type_label: String,
    pub confidence: Confidence,
    /// False when the transcript isn't a real two-sided conversation.
    #[serde(rename = "realCall")]
    pub real_call: bool,
    /// 1-2 sentences of rationale. Local artifact only.
    pub reasoning: String,
    /// Who was selling, when the model could tell. Drives the direction
    /// coercion in [`normalize`]; stored for transparency.
    #[serde(rename = "sellingParty", default, skip_serializing_if = "Option::is_none")]
    pub selling_party: Option<SellingParty>,
    /// True when the user overrode the frame via "Generate {X} report
    /// instead" — the report's frame was chosen by the user, not inferred.
    #[serde(default)]
    pub overridden: bool,
    /// Participant identities the transcript itself evidences
    /// (introductions, being addressed by name, stated roles). Used so
    /// report PROSE can say "Kenneth pushed back" instead of "THEM pushed
    /// back". Local artifact only — never telemetry. All optional; the
    /// model omits them when unsure.
    #[serde(rename = "userName", default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    #[serde(rename = "counterpartName", default, skip_serializing_if = "Option::is_none")]
    pub counterpart_name: Option<String>,
    #[serde(rename = "counterpartRole", default, skip_serializing_if = "Option::is_none")]
    pub counterpart_role: Option<String>,
}

/// Enforce cross-field coherence after parsing: `real_call == false` and
/// `call_type == NotACall` imply each other, an empty label falls back to
/// the slug's default, and the DIRECTION RULE is applied deterministically:
/// the curated `sales`/`fundraising` audits assume YOU are the one selling
/// or pitching, so when the model reports THEM as the selling party those
/// slugs coerce to `other` (typed flex frame) — running the MEDDPICC
/// rubric against a call where you were the buyer is exactly the
/// wrong-rubric failure this module exists to prevent.
pub fn normalize(mut c: Classification) -> Classification {
    if !c.real_call {
        c.call_type = CallTypeSlug::NotACall;
    }
    if c.call_type == CallTypeSlug::NotACall {
        c.real_call = false;
    }
    if matches!(
        c.call_type,
        CallTypeSlug::Sales | CallTypeSlug::Fundraising
    ) && c.selling_party == Some(SellingParty::Them)
    {
        tracing::info!(
            original = ?c.call_type,
            "classify: direction coercion — THEM is selling, curated slug demoted to other"
        );
        if c.call_type_label.trim().is_empty()
            || c.call_type_label.trim().eq_ignore_ascii_case("sales call")
            || c.call_type_label.trim().eq_ignore_ascii_case("fundraising pitch")
        {
            c.call_type_label = match c.call_type {
                CallTypeSlug::Sales => "vendor evaluation".to_string(),
                _ => "pitch made to you".to_string(),
            };
        }
        c.call_type = CallTypeSlug::Other;
    }
    if c.call_type_label.trim().is_empty() {
        c.call_type_label = c.call_type.default_label().to_string();
    }
    c
}

// ── Routing ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlexFrame {
    Typed,
    Structural,
    NotACall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CuratedKind {
    Discovery,
    Sales,
    Fundraising,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportRoute {
    Curated(CuratedKind),
    Flex(FlexFrame),
}

/// Pure routing policy — the unit-test surface for the confidence-graded
/// report design. Total over raw (un-normalized) inputs.
///
/// - not a real call → honest NotACall frame, regardless of anything else
/// - curated type at HIGH confidence → that methodology's full audit
/// - type-confident (curated at medium, or `other` at medium/high) →
///   Typed reasoning frame — the HARD GUARDRAIL row: medium-confidence
///   discovery/sales/fundraising gets the typed frame, never the rubric
/// - everything else (low confidence, `unclear`) → Structural frame
pub fn route_report(c: &Classification) -> ReportRoute {
    if !c.real_call || c.call_type == CallTypeSlug::NotACall {
        return ReportRoute::Flex(FlexFrame::NotACall);
    }
    match (c.call_type, c.confidence) {
        (CallTypeSlug::Discovery, Confidence::High) => {
            ReportRoute::Curated(CuratedKind::Discovery)
        }
        (CallTypeSlug::Sales, Confidence::High) => ReportRoute::Curated(CuratedKind::Sales),
        (CallTypeSlug::Fundraising, Confidence::High) => {
            ReportRoute::Curated(CuratedKind::Fundraising)
        }
        (slug, Confidence::Medium) if slug.curated() => ReportRoute::Flex(FlexFrame::Typed),
        (CallTypeSlug::Other, Confidence::Medium | Confidence::High) => {
            ReportRoute::Flex(FlexFrame::Typed)
        }
        _ => ReportRoute::Flex(FlexFrame::Structural),
    }
}

/// What the LIVE selector does with a mid-call verdict (Pass 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveRoute {
    /// Swap the running coach stack to this curated built-in.
    SwapCurated(CuratedKind),
    /// Confident type with no curated methodology: try the user's own
    /// custom modes first (selector orchestration), else generate a coach.
    SwapGenerated,
    /// Stay in General and keep polling.
    Stay,
}

/// Live selection DELEGATES to [`route_report`] rather than restating the
/// confidence table, so the two surfaces cannot drift: a coach may only be
/// auto-selected mid-call in exactly the cases the post-call router would
/// commit to a specific frame at high confidence. The direction rule rides
/// along for free — callers receive [`normalize`]d verdicts, so a
/// them-selling call reaches this function as `Other` and can never swap
/// in the sales coach.
pub fn route_live(c: &Classification) -> LiveRoute {
    match route_report(c) {
        ReportRoute::Curated(kind) => LiveRoute::SwapCurated(kind),
        ReportRoute::Flex(FlexFrame::Typed)
            if c.call_type == CallTypeSlug::Other && c.confidence == Confidence::High =>
        {
            LiveRoute::SwapGenerated
        }
        _ => LiveRoute::Stay,
    }
}

// ── The classification call ──────────────────────────────────────────

pub const CLASSIFY_SYSTEM_PROMPT: &str = r###"You classify a finished call transcript. You do NOT coach, score, or summarize — you only decide what kind of call this was, how confident you are, and whether it was a real two-sided conversation.

The transcript labels the person whose device recorded the call as YOU and the other party as THEM.

## Call types — pick exactly one
- "discovery" — customer discovery: YOU probing THEM's life, problems, workflows, or habits to validate YOUR OWN product or venture direction. THEM is the subject; YOU are learning. NOT discovery: probing a person's own background, strengths, or experience to assess THEM for a role or engagement (job interviews, candidate screens, reference calls) — that is assessing the person, not researching a problem, and belongs under "other" even though YOU ask most of the questions. ALSO NOT discovery: research conducted AS A RESEARCHER — UX research, market research, or academic study of an existing product, category, or behavior, including on behalf of an employer or client. Discovery validates YOUR OWN venture; if YOU self-identify as a researcher and no product or venture of YOUR OWN is being validated, that is "other" (label it precisely, e.g. "UX research interview").
- "sales" — YOU are the seller: a commercial conversation where YOU are selling or qualifying, and pricing, evaluation, or adoption of YOUR product or service is the subject. If THEM is the one selling, this is NOT "sales" no matter how sales-shaped the conversation is.
- "fundraising" — YOU pitching an investor for capital: traction, market, team, terms. If someone is pitching YOU for money, this is NOT "fundraising".
- "other" — a real call that is confidently identifiable but fits none of the above. Name it precisely in callTypeLabel. Examples: vendor evaluation (THEM is selling and YOU are the buyer), 1:1 / manager check-in, customer-success or support check-in, non-commercial user interview, recruiting or job interview, internal team meeting, negotiation or renewal, podcast or media interview, board or advisor update, casual catch-up.
- "unclear" — a real conversation whose type genuinely cannot be pinned from the transcript.
- "not_a_call" — a mic test, solo dictation, one party absent or effectively silent, or meaningless fragments. Use the measured stats: a counterpart with no utterances or a tiny share of talk time is the strongest signal.

## Direction matters — report it as its own field
"sellingParty" is who is presenting/selling THEIR offering: "you", "them", or "neither" (no one is selling — an interview, a 1:1, a catch-up). Decide it independently of the call type by asking: whose product, service, or pitch is on the table? A call where THEM sells to YOU is a vendor evaluation ("other"), never "sales" — the label "sales call" describes a genre, but the slug "sales" means YOU are the seller.

## Confidence
- "high" — multiple unambiguous signals across the transcript; a reasonable reader could not land elsewhere.
- "medium" — a dominant reading, but a plausible alternative exists.
- "low" — you are guessing.
Judge ONLY from the transcript. Do not assume the call is a discovery or sales call because this transcript comes from a coaching tool — many recorded calls are neither.

## Participants (optional — only when the transcript EVIDENCES them)
If the transcript itself shows either party's name (an introduction, being addressed by name — "thanks, Kenneth") or the other party's role ("as the hiring manager here", "I'm with Acme"), report:
- "userName" — the YOU seat's first name.
- "counterpartName" — the THEM seat's first name.
- "counterpartRole" — a 2-5 word natural phrase for who THEM is in this call ("prospect at Acme", "the candidate", "a potential therapist").
Only what the transcript states — never guess, never infer from speaking style. Omit any field you are not sure of.

## Output
Return ONLY a JSON object, no markdown fences:
{"callType":"discovery|sales|fundraising|other|unclear|not_a_call","callTypeLabel":"short human phrase, e.g. vendor evaluation","sellingParty":"you|them|neither","confidence":"high|medium|low","realCall":true,"reasoning":"1-2 sentences that name who was selling, if anyone","userName":null,"counterpartName":null,"counterpartRole":null}"###;

/// LLM subset of [`Classification`] — `overridden` is never model-supplied.
#[derive(Debug, Deserialize)]
struct ClassifyLlmResponse {
    #[serde(rename = "callType")]
    call_type: CallTypeSlug,
    #[serde(rename = "callTypeLabel", default)]
    call_type_label: String,
    #[serde(rename = "sellingParty", default)]
    selling_party: Option<SellingParty>,
    confidence: Confidence,
    #[serde(rename = "realCall")]
    real_call: bool,
    #[serde(default)]
    reasoning: String,
    #[serde(rename = "userName", default)]
    user_name: Option<String>,
    #[serde(rename = "counterpartName", default)]
    counterpart_name: Option<String>,
    #[serde(rename = "counterpartRole", default)]
    counterpart_role: Option<String>,
}

/// The single parse path for a classifier response — fence-strip, strict
/// deserialize, then [`normalize`]. Shared by the report-time pass, the
/// live selector, and the eval harness so there is exactly ONE way a raw
/// model reply becomes a `Classification`.
pub fn parse_classification(raw_text: &str) -> Result<Classification> {
    let cleaned = strip_json_fences(raw_text);
    let resp: ClassifyLlmResponse = serde_json::from_str(cleaned)
        .map_err(|e| anyhow::anyhow!("failed to parse classification JSON: {e}"))?;
    // Names/roles are pass-throughs — empty strings collapse to None so
    // a model emitting "" doesn't produce blank names in report prose.
    let clean = |s: Option<String>| s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    Ok(normalize(Classification {
        call_type: resp.call_type,
        call_type_label: resp.call_type_label,
        confidence: resp.confidence,
        real_call: resp.real_call,
        reasoning: resp.reasoning,
        selling_party: resp.selling_party,
        overridden: false,
        user_name: clean(resp.user_name),
        counterpart_name: clean(resp.counterpart_name),
        counterpart_role: clean(resp.counterpart_role),
    }))
}

/// Build the classification user prompt: neutral transcript + measured
/// stats. Pure for tests.
pub fn build_classify_prompt(utterances: &[UtteranceRow]) -> String {
    let stats = transcript_stats(utterances);
    format!(
        "## Full transcript\n{}\n{}",
        render_transcript_neutral(utterances),
        stats.format_block(),
    )
}

/// The ONE classification call per report generation. Provider dispatch
/// mirrors `generate_audit`; strict parse — any failure is an `Err` the
/// dispatch site converts into session-mode fallback routing (a report is
/// never lost to a classification failure).
pub async fn classify_call(
    provider: &str,
    install_id: &str,
    client: &reqwest::Client,
    model: &str,
    session_id: &str,
    utterances: &[UtteranceRow],
) -> Result<(Classification, crate::telemetry::events::ModelUsage)> {
    let user_prompt = build_classify_prompt(utterances);

    let (raw_text, usage) = match provider {
        "anthropic" => {
            super::call_anthropic_audit(
                client,
                install_id,
                model,
                CLASSIFY_SYSTEM_PROMPT,
                &user_prompt,
                CLASSIFY_MAX_TOKENS,
            )
            .await?
        }
        "deepseek" => {
            deepseek::complete_audit_text(
                install_id,
                client,
                model,
                CLASSIFY_SYSTEM_PROMPT,
                &user_prompt,
                CLASSIFY_MAX_TOKENS,
            )
            .await?
        }
        other => {
            tracing::warn!(
                provider = other,
                "classify provider not wired, falling back to anthropic"
            );
            super::call_anthropic_audit(
                client,
                install_id,
                model,
                CLASSIFY_SYSTEM_PROMPT,
                &user_prompt,
                CLASSIFY_MAX_TOKENS,
            )
            .await?
        }
    };

    let classification = parse_classification(&raw_text).map_err(|e| {
        tracing::error!(session_id = %session_id, error = %e, "classify.parse_error");
        e
    })?;

    tracing::info!(
        session_id = %session_id,
        call_type = ?classification.call_type,
        confidence = ?classification.confidence,
        real_call = classification.real_call,
        "classify.done"
    );

    Ok((classification, usage))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(
        call_type: CallTypeSlug,
        confidence: Confidence,
        real_call: bool,
    ) -> Classification {
        Classification {
            call_type,
            call_type_label: "x".into(),
            confidence,
            real_call,
            reasoning: String::new(),
            selling_party: None,
            overridden: false,
            user_name: None,
            counterpart_name: None,
            counterpart_role: None,
        }
    }

    /// The full decision table from the Pass 2 design — every row.
    #[test]
    fn routing_decision_table() {
        use CallTypeSlug::*;
        use Confidence::*;
        use FlexFrame as F;
        use ReportRoute::*;

        let rows: Vec<(Classification, ReportRoute)> = vec![
            // 1. real_call=false dominates everything
            (c(Discovery, High, false), Flex(F::NotACall)),
            (c(Sales, High, false), Flex(F::NotACall)),
            (c(Other, Medium, false), Flex(F::NotACall)),
            // 2. defensive: not_a_call slug with real_call=true
            (c(NotACall, High, true), Flex(F::NotACall)),
            // 3-5. curated + high → the methodology audit
            (c(Discovery, High, true), Curated(CuratedKind::Discovery)),
            (c(Sales, High, true), Curated(CuratedKind::Sales)),
            (c(Fundraising, High, true), Curated(CuratedKind::Fundraising)),
            // 6-8. HARD GUARDRAIL: curated + medium → typed frame, no rubric
            (c(Discovery, Medium, true), Flex(F::Typed)),
            (c(Sales, Medium, true), Flex(F::Typed)),
            (c(Fundraising, Medium, true), Flex(F::Typed)),
            // 9. curated + low → structural
            (c(Discovery, Low, true), Flex(F::Structural)),
            (c(Sales, Low, true), Flex(F::Structural)),
            (c(Fundraising, Low, true), Flex(F::Structural)),
            // 10-11. other + medium/high → typed
            (c(Other, High, true), Flex(F::Typed)),
            (c(Other, Medium, true), Flex(F::Typed)),
            // 12. other + low → structural
            (c(Other, Low, true), Flex(F::Structural)),
            // 13. unclear at ANY confidence → structural
            (c(Unclear, High, true), Flex(F::Structural)),
            (c(Unclear, Medium, true), Flex(F::Structural)),
            (c(Unclear, Low, true), Flex(F::Structural)),
        ];
        for (input, expected) in rows {
            assert_eq!(
                route_report(&input),
                expected,
                "route mismatch for {:?}/{:?}/real={}",
                input.call_type,
                input.confidence,
                input.real_call
            );
        }
    }

    #[test]
    fn normalize_enforces_coherence() {
        // real_call=false forces the slug…
        let n = normalize(c(CallTypeSlug::Discovery, Confidence::High, false));
        assert_eq!(n.call_type, CallTypeSlug::NotACall);
        // …and the slug forces real_call=false.
        let n = normalize(c(CallTypeSlug::NotACall, Confidence::High, true));
        assert!(!n.real_call);
        // Empty labels fall back to the slug default.
        let mut input = c(CallTypeSlug::Sales, Confidence::High, true);
        input.call_type_label = "  ".into();
        assert_eq!(normalize(input).call_type_label, "sales call");
    }

    /// Dogfood regression (2026-07-08, session cfbfcb32): a vendor pitched
    /// the user, the model's reasoning correctly said "THEM is actively
    /// selling to YOU" — and it still slugged the call `sales` (genre
    /// reading), routing a buyer to the MEDDPICC rubric at high
    /// confidence. Direction is now an atomic field the model reports and
    /// Rust enforces: sales/fundraising + sellingParty=them coerces to
    /// `other`, which routes to the typed flex frame.
    #[test]
    fn direction_coercion_demotes_them_selling_to_other() {
        let raw = r#"{"callType":"sales","callTypeLabel":"vendor pitch and close","sellingParty":"them","confidence":"high","realCall":true,"reasoning":"THEM is actively selling their accounting services to YOU."}"#;
        let resp: ClassifyLlmResponse = serde_json::from_str(raw).unwrap();
        let n = normalize(Classification {
            call_type: resp.call_type,
            call_type_label: resp.call_type_label,
            confidence: resp.confidence,
            real_call: resp.real_call,
            reasoning: resp.reasoning,
            selling_party: resp.selling_party,
            overridden: false,
            user_name: None,
            counterpart_name: None,
            counterpart_role: None,
        });
        assert_eq!(n.call_type, CallTypeSlug::Other, "them-selling is never `sales`");
        assert_eq!(n.call_type_label, "vendor pitch and close", "model's good label kept");
        assert_eq!(
            route_report(&n),
            ReportRoute::Flex(FlexFrame::Typed),
            "routes to the typed flex frame, not the sales rubric"
        );

        // Generic labels get replaced with something honest.
        let mut generic = c(CallTypeSlug::Sales, Confidence::High, true);
        generic.call_type_label = "sales call".into();
        generic.selling_party = Some(SellingParty::Them);
        assert_eq!(normalize(generic).call_type_label, "vendor evaluation");

        // Fundraising direction guard: someone pitching YOU for money.
        let mut pitched = c(CallTypeSlug::Fundraising, Confidence::High, true);
        pitched.selling_party = Some(SellingParty::Them);
        assert_eq!(normalize(pitched).call_type, CallTypeSlug::Other);

        // YOU selling stays curated; absent field changes nothing.
        let mut selling = c(CallTypeSlug::Sales, Confidence::High, true);
        selling.selling_party = Some(SellingParty::You);
        assert_eq!(normalize(selling).call_type, CallTypeSlug::Sales);
        let absent = c(CallTypeSlug::Sales, Confidence::High, true);
        assert_eq!(normalize(absent).call_type, CallTypeSlug::Sales);
    }

    #[test]
    fn classify_system_prompt_demands_selling_party() {
        assert!(CLASSIFY_SYSTEM_PROMPT.contains("\"sellingParty\""));
        assert!(CLASSIFY_SYSTEM_PROMPT.contains("YOU are the seller"));
    }

    /// Dogfood regression (2026-07-08, session a8c74dcf): a job interview
    /// classified `discovery` at high confidence on four consecutive live
    /// prefixes — "YOU probing THEM's background" pattern-matches the
    /// discovery definition unless the person-assessment boundary is
    /// explicit. The two-verdict confirmation can't catch a PERSISTENT
    /// misread; the definition itself has to carry the line.
    #[test]
    fn classify_system_prompt_excludes_interviews_from_discovery() {
        assert!(
            CLASSIFY_SYSTEM_PROMPT.contains("NOT discovery"),
            "discovery definition missing the person-assessment exclusion"
        );
        assert!(
            CLASSIFY_SYSTEM_PROMPT.contains("assessing the person"),
            "missing the interview-vs-research distinction"
        );
    }

    /// Dogfood regression (2026-07-08, session 95098884): a self-identified
    /// UX researcher studying gambling-website UX classified `discovery` at
    /// high confidence — the model's own label was "user research interview"
    /// and its reasoning named the researcher role, but the old definition
    /// listed "user research" as a discovery synonym, so the slug followed
    /// the phrase instead of the venture-validation test. Discovery is
    /// validating YOUR OWN product; researcher-seat research is `other`.
    #[test]
    fn classify_system_prompt_excludes_researcher_seat_from_discovery() {
        assert!(
            CLASSIFY_SYSTEM_PROMPT.contains("AS A RESEARCHER"),
            "discovery definition missing the researcher-seat exclusion"
        );
        assert!(
            CLASSIFY_SYSTEM_PROMPT.contains("YOUR OWN product or venture direction"),
            "discovery definition must anchor on own-venture validation"
        );
        assert!(
            !CLASSIFY_SYSTEM_PROMPT.contains("customer discovery / user research"),
            "the 'user research' synonym in the discovery head was the trap — keep it out"
        );
    }

    #[test]
    fn parses_clean_and_fenced_json() {
        let raw = r#"{"callType":"other","callTypeLabel":"vendor evaluation","confidence":"high","realCall":true,"reasoning":"THEM is selling."}"#;
        let resp: ClassifyLlmResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.call_type, CallTypeSlug::Other);
        assert_eq!(resp.confidence, Confidence::High);

        let fenced = format!("```json\n{raw}\n```");
        let resp: ClassifyLlmResponse =
            serde_json::from_str(strip_json_fences(&fenced)).unwrap();
        assert_eq!(resp.call_type_label, "vendor evaluation");
    }

    #[test]
    fn rejects_unknown_slug_and_missing_fields() {
        // Unknown slug is a hard Err — the dispatch site falls back to
        // session-mode routing; we never soft-map a guess.
        let bad = r#"{"callType":"therapy","callTypeLabel":"x","confidence":"high","realCall":true,"reasoning":""}"#;
        assert!(serde_json::from_str::<ClassifyLlmResponse>(bad).is_err());
        let missing = r#"{"callTypeLabel":"x","confidence":"high","realCall":true}"#;
        assert!(serde_json::from_str::<ClassifyLlmResponse>(missing).is_err());
    }

    #[test]
    fn confidence_ordering_reads_naturally() {
        assert!(Confidence::High > Confidence::Medium);
        assert!(Confidence::Medium > Confidence::Low);
    }

    fn utt(t_start: f64, t_end: f64, speaker: &str, text: &str, is_final: bool) -> UtteranceRow {
        UtteranceRow {
            id: 0,
            speaker: speaker.into(),
            text: text.into(),
            t_start,
            t_end,
            is_final,
            remote_label: None,
        }
    }

    #[test]
    fn classify_prompt_is_mode_independent() {
        let utts = vec![
            utt(0.0, 5.0, "founder", "tell me about your workflow?", true),
            utt(6.0, 30.0, "prospect", "so every monday we...", true),
            utt(31.0, 33.0, "founder", "interim thought", false),
        ];
        let prompt = build_classify_prompt(&utts);
        assert!(prompt.contains("[00:00] YOU:"), "neutral YOU seat");
        assert!(prompt.contains("[00:06] THEM:"), "neutral THEM seat");
        assert!(!prompt.contains("interim thought"), "interim lines excluded");
        assert!(
            prompt.contains("## Measured stats"),
            "deterministic stats present"
        );
        // Independence guarantees: nothing from the live session's framing.
        for forbidden in [
            "## About the prospect",
            "## Context for this call",
            "## Coaching nudges",
            "FOUNDER:",
            "PROSPECT:",
        ] {
            assert!(
                !prompt.contains(forbidden),
                "classify prompt must not contain {forbidden}"
            );
        }
    }

    #[test]
    fn classify_system_prompt_has_anti_anchoring_line() {
        assert!(CLASSIFY_SYSTEM_PROMPT.contains("Do not assume the call is a discovery or sales call"));
        for slug in ["discovery", "sales", "fundraising", "other", "unclear", "not_a_call"] {
            assert!(
                CLASSIFY_SYSTEM_PROMPT.contains(&format!("\"{slug}\"")),
                "prompt missing slug {slug}"
            );
        }
    }

    /// The live decision table (Pass 3) — every reachable row. Callers feed
    /// route_live normalized verdicts, so the them-selling case arrives as
    /// `Other` (see the invariant test below for the raw-input path).
    #[test]
    fn live_routing_decision_table() {
        use CallTypeSlug::*;
        use Confidence::*;
        use LiveRoute::*;

        let rows: Vec<(Classification, LiveRoute)> = vec![
            // Curated at HIGH → swap to that coach.
            (c(Discovery, High, true), SwapCurated(CuratedKind::Discovery)),
            (c(Sales, High, true), SwapCurated(CuratedKind::Sales)),
            (c(Fundraising, High, true), SwapCurated(CuratedKind::Fundraising)),
            // Confident uncatalogued type → custom-match-then-generate.
            (c(Other, High, true), SwapGenerated),
            // Medium confidence NEVER swaps — not curated, not generated.
            (c(Discovery, Medium, true), Stay),
            (c(Sales, Medium, true), Stay),
            (c(Other, Medium, true), Stay),
            // Low / unclear / not-a-call → the observational floor holds.
            (c(Discovery, Low, true), Stay),
            (c(Unclear, High, true), Stay),
            (c(NotACall, High, true), Stay),
            (c(Sales, High, false), Stay),
        ];
        for (input, expected) in rows {
            assert_eq!(
                route_live(&input),
                expected,
                "live route mismatch for {:?}/{:?}/real={}",
                input.call_type,
                input.confidence,
                input.real_call
            );
        }
    }

    /// The live direction invariant (Pass 3): a them-selling call can NEVER
    /// auto-select the sales (or fundraising) coach, because the selector
    /// consumes normalize()d verdicts — the same coercion that protects the
    /// post-call rubric protects the live swap.
    #[test]
    fn live_them_selling_never_swaps_in_the_sales_coach() {
        let mut vendor = c(CallTypeSlug::Sales, Confidence::High, true);
        vendor.selling_party = Some(SellingParty::Them);
        let n = normalize(vendor);
        assert_eq!(
            route_live(&n),
            LiveRoute::SwapGenerated,
            "them-selling@high goes to custom-match/generation, never SwapCurated(Sales)"
        );

        let mut pitched = c(CallTypeSlug::Fundraising, Confidence::Medium, true);
        pitched.selling_party = Some(SellingParty::Them);
        assert_eq!(route_live(&normalize(pitched)), LiveRoute::Stay);
    }

    /// route_live may only swap curated when route_report would run that
    /// same curated rubric — exhaustive over the verdict space.
    #[test]
    fn route_live_curated_iff_route_report_curated() {
        use CallTypeSlug::*;
        use Confidence::*;
        for call_type in [Discovery, Sales, Fundraising, Other, Unclear, NotACall] {
            for confidence in [Low, Medium, High] {
                for real_call in [true, false] {
                    let input = c(call_type, confidence, real_call);
                    let live = route_live(&input);
                    let report = route_report(&input);
                    match (live, report) {
                        (LiveRoute::SwapCurated(lk), ReportRoute::Curated(rk)) => {
                            assert_eq!(lk, rk, "curated targets must agree");
                        }
                        (LiveRoute::SwapCurated(_), _) => {
                            panic!("live swapped curated where report would not: {input:?}");
                        }
                        (_, ReportRoute::Curated(_)) => {
                            panic!("report curated but live did not swap: {input:?}");
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// parse_classification is the ONE parse path (report, live selector,
    /// eval) — same fence tolerance, same strictness, same normalize.
    #[test]
    fn parse_classification_strips_fences_normalizes_and_rejects_junk() {
        let raw = r#"{"callType":"sales","callTypeLabel":"vendor pitch","sellingParty":"them","confidence":"high","realCall":true,"reasoning":"THEM sells."}"#;
        let parsed = parse_classification(raw).unwrap();
        assert_eq!(parsed.call_type, CallTypeSlug::Other, "normalize applied");
        assert!(!parsed.overridden);

        let fenced = format!("```json\n{raw}\n```");
        assert_eq!(parse_classification(&fenced).unwrap().call_type, CallTypeSlug::Other);

        assert!(parse_classification("not json at all").is_err());
        let unknown_slug = r#"{"callType":"therapy","callTypeLabel":"x","confidence":"high","realCall":true,"reasoning":""}"#;
        assert!(parse_classification(unknown_slug).is_err());
    }
}

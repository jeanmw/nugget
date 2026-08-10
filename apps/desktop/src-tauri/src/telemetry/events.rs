//! Telemetry event allow-list. Every variant has typed, non-string-content
//! attrs — there is no `String` field on any variant where transcript /
//! audit / nudge / prompt content could leak. Adding a new variant must
//! preserve that property.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionSource {
    Live,
    File,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioLayout {
    StereoMicSystem,
    Mono,
}

/// Why a live session captured only one channel. `audio_layout` alone says
/// capture degraded but never why, which is the difference between "the user
/// can fix this in System Settings" and "our helper failed".
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MonoReason {
    ScreenRecordingDenied,
    SystemAudioFailed,
    MicFailed,
}

impl From<crate::audio::MonoReason> for MonoReason {
    fn from(r: crate::audio::MonoReason) -> Self {
        match r {
            crate::audio::MonoReason::ScreenRecordingDenied => Self::ScreenRecordingDenied,
            crate::audio::MonoReason::SystemAudioFailed => Self::SystemAudioFailed,
            crate::audio::MonoReason::MicFailed => Self::MicFailed,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionModeKind {
    Discovery,
    Sales,
    Fundraising,
    General,
    Custom,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSurface {
    Transcribe,
    LiveCoach,
    Guidance,
    Audit,
    Ask,
    /// The post-call classification pass that routes report generation.
    Classify,
    /// The practice-session counterpart brain (one call per committed
    /// user turn).
    Practice,
}

// ── Report-routing mirrors ────────────────────────────────────────────
// Standalone copies of the audit::classify enums so this allow-list file
// stays dependency-free. Values must stay in lockstep with the backend
// Zod enums in services/backend/src/routes/telemetry.ts. Only these
// closed enums leave the device — never the classifier's free-text
// call_type_label or reasoning.

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassifiedCallType {
    Discovery,
    Sales,
    Fundraising,
    Other,
    Unclear,
    NotACall,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassifyConfidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportFrame {
    Typed,
    Structural,
    NotACall,
}

/// Which UI surface an ad-hoc ask was fired from. A product signal (are the
/// in-pill asks actually used vs the full window?), never any question text.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AskOrigin {
    /// The floating compact overlay, mid-call.
    Pill,
    /// The main window's Ask panel during a live call.
    Full,
    /// The main window's Ask panel on a completed session.
    Review,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStage {
    Check,
    Download,
    Install,
}

/// Why a session ended. Feeds resume-eligibility signals and lets us tune
/// auto-stop timing with real data instead of guessing.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// The user hit Stop (main window, app-wide bar, or the pill overlay).
    UserStop,
    /// The meeting-detector auto-stop banner fired and either the user
    /// confirmed or the 60s countdown ran out.
    AutoStop,
    /// The 4h hard-cap watchdog fired and the same auto-stop banner flow
    /// ran its course.
    Cap,
    /// Reserved for Task 8: a session found still "active" on relaunch
    /// with no live process behind it, closed out as orphaned.
    Orphan,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppLaunchedAttrs {
    pub first_launch: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionStartedAttrs {
    pub source: SessionSource,
    pub audio_layout: AudioLayout,
    pub platform_audio_fallback: bool,
    /// Why capture degraded, when it did. `None` on stereo sessions and on
    /// sessions that are mono by construction (practice, file replay).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mono_reason: Option<MonoReason>,
    /// Which coaching mode the session ran in. Lets every downstream
    /// metric be segmented by mode.
    pub mode_kind: SessionModeKind,
    /// The opaque custom-mode id (`cm_…`) when `mode_kind` is `Custom`;
    /// `None` for the built-in modes. This is a system-generated
    /// identifier, never the user-authored mode name or description, so
    /// the no-content invariant holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_mode_id: Option<String>,
    /// Spoken AI-roleplay session (Practice Mode). Additive so the
    /// retention/updater plumbing keyed on this event keeps working
    /// while the universe becomes segmentable. The full practice funnel
    /// rides the dedicated practice_session_* events.
    pub is_practice: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionEndedAttrs {
    pub duration_sec: u32,
    pub nudge_count: u32,
    /// GUIDANCE-CARD dismissals, not nudges — the key predates nudge
    /// dismissal and dashboards depend on it, so it keeps that meaning.
    /// Nudge dismissals ride `nudge_dismissed_count` below.
    pub dismissed_count: u32,
    /// Nudges the founder dismissed via the pill's per-item "×". `None`
    /// only when the counts query failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_dismissed_count: Option<u32>,
    /// Nudges the founder expanded for transcript context (first expand
    /// per nudge). `None` only when the counts query failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_expanded_count: Option<u32>,
    /// Coach suppression drops by reason (see `coach::counters`). `None`
    /// when no coach layer ran (uncoached practice) — distinguishing
    /// "coach quiet" from "coach gated" is the point of these.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_gate_dropped_nudges: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_gate_dropped_cards: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_debounce_dropped: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_dwell_dropped: Option<u32>,
    /// Items rejected by the gate's cross-surface content memory
    /// (near-verbatim repeat of a recently surfaced nudge/card).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_similar_dropped_nudges: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_similar_dropped_cards: Option<u32>,
    /// Founder-behavior nudges held while answering a direct question.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_answer_grace_dropped: Option<u32>,
    /// Probe nudges dropped at thread-settling maturation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_probe_settle_dropped: Option<u32>,
    /// Exclusion enforcement / evidence hygiene drops.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_exclusion_dropped: Option<u32>,
    /// Commit asks dropped because a next step was already secured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_secured_dropped: Option<u32>,
    /// Items masked during Demo/WindDown phases.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_phase_dropped: Option<u32>,
    /// Nudges dropped by the gate's anchor memory (moment already taken).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_anchor_dropped_nudges: Option<u32>,
    /// Guidance cards dropped by the gate's anchor memory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_anchor_dropped_cards: Option<u32>,
    /// Guidance cards dropped by the guidance loop's offer-time debounce.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_debounce_dropped_cards: Option<u32>,
    /// Guidance cards deferred to post-call advice by genre (Pass-2.3:
    /// `anticipate` cards in builtin modes). Distinct from the phase-mask
    /// count so the dominant defer reason is measurable on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coach_genre_dropped_cards: Option<u32>,
    pub completed: bool,
    /// Live stereo (mic + system) sessions only: `true` when the system-audio
    /// channel (the remote party) never carried audio while the founder's mic
    /// did — i.e. the other side was silently missing from the transcript.
    /// `None` for replay/mono sessions and for sessions with too little audio
    /// to judge. Content-free by construction (a single bool).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sys_channel_silent: Option<bool>,
    /// Share of forwarded frames (0–100) on which the system channel carried
    /// audio — a coarse capture-health proxy. `None` in the same cases as
    /// `sys_channel_silent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sys_active_pct: Option<u8>,
    /// Why the session ended — manual stop, auto-stop (meeting detector or
    /// cap watchdog), or (later) orphan cleanup on relaunch.
    pub end_reason: EndReason,
    /// Mirrors `SessionStartedAttrs::is_practice` so started/ended stay a
    /// joinable pair and completion-rate metrics can exclude practice.
    pub is_practice: bool,
    /// Which transcription provider ran the session. Absent on events from
    /// builds predating the Speechmatics migration (implicitly deepgram).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcription_provider: Option<TranscriptionProvider>,
    /// `true` when Speechmatics was configured but connect/token failed and
    /// the session fell back to Deepgram — the provider-outage signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sm_fallback: Option<bool>,
    /// Distinct remote diarizer speakers seen this session (Speechmatics
    /// channel_and_speaker; the system channel diarized into remotes). Count
    /// only — never labels or content. None on Deepgram.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_speaker_count: Option<u8>,
    /// macOS capture path (single-clock SCK+AEC3 vs the pre-existing path).
    /// None on non-macOS / non-live sessions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_path: Option<CapturePath>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionProvider {
    Deepgram,
    Speechmatics,
}

/// Which macOS audio capture path ran the session (Apple Silicon / macOS 15+
/// gets the single-clock SCK + AEC3 path; everything else the pre-existing
/// path). None on non-macOS and non-live sessions. Enum only — no content.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CapturePath {
    SyncedAec3,
    SyncedAec3HeadphoneBypass,
    Legacy,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditGeneratedAttrs {
    pub duration_ms: u32,
    /// Short identifier of the model used (e.g. `claude-sonnet-4-6`,
    /// `deepseek-v4`). Provider-side; never the prompt or response.
    pub model: String,
    pub success: bool,
    /// `false` for the automatic post-call audit, `true` when the user
    /// manually re-ran it via `regenerate_audit`. Lets us measure how
    /// often the first audit didn't land.
    pub regenerated: bool,
    /// What the post-call classification pass decided (Pass 2 report
    /// routing). All optional so pre-classification events and custom-mode
    /// sessions still validate; all closed enums/bools (no-content
    /// invariant — the free-text label/reasoning never leave the device).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classified_type: Option<ClassifiedCallType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<ClassifyConfidence>,
    /// The flex frame the report ran with; `None` for curated methodology
    /// audits and custom-mode reports.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<ReportFrame>,
    /// Whether classification-driven routing landed on the same report the
    /// live session mode would have produced — the mis-moded-call signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_live_mode: Option<bool>,
    /// True when the user forced the frame via "Generate {X} report
    /// instead".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_overridden: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderErrorAttrs {
    pub surface: ProviderSurface,
    /// A short snake_case error code we choose ourselves (e.g.
    /// `rate_limited`, `auth_failed`, `network_timeout`). Never an
    /// upstream error message — those can carry stack frames or
    /// account identifiers.
    pub code: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ModelUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    /// Subset of `prompt_tokens` that hit the provider's prompt cache.
    /// Useful as a COGS proxy: cached tokens are billed at ~10% of the
    /// uncached rate on Anthropic, free on DeepSeek's automatic context
    /// caching. Zero if the provider didn't report cache stats.
    pub cached_tokens: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelCallCompletedAttrs {
    pub surface: ProviderSurface,
    pub model: String,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cached_tokens: u32,
    pub latency_ms: u32,
    pub success: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsChangedAttrs {
    /// Snake_case key path of the toggle that changed (e.g.
    /// `coach.tick_seconds`, `privacy.share_anonymized_metrics`). The
    /// *value* is never sent — only `has_value` (whether it's now
    /// non-default / non-empty) for the few keys where that's
    /// meaningful.
    pub key: String,
    pub has_value: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomModeCompiledAttrs {
    pub success: bool,
    pub latency_ms: u32,
    /// How many reference URLs the user fed the compiler. A count only —
    /// never the URLs or their summarised content.
    pub source_count: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomModeSavedAttrs {
    /// `true` on first save of a brand-new mode, `false` on an edit to an
    /// existing one.
    pub created: bool,
    /// Total coach-rule count for the saved mode. A count only — never the
    /// rule text or the mode's labels.
    pub rule_count: u32,
    /// How many of those rules watch the counterpart seat (`0` for a pure
    /// performer-seat mode). Lets us see whether the seat-orientation
    /// capability is actually used, without carrying any mode content.
    pub counterpart_rule_count: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditExportedAttrs {
    /// Short slug of the export format we choose (`transcript_md`,
    /// `audit_md`, `audit_pdf`, …). Never the rendered content.
    pub format: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportSurfaceOpenedAttrs {
    /// Which collapsed surface was opened — `deeper_report` or
    /// `ask_history`. A fixed slug set we choose.
    pub surface: String,
    /// Audit mode slug for `deeper_report` (`discovery`, `sales`,
    /// `fundraising`, `custom`, `flex`). Empty for surfaces that have no
    /// mode. Never a label the user typed — a custom mode reports
    /// `custom`, not its name.
    pub mode: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportFailedAttrs {
    /// Same format slug set as `AuditExportedAttrs::format`.
    pub format: String,
    /// Short snake_case failure code we choose ourselves
    /// (`audit_missing`, `audit_parse_failed`, `pdf_render`, `fs_write`,
    /// `db`, `utf8`, `not_copyable`, `unknown`). Never an error message —
    /// those can carry paths or content.
    pub code: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FollowupEmailDraftedAttrs {
    /// The follow-up category the user picked — a fixed set we choose
    /// (e.g. `thank_you`, `send_materials`, `custom`). Never the email
    /// body or the user's free-text intent.
    pub kind: String,
    /// Whether the user supplied a free-text custom intent. The text
    /// itself is never sent — only that it was present.
    pub has_custom_intent: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateFailedAttrs {
    /// Which phase of the in-place update failed. A fixed enum we choose
    /// — never the underlying error message (it can carry file paths or
    /// upstream detail), preserving the no-content invariant.
    pub stage: UpdateStage,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionModeSwitchedAttrs {
    pub mode_kind: SessionModeKind,
    /// Opaque `cm_…` id when switching to a custom mode; never the name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_mode_id: Option<String>,
}

/// How the live selector chose the coach it swapped in (Pass 3).
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CoachSelectionKind {
    /// Curated built-in matched at high confidence.
    Curated,
    /// One of the user's saved custom modes matched strongly.
    ExistingCustom,
    /// No curated or saved match — coach compiled live from the verdict.
    Generated,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoachAutoSelectedAttrs {
    /// Always `general` (re-routing was evaluated and skipped — see
    /// docs/DECISIONS.md 2026-07-08; the field stays for a future revisit).
    pub from_mode: SessionModeKind,
    pub to_mode: SessionModeKind,
    pub selection: CoachSelectionKind,
    pub classified_type: ClassifiedCallType,
    /// Always `high` (the only swapping confidence); kept so a future
    /// threshold change would be visible in the data.
    pub confidence: ClassifyConfidence,
    /// Wall seconds from session start to the swap.
    pub elapsed_sec: u32,
    /// Classify calls spent before the verdict that swapped.
    pub classify_attempts: u32,
    /// Opaque `cm_…` id for `existing_custom`; never the mode name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_mode_id: Option<String>,
    /// Compile round-trip for `generated` selections only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_latency_ms: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalendarReminderShownAttrs {
    /// Configured lead time in seconds for this reminder. A number only —
    /// never the event title, time, or any calendar content.
    pub lead_seconds: u32,
}

/// Where a practice persona came from. Pass 1 ships archetypes only;
/// `user_authored` arrives with the Pass-2 persona compiler.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonaKind {
    Archetype,
    UserAuthored,
}

/// Practice A/B arm. Also used for the counterbalanced per-install
/// default the setup screen pre-selects.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArmKind {
    Coached,
    Uncoached,
}

#[derive(Debug, Clone, Serialize)]
pub struct PracticeSessionStartedAttrs {
    /// Which coaching mode the practice ran against.
    pub mode_kind: SessionModeKind,
    pub persona_kind: PersonaKind,
    /// Whether the live coach layer was spawned (the coached arm).
    pub coached: bool,
    /// The counterbalanced per-install arm the setup screen pre-selected.
    /// Compared against `coached` to measure self-selection (the user is
    /// free to override the default).
    pub default_arm: ArmKind,
    /// Whether the founder typed a "what are you rehearsing for?" scenario
    /// on the setup screen. A bool — never the scenario text.
    pub has_scenario: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PracticeSessionEndedAttrs {
    pub duration_sec: u32,
    /// Counterpart replies actually spoken (excludes [PASS] silences).
    pub counterpart_turns: u32,
    /// Turns the counterpart answered with deliberate silence.
    pub passes: u32,
    pub barge_ins: u32,
    /// Mic transcripts dropped as echo of our own TTS.
    pub echo_drops: u32,
    /// Synthesized characters — the TTS COGS proxy.
    pub tts_chars: u32,
    /// Commit→first-audio percentiles (the latency gate numbers).
    /// Absent when no counterpart reply produced audio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_latency_p50_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_latency_p95_ms: Option<u32>,
    // ── Deterministic behavioral vector (Pass 2; practice::prosody) ──
    // All optional (added after the event's inception; also absent when
    // the metrics pass failed). Counts/percentages only — no content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talk_ratio_founder_pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_question_ratio_pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_to_first_question_sec: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monologue_max_sec: Option<u32>,
    /// Filler tokens per 100 founder words, ×10 for one decimal of
    /// precision as an integer (24 = 2.4/100 words).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filler_per_100_words_x10: Option<u32>,
    /// Median founder reaction gap after a counterpart turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub founder_response_p50_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudges_fired: Option<u32>,
    // Per-family nudge-compliance aggregates (fired / evaluable /
    // complied). Absent when the family fired no nudges — uncoached
    // sessions carry none by construction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_openq_fired: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_openq_evaluable: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_openq_complied: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_monologue_fired: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_monologue_evaluable: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_monologue_complied: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_avoid_fired: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_avoid_evaluable: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nudge_avoid_complied: Option<u32>,
}

/// A user-authored practice persona was compiled from a description.
/// Success/latency only — never the description or the compiled prose.
#[derive(Debug, Clone, Serialize)]
pub struct PracticePersonaCompiledAttrs {
    pub success: bool,
    pub latency_ms: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct AskAskedAttrs {
    /// Which UI surface the ask came from.
    pub origin: AskOrigin,
    /// Whether the ask returned an answer. The COGS/token detail rides on
    /// the paired `ModelCallCompleted{surface: ask}`; this is the
    /// product-level counterpart (like `AuditGenerated`).
    pub success: bool,
}

/// Where a session resume was triggered from.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeSource {
    /// The user resumed from the post-call report screen.
    Report,
    /// The user resumed a session the orphan-recovery scan surfaced at
    /// launch (app was killed mid-call).
    Orphan,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionResumedAttrs {
    pub source: ResumeSource,
    /// Wall-clock gap between the prior session's end and this resume, in
    /// seconds. `0` if the prior `ended_at` was missing or unparsable
    /// (e.g. an orphan that never got a clean end timestamp).
    pub elapsed_since_end_sec: u32,
    /// The session's recorded duration before this resume extended it.
    pub prior_duration_sec: u32,
    /// How many previously-transcribed utterances were preloaded into the
    /// resumed session's buffer. A count only — never the transcript text.
    pub carried_utterances: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "attrs", rename_all = "snake_case")]
pub enum Event {
    AppLaunched(AppLaunchedAttrs),
    SessionStarted(SessionStartedAttrs),
    SessionEnded(SessionEndedAttrs),
    AuditGenerated(AuditGeneratedAttrs),
    /// The user asked an ad-hoc question about a session. Product-level
    /// counterpart to the paired `ModelCallCompleted{surface: ask}`.
    AskAsked(AskAskedAttrs),
    ProviderError(ProviderErrorAttrs),
    SettingsChanged(SettingsChangedAttrs),
    /// One per LLM call (live coach, guidance, audit, ask). Carries
    /// only token counts + latency + success — never prompt or
    /// completion text. Cached tokens are reported when the provider
    /// gives them; zero otherwise. The COGS signal we use to spot
    /// regressions in prompt-caching hit rate without hitting the
    /// provider dashboard.
    ModelCallCompleted(ModelCallCompletedAttrs),
    /// Sent once when the user disables `share_anonymized_metrics`.
    /// Bypasses the enabled-flag gate in TelemetryClient::emit so the
    /// backend learns about the opt-out.
    MetricsOptOut {},
    /// A custom-mode rulebook was compiled from a description (the
    /// preview step). Fires on both success and failure.
    CustomModeCompiled(CustomModeCompiledAttrs),
    /// A custom mode was persisted — new or an edit (`created`).
    CustomModeSaved(CustomModeSavedAttrs),
    /// A share link was minted for a custom mode.
    CustomModeShared {},
    /// A shared custom mode was subscribed to via a share link.
    CustomModeImported {},
    /// The user finished the first-launch onboarding flow. Note: on a
    /// fresh install the telemetry client is a stub until the next
    /// launch (install_id is minted at activation), so completions that
    /// happen in the very first session before any relaunch aren't
    /// counted; the common permissions-relaunch path is.
    OnboardingCompleted {},
    /// A collapsed post-call surface was opened: the digest-first report's
    /// "Deeper report" section, or the ask bar's history. The digest is a
    /// bet that most readers never need the full report — this is how we
    /// find out whether that's true, and for which modes.
    ReportSurfaceOpened(ReportSurfaceOpenedAttrs),
    /// A post-call artifact was exported to a file or copied to the
    /// clipboard. `format` is a short slug, never the content.
    AuditExported(AuditExportedAttrs),
    /// An export attempt failed. Counterpart of `AuditExported` so the
    /// dashboard can see failure rate per format; `code` is a short
    /// failure class we choose, never the error text.
    ExportFailed(ExportFailedAttrs),
    /// The user generated a follow-up email draft for a session.
    FollowupEmailDrafted(FollowupEmailDraftedAttrs),
    /// The user accepted an offered update — clicked "restart to apply"
    /// for the in-place updater (or the browser-redirect fallback link).
    /// Measures update-adoption lag.
    UpdateAccepted {},
    /// The in-place updater finished downloading a new build in the
    /// background; it's staged and ready to install on the next restart.
    UpdateDownloaded {},
    /// An update was installed successfully (emitted just before the
    /// relaunch hands the process over to the new build).
    UpdateInstalled {},
    /// An in-place update attempt failed at `stage` (check / download /
    /// install). The frontend falls back to browser-redirect.
    UpdateFailed(UpdateFailedAttrs),
    /// The coaching mode was changed mid-session.
    SessionModeSwitched(SessionModeSwitchedAttrs),
    /// The live selector (Pass 3, flag-gated) silently swapped a
    /// General-mode session to a detected coach. Per-attempt COGS rides on
    /// the paired `ModelCallCompleted{surface: classify}` emissions.
    CoachAutoSelected(CoachAutoSelectedAttrs),
    /// The user connected Google Calendar (opt-in integration). Fired on
    /// the not-connected → connected transition.
    GoogleCalendarConnected {},
    /// The user disconnected Google Calendar (or the token was revoked
    /// upstream and the desktop self-healed to disconnected).
    GoogleCalendarDisconnected {},
    /// A pre-meeting reminder notification was shown for an upcoming
    /// calendar event. Carries only the configured lead time — never the
    /// event title, time, or any calendar content.
    CalendarReminderShown(CalendarReminderShownAttrs),
    /// The user dismissed the "connect Google Calendar" banner without
    /// connecting. `permanent` distinguishes "Don't show again" (true) from
    /// the ✕ snooze (false). No content.
    CalendarConnectPromptDismissed {
        permanent: bool,
    },
    /// The user hit "Start now" on an event in the Upcoming list. No content.
    UpcomingCallStarted {},
    /// A session was resumed — from the post-call report screen or from
    /// orphan recovery at launch. Lets the dashboard see resume usage and
    /// how much prior transcript typically carries over.
    SessionResumed(SessionResumedAttrs),
    /// A practice (spoken AI roleplay) session started. Counts/enums
    /// only; the persona is identified by kind, never by its label or
    /// prompt. Pairs with `SessionStarted{is_practice: true}`.
    PracticeSessionStarted(PracticeSessionStartedAttrs),
    /// A practice session ended — the practice engine's behavioral
    /// counters + latency percentiles. Numbers only.
    PracticeSessionEnded(PracticeSessionEndedAttrs),
    /// A practice persona was compiled from a user description (the
    /// preview step). Fires on both success and failure.
    PracticePersonaCompiled(PracticePersonaCompiledAttrs),
    /// A user-authored practice persona was persisted.
    PracticePersonaSaved {},
    /// Pre-call notes were saved — against an upcoming calendar event or in
    /// the start-a-session picker. Counts/bools only, never the note text.
    PreCallNotesSaved(PreCallNotesSavedAttrs),
    /// A session started with a "previous calls with this company" block in
    /// its coach prompts. Carries only how many prior calls contributed.
    CrossCallContextInjected {
        prior_calls: u32,
    },
    /// The founder filled in (or skipped) the About-you onboarding step.
    /// Length only — the profile text itself never leaves the device.
    OnboardingFounderContextSaved {
        chars: u32,
        has_name: bool,
    },
    /// A link was attached as call context, reported once the background
    /// fetch + extraction settled. Outcome enum only — never the URL, its
    /// host, or any page text.
    ContextUrlAttached {
        outcome: UrlIngestOutcome,
    },
    /// A call was started from a saved plan (the picker's open-plans list).
    /// Mirrors `upcoming_call_started`: presence is the whole signal.
    PlanCallStarted {},
    /// The cross-call Patterns page was opened. Counts only — never a rule
    /// name, finding, or quote.
    TrendsViewed(TrendsViewedAttrs),
    /// The founder opened the custom-mode builder from the Practice setup
    /// screen. No attrs: the click itself is the whole signal.
    PracticeCreateModeClicked,
    /// Cross-call memory was switched off for one upcoming call, or switched
    /// back on. Event id and domain are deliberately absent.
    CounterpartAssociationChanged {
        disabled: bool,
    },
    /// The founder pulled a brief off their own site in Settings. Length and
    /// outcome only, never the text or the host.
    FounderWebsiteContextFetched {
        chars: u32,
        ok: bool,
    },
    /// The include-in-calls toggle was flipped.
    FounderWebsiteContextToggled {
        enabled: bool,
    },
}

/// How fetching + extracting an attached link turned out.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UrlIngestOutcome {
    /// An extraction was stored against the attachment.
    Extracted,
    /// The page carried nothing usable (JS shell, cookie wall, empty
    /// extraction) — the session falls back to the bare URL.
    NoContent,
    /// Fetch or extraction errored.
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrendsViewedAttrs {
    /// `false` when the cached report was served — the cost signal, since a
    /// generation is up to three model calls and a cache hit is none.
    pub generated: bool,
    /// Generation round-trip. `None` on a cache hit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
    /// Completed non-practice calls the report drew on.
    pub total_calls: u32,
    /// Habit findings across every mode on the page. `0` with a non-zero
    /// `total_calls` is the "opened it, saw nothing" case.
    pub findings: u32,
    /// Best-moment rows across every mode on the page.
    pub moments: u32,
}

/// Where pre-call notes were entered.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreCallNotesSource {
    /// The "Add notes" affordance on an upcoming calendar event.
    Upcoming,
    /// The start-a-session mode picker's context field.
    StartFlow,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreCallNotesSavedAttrs {
    pub source: PreCallNotesSource,
    /// Length of the note text; `0` means the note was cleared.
    pub chars: u32,
    /// Whether a company key was attached (typed or calendar-derived).
    pub has_company: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json_of<T: Serialize>(v: &T) -> serde_json::Value {
        serde_json::to_value(v).unwrap()
    }

    #[test]
    fn practice_persona_events_serialise() {
        let v = json_of(&Event::PracticePersonaCompiled(PracticePersonaCompiledAttrs {
            success: true,
            latency_ms: 4321,
        }));
        assert_eq!(v["type"], "practice_persona_compiled");
        assert_eq!(v["attrs"]["success"], true);
        assert_eq!(v["attrs"]["latency_ms"], 4321);

        let v = json_of(&Event::PracticePersonaSaved {});
        assert_eq!(v["type"], "practice_persona_saved");
    }

    #[test]
    fn precall_and_crosscall_events_serialise() {
        let v = json_of(&Event::PreCallNotesSaved(PreCallNotesSavedAttrs {
            source: PreCallNotesSource::Upcoming,
            chars: 120,
            has_company: true,
        }));
        assert_eq!(v["type"], "pre_call_notes_saved");
        assert_eq!(v["attrs"]["source"], "upcoming");
        assert_eq!(v["attrs"]["chars"], 120);
        assert_eq!(v["attrs"]["has_company"], true);

        let v = json_of(&Event::CrossCallContextInjected { prior_calls: 2 });
        assert_eq!(v["type"], "cross_call_context_injected");
        assert_eq!(v["attrs"]["prior_calls"], 2);

        let v = json_of(&Event::OnboardingFounderContextSaved {
            chars: 300,
            has_name: true,
        });
        assert_eq!(v["type"], "onboarding_founder_context_saved");
        assert_eq!(v["attrs"]["chars"], 300);
        assert_eq!(v["attrs"]["has_name"], true);
    }

    #[test]
    fn context_url_plan_and_trends_events_serialise() {
        let v = json_of(&Event::ContextUrlAttached {
            outcome: UrlIngestOutcome::NoContent,
        });
        assert_eq!(v["type"], "context_url_attached");
        assert_eq!(v["attrs"]["outcome"], "no_content");

        let v = json_of(&Event::PlanCallStarted {});
        assert_eq!(v["type"], "plan_call_started");

        let v = json_of(&Event::TrendsViewed(TrendsViewedAttrs {
            generated: true,
            duration_ms: Some(4200),
            total_calls: 11,
            findings: 3,
            moments: 2,
        }));
        assert_eq!(v["type"], "trends_viewed");
        assert_eq!(v["attrs"]["generated"], true);
        assert_eq!(v["attrs"]["duration_ms"], 4200);
        assert_eq!(v["attrs"]["total_calls"], 11);
        assert_eq!(v["attrs"]["findings"], 3);
        assert_eq!(v["attrs"]["moments"], 2);

        let v = json_of(&Event::TrendsViewed(TrendsViewedAttrs {
            generated: false,
            duration_ms: None,
            total_calls: 11,
            findings: 3,
            moments: 2,
        }));
        assert!(v["attrs"].get("duration_ms").is_none());
    }

    #[test]
    fn practice_create_mode_clicked_serialises_with_no_attrs_key() {
        // A bare unit variant under adjacently-tagged serde omits `content`
        // entirely, so the wire shape has no "attrs" key at all, and the
        // backend Zod entry for this event must mark attrs optional.
        let v = json_of(&Event::PracticeCreateModeClicked);
        assert_eq!(v["type"], "practice_create_mode_clicked");
        assert!(v.get("attrs").is_none());
    }

    #[test]
    fn counterpart_association_changed_serialises() {
        let v = json_of(&Event::CounterpartAssociationChanged { disabled: true });
        assert_eq!(v["type"], "counterpart_association_changed");
        assert_eq!(v["attrs"]["disabled"], true);
    }

    #[test]
    fn founder_website_context_events_serialise() {
        let v = json_of(&Event::FounderWebsiteContextFetched { chars: 480, ok: true });
        assert_eq!(v["type"], "founder_website_context_fetched");
        assert_eq!(v["attrs"]["chars"], 480);
        assert_eq!(v["attrs"]["ok"], true);

        let v = json_of(&Event::FounderWebsiteContextToggled { enabled: false });
        assert_eq!(v["type"], "founder_website_context_toggled");
        assert_eq!(v["attrs"]["enabled"], false);
    }

    #[test]
    fn coach_auto_selected_serialises_with_typed_attrs() {
        let v = json_of(&Event::CoachAutoSelected(CoachAutoSelectedAttrs {
            from_mode: SessionModeKind::General,
            to_mode: SessionModeKind::Discovery,
            selection: CoachSelectionKind::Curated,
            classified_type: ClassifiedCallType::Discovery,
            confidence: ClassifyConfidence::High,
            elapsed_sec: 143,
            classify_attempts: 2,
            custom_mode_id: None,
            generation_latency_ms: None,
        }));
        assert_eq!(v["type"], "coach_auto_selected");
        assert_eq!(v["attrs"]["from_mode"], "general");
        assert_eq!(v["attrs"]["to_mode"], "discovery");
        assert_eq!(v["attrs"]["selection"], "curated");
        assert_eq!(v["attrs"]["classified_type"], "discovery");
        assert_eq!(v["attrs"]["confidence"], "high");
        assert_eq!(v["attrs"]["elapsed_sec"], 143);
        assert_eq!(v["attrs"]["classify_attempts"], 2);
        // Optional fields are omitted, not null — matches the Zod mirror.
        assert!(v["attrs"].get("custom_mode_id").is_none());
        assert!(v["attrs"].get("generation_latency_ms").is_none());

        let v = json_of(&Event::CoachAutoSelected(CoachAutoSelectedAttrs {
            from_mode: SessionModeKind::General,
            to_mode: SessionModeKind::Custom,
            selection: CoachSelectionKind::ExistingCustom,
            classified_type: ClassifiedCallType::Other,
            confidence: ClassifyConfidence::High,
            elapsed_sec: 300,
            classify_attempts: 4,
            custom_mode_id: Some("cm_abc".into()),
            generation_latency_ms: None,
        }));
        assert_eq!(v["attrs"]["selection"], "existing_custom");
        assert_eq!(v["attrs"]["custom_mode_id"], "cm_abc");
    }

    #[test]
    fn google_calendar_events_serialise_with_typed_attrs() {
        let v = json_of(&Event::GoogleCalendarConnected {});
        assert_eq!(v["type"], "google_calendar_connected");
        assert_eq!(v["attrs"], serde_json::json!({}));

        let v = json_of(&Event::GoogleCalendarDisconnected {});
        assert_eq!(v["type"], "google_calendar_disconnected");

        let v = json_of(&Event::CalendarReminderShown(CalendarReminderShownAttrs {
            lead_seconds: 120,
        }));
        assert_eq!(v["type"], "calendar_reminder_shown");
        assert_eq!(v["attrs"]["lead_seconds"], 120);

        let v = json_of(&Event::CalendarConnectPromptDismissed { permanent: true });
        assert_eq!(v["type"], "calendar_connect_prompt_dismissed");
        assert_eq!(v["attrs"]["permanent"], true);

        let v = json_of(&Event::UpcomingCallStarted {});
        assert_eq!(v["type"], "upcoming_call_started");
    }

    #[test]
    fn session_started_serialises_with_typed_attrs() {
        let ev = Event::SessionStarted(SessionStartedAttrs {
            source: SessionSource::Live,
            audio_layout: AudioLayout::StereoMicSystem,
            platform_audio_fallback: false,
            mono_reason: None,
            mode_kind: SessionModeKind::Discovery,
            custom_mode_id: None,
            is_practice: false,
        });
        let v = json_of(&ev);
        assert_eq!(v["type"], "session_started");
        assert_eq!(v["attrs"]["source"], "live");
        assert_eq!(v["attrs"]["audio_layout"], "stereo_mic_system");
        assert_eq!(v["attrs"]["platform_audio_fallback"], false);
        assert_eq!(v["attrs"]["mode_kind"], "discovery");
        assert_eq!(v["attrs"]["is_practice"], false);
        // Built-in modes omit the custom id entirely.
        assert!(v["attrs"].get("custom_mode_id").is_none());
    }

    #[test]
    fn session_started_custom_mode_carries_opaque_id() {
        let ev = Event::SessionStarted(SessionStartedAttrs {
            source: SessionSource::Live,
            audio_layout: AudioLayout::Mono,
            platform_audio_fallback: true,
            mono_reason: Some(MonoReason::ScreenRecordingDenied),
            mode_kind: SessionModeKind::Custom,
            custom_mode_id: Some("cm_abc123".into()),
            is_practice: false,
        });
        let v = json_of(&ev);
        assert_eq!(v["attrs"]["mode_kind"], "custom");
        assert_eq!(v["attrs"]["custom_mode_id"], "cm_abc123");
    }

    #[test]
    fn practice_events_serialise_with_typed_attrs() {
        let v = json_of(&Event::PracticeSessionStarted(PracticeSessionStartedAttrs {
            mode_kind: SessionModeKind::Fundraising,
            persona_kind: PersonaKind::Archetype,
            coached: true,
            default_arm: ArmKind::Uncoached,
            has_scenario: true,
        }));
        assert_eq!(v["type"], "practice_session_started");
        assert_eq!(v["attrs"]["mode_kind"], "fundraising");
        assert_eq!(v["attrs"]["persona_kind"], "archetype");
        assert_eq!(v["attrs"]["coached"], true);
        assert_eq!(v["attrs"]["default_arm"], "uncoached");
        assert_eq!(v["attrs"]["has_scenario"], true);

        let v = json_of(&Event::PracticeSessionEnded(PracticeSessionEndedAttrs {
            duration_sec: 600,
            counterpart_turns: 14,
            passes: 5,
            barge_ins: 2,
            echo_drops: 7,
            tts_chars: 2_400,
            response_latency_p50_ms: Some(950),
            response_latency_p95_ms: Some(1_400),
            talk_ratio_founder_pct: Some(62),
            question_count: Some(9),
            open_question_ratio_pct: Some(67),
            time_to_first_question_sec: Some(41),
            monologue_max_sec: Some(85),
            filler_per_100_words_x10: Some(24),
            founder_response_p50_ms: Some(800),
            nudges_fired: Some(4),
            nudge_openq_fired: Some(3),
            nudge_openq_evaluable: Some(3),
            nudge_openq_complied: Some(2),
            nudge_monologue_fired: None,
            nudge_monologue_evaluable: None,
            nudge_monologue_complied: None,
            nudge_avoid_fired: None,
            nudge_avoid_evaluable: None,
            nudge_avoid_complied: None,
        }));
        assert_eq!(v["type"], "practice_session_ended");
        assert_eq!(v["attrs"]["counterpart_turns"], 14);
        assert_eq!(v["attrs"]["passes"], 5);
        assert_eq!(v["attrs"]["response_latency_p50_ms"], 950);

        // A session where the counterpart never spoke and metrics never
        // computed omits every optional — matches the Zod mirror.
        let v = json_of(&Event::PracticeSessionEnded(PracticeSessionEndedAttrs {
            duration_sec: 30,
            counterpart_turns: 0,
            passes: 0,
            barge_ins: 0,
            echo_drops: 0,
            tts_chars: 0,
            response_latency_p50_ms: None,
            response_latency_p95_ms: None,
            talk_ratio_founder_pct: None,
            question_count: None,
            open_question_ratio_pct: None,
            time_to_first_question_sec: None,
            monologue_max_sec: None,
            filler_per_100_words_x10: None,
            founder_response_p50_ms: None,
            nudges_fired: None,
            nudge_openq_fired: None,
            nudge_openq_evaluable: None,
            nudge_openq_complied: None,
            nudge_monologue_fired: None,
            nudge_monologue_evaluable: None,
            nudge_monologue_complied: None,
            nudge_avoid_fired: None,
            nudge_avoid_evaluable: None,
            nudge_avoid_complied: None,
        }));
        assert!(v["attrs"].get("response_latency_p50_ms").is_none());
        assert!(v["attrs"].get("nudge_openq_fired").is_none());
    }

    #[test]
    fn custom_mode_events_serialise() {
        let v = json_of(&Event::CustomModeCompiled(CustomModeCompiledAttrs {
            success: true,
            latency_ms: 1234,
            source_count: 2,
        }));
        assert_eq!(v["type"], "custom_mode_compiled");
        assert_eq!(v["attrs"]["success"], true);
        assert_eq!(v["attrs"]["source_count"], 2);

        let v = json_of(&Event::CustomModeSaved(CustomModeSavedAttrs {
            created: true,
            rule_count: 7,
            counterpart_rule_count: 2,
        }));
        assert_eq!(v["type"], "custom_mode_saved");
        assert_eq!(v["attrs"]["created"], true);
        assert_eq!(v["attrs"]["rule_count"], 7);
        assert_eq!(v["attrs"]["counterpart_rule_count"], 2);

        let v = json_of(&Event::CustomModeShared {});
        assert_eq!(v["type"], "custom_mode_shared");
        assert_eq!(v["attrs"], serde_json::json!({}));

        let v = json_of(&Event::CustomModeImported {});
        assert_eq!(v["type"], "custom_mode_imported");

        let v = json_of(&Event::OnboardingCompleted {});
        assert_eq!(v["type"], "onboarding_completed");

        let v = json_of(&Event::AuditExported(AuditExportedAttrs {
            format: "audit_md".into(),
        }));
        assert_eq!(v["type"], "audit_exported");
        assert_eq!(v["attrs"]["format"], "audit_md");
    }

    #[test]
    fn export_failed_uses_short_codes() {
        let ev = Event::ExportFailed(ExportFailedAttrs {
            format: "audit_pdf".into(),
            code: "audit_parse_failed".into(),
        });
        let v = json_of(&ev);
        assert_eq!(v["type"], "export_failed");
        assert_eq!(v["attrs"]["format"], "audit_pdf");
        assert_eq!(v["attrs"]["code"], "audit_parse_failed");
    }

    #[test]
    fn update_events_serialise() {
        let v = json_of(&Event::UpdateDownloaded {});
        assert_eq!(v["type"], "update_downloaded");
        assert_eq!(v["attrs"], serde_json::json!({}));

        let v = json_of(&Event::UpdateInstalled {});
        assert_eq!(v["type"], "update_installed");

        let v = json_of(&Event::UpdateFailed(UpdateFailedAttrs {
            stage: UpdateStage::Download,
        }));
        assert_eq!(v["type"], "update_failed");
        assert_eq!(v["attrs"]["stage"], "download");
    }

    #[test]
    fn metrics_opt_out_carries_empty_attrs() {
        let v = json_of(&Event::MetricsOptOut {});
        assert_eq!(v["type"], "metrics_opt_out");
        // Empty struct variant serialises to `attrs: {}` so the wire
        // shape is uniform with the rest of the enum and the backend
        // Zod schema can require attrs unconditionally.
        assert_eq!(v["attrs"], serde_json::json!({}));
    }

    #[test]
    fn provider_error_uses_short_codes() {
        let ev = Event::ProviderError(ProviderErrorAttrs {
            surface: ProviderSurface::Transcribe,
            code: "rate_limited".into(),
        });
        let v = json_of(&ev);
        assert_eq!(v["attrs"]["surface"], "transcribe");
        assert_eq!(v["attrs"]["code"], "rate_limited");
    }

    #[test]
    fn session_ended_omits_audio_health_when_absent() {
        let v = json_of(&Event::SessionEnded(SessionEndedAttrs {
            duration_sec: 600,
            nudge_count: 4,
            dismissed_count: 1,
            nudge_dismissed_count: None,
            nudge_expanded_count: None,
            coach_gate_dropped_nudges: None,
            coach_gate_dropped_cards: None,
            coach_debounce_dropped: None,
            coach_dwell_dropped: None,
            coach_similar_dropped_nudges: None,
            coach_similar_dropped_cards: None,
            coach_answer_grace_dropped: None,
            coach_probe_settle_dropped: None,
            coach_exclusion_dropped: None,
            coach_secured_dropped: None,
            coach_phase_dropped: None,
            coach_anchor_dropped_nudges: None,
            coach_anchor_dropped_cards: None,
            coach_debounce_dropped_cards: None,
            coach_genre_dropped_cards: None,
            completed: true,
            sys_channel_silent: None,
            sys_active_pct: None,
            end_reason: EndReason::UserStop,
            is_practice: false,
            transcription_provider: None,
            sm_fallback: None,
            remote_speaker_count: None,
            capture_path: None,
        }));
        assert_eq!(v["type"], "session_ended");
        assert!(v["attrs"].get("sys_channel_silent").is_none());
        assert!(v["attrs"].get("sys_active_pct").is_none());
        assert!(v["attrs"].get("nudge_dismissed_count").is_none());
        assert!(v["attrs"].get("coach_gate_dropped_nudges").is_none());
        assert_eq!(v["attrs"]["end_reason"], "user_stop");
        assert_eq!(v["attrs"]["is_practice"], false);
    }

    #[test]
    fn session_ended_carries_silent_system_channel() {
        let v = json_of(&Event::SessionEnded(SessionEndedAttrs {
            duration_sec: 1347,
            nudge_count: 0,
            dismissed_count: 0,
            nudge_dismissed_count: None,
            nudge_expanded_count: None,
            coach_gate_dropped_nudges: None,
            coach_gate_dropped_cards: None,
            coach_debounce_dropped: None,
            coach_dwell_dropped: None,
            coach_similar_dropped_nudges: None,
            coach_similar_dropped_cards: None,
            coach_answer_grace_dropped: None,
            coach_probe_settle_dropped: None,
            coach_exclusion_dropped: None,
            coach_secured_dropped: None,
            coach_phase_dropped: None,
            coach_anchor_dropped_nudges: None,
            coach_anchor_dropped_cards: None,
            coach_debounce_dropped_cards: None,
            coach_genre_dropped_cards: None,
            completed: true,
            sys_channel_silent: Some(true),
            sys_active_pct: Some(0),
            end_reason: EndReason::AutoStop,
            is_practice: false,
            transcription_provider: None,
            sm_fallback: None,
            remote_speaker_count: None,
            capture_path: None,
        }));
        assert_eq!(v["attrs"]["sys_channel_silent"], true);
        assert_eq!(v["attrs"]["sys_active_pct"], 0);
        assert_eq!(v["attrs"]["end_reason"], "auto_stop");
    }

    /// The Phase-0 nudge-measurement counts serialize flat and numeric —
    /// counts only, per the no-content telemetry rule.
    #[test]
    fn session_ended_carries_interaction_and_drop_counts() {
        let v = json_of(&Event::SessionEnded(SessionEndedAttrs {
            duration_sec: 600,
            nudge_count: 7,
            dismissed_count: 1,
            nudge_dismissed_count: Some(2),
            nudge_expanded_count: Some(3),
            coach_gate_dropped_nudges: Some(4),
            coach_gate_dropped_cards: Some(5),
            coach_debounce_dropped: Some(6),
            coach_dwell_dropped: Some(0),
            coach_similar_dropped_nudges: Some(2),
            coach_similar_dropped_cards: Some(1),
            coach_answer_grace_dropped: Some(3),
            coach_probe_settle_dropped: Some(4),
            coach_exclusion_dropped: Some(5),
            coach_secured_dropped: Some(6),
            coach_phase_dropped: Some(7),
            coach_anchor_dropped_nudges: Some(8),
            coach_anchor_dropped_cards: Some(9),
            coach_debounce_dropped_cards: Some(10),
            coach_genre_dropped_cards: Some(11),
            completed: true,
            sys_channel_silent: None,
            sys_active_pct: None,
            end_reason: EndReason::UserStop,
            is_practice: false,
            transcription_provider: None,
            sm_fallback: None,
            remote_speaker_count: None,
            capture_path: None,
        }));
        assert_eq!(v["attrs"]["dismissed_count"], 1);
        assert_eq!(v["attrs"]["nudge_dismissed_count"], 2);
        assert_eq!(v["attrs"]["nudge_expanded_count"], 3);
        assert_eq!(v["attrs"]["coach_gate_dropped_nudges"], 4);
        assert_eq!(v["attrs"]["coach_gate_dropped_cards"], 5);
        assert_eq!(v["attrs"]["coach_debounce_dropped"], 6);
        assert_eq!(v["attrs"]["coach_dwell_dropped"], 0);
        assert_eq!(v["attrs"]["coach_similar_dropped_nudges"], 2);
        assert_eq!(v["attrs"]["coach_similar_dropped_cards"], 1);
        assert_eq!(v["attrs"]["coach_answer_grace_dropped"], 3);
        assert_eq!(v["attrs"]["coach_probe_settle_dropped"], 4);
        assert_eq!(v["attrs"]["coach_exclusion_dropped"], 5);
        assert_eq!(v["attrs"]["coach_secured_dropped"], 6);
        assert_eq!(v["attrs"]["coach_phase_dropped"], 7);
        assert_eq!(v["attrs"]["coach_anchor_dropped_nudges"], 8);
        assert_eq!(v["attrs"]["coach_anchor_dropped_cards"], 9);
        assert_eq!(v["attrs"]["coach_debounce_dropped_cards"], 10);
        assert_eq!(v["attrs"]["coach_genre_dropped_cards"], 11);
    }

    #[test]
    fn session_ended_end_reason_covers_all_variants() {
        for (reason, expected) in [
            (EndReason::UserStop, "user_stop"),
            (EndReason::AutoStop, "auto_stop"),
            (EndReason::Cap, "cap"),
            (EndReason::Orphan, "orphan"),
        ] {
            let v = json_of(&Event::SessionEnded(SessionEndedAttrs {
                duration_sec: 1,
                nudge_count: 0,
                dismissed_count: 0,
                nudge_dismissed_count: None,
                nudge_expanded_count: None,
                coach_gate_dropped_nudges: None,
                coach_gate_dropped_cards: None,
                coach_debounce_dropped: None,
                coach_dwell_dropped: None,
                coach_similar_dropped_nudges: None,
                coach_similar_dropped_cards: None,
                coach_answer_grace_dropped: None,
                coach_probe_settle_dropped: None,
                coach_exclusion_dropped: None,
                coach_secured_dropped: None,
                coach_phase_dropped: None,
                coach_anchor_dropped_nudges: None,
                coach_anchor_dropped_cards: None,
                coach_debounce_dropped_cards: None,
            coach_genre_dropped_cards: None,
                completed: true,
                sys_channel_silent: None,
                sys_active_pct: None,
                end_reason: reason,
                is_practice: false,
                transcription_provider: None,
                sm_fallback: None,
                remote_speaker_count: None,
                capture_path: None,
            }));
            assert_eq!(v["attrs"]["end_reason"], expected);
        }
    }

    #[test]
    fn session_resumed_serialises_with_typed_attrs() {
        let v = json_of(&Event::SessionResumed(SessionResumedAttrs {
            source: ResumeSource::Report,
            elapsed_since_end_sec: 42,
            prior_duration_sec: 600,
            carried_utterances: 87,
        }));
        assert_eq!(v["type"], "session_resumed");
        assert_eq!(v["attrs"]["source"], "report");
        assert_eq!(v["attrs"]["elapsed_since_end_sec"], 42);
        assert_eq!(v["attrs"]["prior_duration_sec"], 600);
        assert_eq!(v["attrs"]["carried_utterances"], 87);

        let v = json_of(&Event::SessionResumed(SessionResumedAttrs {
            source: ResumeSource::Orphan,
            elapsed_since_end_sec: 0,
            prior_duration_sec: 120,
            carried_utterances: 0,
        }));
        assert_eq!(v["attrs"]["source"], "orphan");
    }

    #[test]
    fn audit_generated_records_model_string() {
        let ev = Event::AuditGenerated(AuditGeneratedAttrs {
            duration_ms: 4321,
            model: "deepseek-v4".into(),
            success: true,
            regenerated: false,
            classified_type: None,
            confidence: None,
            frame: None,
            matched_live_mode: None,
            mode_overridden: None,
        });
        let v = json_of(&ev);
        assert_eq!(v["attrs"]["duration_ms"], 4321);
        // Optional routing attrs are omitted entirely when absent, so
        // pre-classification payloads keep their old shape on the wire.
        assert!(v["attrs"].get("classified_type").is_none());
        assert!(v["attrs"].get("frame").is_none());

        let ev = Event::AuditGenerated(AuditGeneratedAttrs {
            duration_ms: 1,
            model: "claude-haiku-4-5".into(),
            success: true,
            regenerated: false,
            classified_type: Some(ClassifiedCallType::NotACall),
            confidence: Some(ClassifyConfidence::High),
            frame: Some(ReportFrame::NotACall),
            matched_live_mode: Some(false),
            mode_overridden: Some(false),
        });
        let v = json_of(&ev);
        // Casing must match the backend Zod enums exactly.
        assert_eq!(v["attrs"]["classified_type"], "not_a_call");
        assert_eq!(v["attrs"]["confidence"], "high");
        assert_eq!(v["attrs"]["frame"], "not_a_call");
        assert_eq!(v["attrs"]["model"], "claude-haiku-4-5");
        assert_eq!(v["attrs"]["regenerated"], false);
    }
}

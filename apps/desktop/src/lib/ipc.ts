import { invoke } from "@tauri-apps/api/core";
import type {
  AttachmentRow,
  Audit,
  CompiledMode,
  CompiledPersona,
  CustomMode,
  CustomModeShareInfo,
  IngestedUrl,
  NudgeRow,
  PlannedSessionSummary,
  PracticePersona,
  Session,
  SessionAskRow,
  SessionDetail,
  SessionId,
  SessionMode,
  SessionModeWire,
  SessionSummary,
  SharedModePreview,
} from "./types";
import { sessionModeFromWire, sessionModeToWire } from "./types";

export async function startSession(params: {
  title?: string;
}): Promise<Session> {
  return invoke<Session>("start_session", { params });
}

export async function stopSession(id: SessionId): Promise<Session> {
  return invoke<Session>("stop_session", { id });
}

/** Reopen a recently-ended (or orphaned) session and resume recording into it
 *  as the SAME session — one continuous transcript/timeline. `fromOrphan`
 *  signals a crash/quit-recovery resume (a session still marked `recording`),
 *  which bypasses the 15-minute post-end window. */
export async function resumeLiveSession(
  sessionId: SessionId,
  fromOrphan: boolean,
): Promise<void> {
  await invoke("resume_live_session", { sessionId, fromOrphan });
}

/** A `sessions` row still `status = 'recording'` with no live process
 *  behind it — the app was killed mid-call. Surfaced once at startup so
 *  the user can resume or close it out. */
export interface OrphanSession {
  session_id: string;
  title: string;
  started_at: string;
  /** Practice orphans can only be closed out — resume is structurally
   *  impossible (no counterpart engine on the resume path). */
  is_practice: boolean;
}

export async function listOrphanSessions(): Promise<OrphanSession[]> {
  return invoke<OrphanSession[]>("list_orphan_sessions");
}

/** Finalize an orphaned session without resuming it (`end_reason = "orphan"`).
 *  On failure the row stays `recording` server-side and is offered again
 *  next launch — callers should surface the error rather than optimistically
 *  removing it from any list. */
export async function closeOrphanSession(sessionId: SessionId): Promise<void> {
  await invoke("close_orphan_session", { sessionId });
}

export async function getSession(id: SessionId): Promise<SessionDetail> {
  return invoke<SessionDetail>("get_session", { id });
}

/** Whether a live or file session is currently recording. The in-place
 *  updater calls this to defer a relaunch until no call is in flight. */
export async function hasActiveSession(): Promise<boolean> {
  return invoke<boolean>("has_active_session");
}

export async function listSessions(): Promise<SessionSummary[]> {
  return invoke<SessionSummary[]>("list_sessions");
}

export async function deleteSession(id: SessionId): Promise<void> {
  await invoke("delete_session", { id });
}

export async function updateSessionTitle(
  id: SessionId,
  title: string,
): Promise<void> {
  await invoke("update_session_title", { id, title });
}

export async function switchSessionMode(
  sessionId: SessionId,
  mode: SessionMode,
): Promise<void> {
  await invoke("switch_session_mode", { sessionId, mode: sessionModeToWire(mode) });
}

/** Null the stored generated-coach rulebook after "Save this coach"
 *  succeeds — the affordance disappears; the display label stays. */
export async function clearSessionAutoCoach(sessionId: SessionId): Promise<void> {
  await invoke("clear_session_auto_coach", { sessionId });
}

export async function dismissGuidanceCard(cardId: number): Promise<void> {
  await invoke("dismiss_guidance_card", { cardId });
}

export async function dismissNudge(nudgeId: number): Promise<void> {
  await invoke("dismiss_nudge", { nudgeId });
}

/** Records that the founder expanded a nudge's transcript context —
 *  the "acted-on" proxy for nudge measurement. Idempotent server-side. */
export async function markNudgeExpanded(nudgeId: number): Promise<void> {
  await invoke("mark_nudge_expanded", { nudgeId });
}

/** Toggle "I'd have wanted this live" on a suppressed nudge/card in the
 *  review's suppressed-moments section — preference data for future
 *  suppression tuning. `kind`: "nudge" | "guidance". */
export async function setWantedLive(
  kind: "nudge" | "guidance",
  id: number,
  wanted: boolean,
): Promise<void> {
  await invoke("set_wanted_live", { kind, id, wanted });
}

/** Tell the backend the user handled this detected meeting ("Not now" or
 *  started a session) so it stops re-prompting (event + native banner)
 *  until the meeting ends. `app` is the meeting slug: "zoom"|"teams"|"meet". */
export async function acknowledgeMeeting(app: string): Promise<void> {
  await invoke("acknowledge_meeting", { appSlug: app });
}

/** Which UI surface the ask came from — telemetry only (no content). */
export type AskOrigin = "pill" | "full" | "review";

export async function askSession(params: {
  sessionId: SessionId;
  question: string;
  origin: AskOrigin;
}): Promise<SessionAskRow> {
  return invoke<SessionAskRow>("ask_session", {
    sessionId: params.sessionId,
    question: params.question,
    origin: params.origin,
  });
}

/** The active live session's id, or null. Used by the pill overlay to
 *  resolve which session to ask about (it has no access to the main
 *  window's React state). */
export async function activeSessionId(): Promise<SessionId | null> {
  return invoke<SessionId | null>("active_session_id");
}

/** Full snapshot of the currently-live session (id, mode, start time,
 *  paused state), or null when no call is in flight. Lets the frontend
 *  render a persistent session bar outside the live call route. */
export interface ActiveSessionInfo {
  session_id: string;
  mode: string;
  started_at: string;
  paused: boolean;
}

export async function getActiveSession(): Promise<ActiveSessionInfo | null> {
  return invoke<ActiveSessionInfo | null>("get_active_session");
}

/**
 * Export a session in one of the supported formats.
 *   - "transcript_md"  — markdown transcript, bold speaker + [mm:ss]
 *   - "transcript_txt" — plain-text transcript, paste-friendly
 *   - "audit_md"       — Methodology Audit as markdown
 *   - "audit_pdf"      — Methodology Audit as a Letter-sized PDF
 *   - "both_md"        — audit first, then transcript, concatenated
 *
 * `exportSession` writes to a user-picked path (save dialog on the
 * frontend); `copySessionExport` returns the formatted string for the
 * clipboard (PDF is rejected — binary, not useful as text).
 */
export type ExportFormat =
  | "transcript_md"
  | "transcript_txt"
  | "transcript_coaching_md"
  | "audit_md"
  | "audit_pdf"
  | "both_md";

export async function exportSession(
  id: SessionId,
  format: ExportFormat,
  destPath: string,
): Promise<void> {
  await invoke("export_session", { id, format, destPath });
}

export async function copySessionExport(
  id: SessionId,
  format: ExportFormat,
): Promise<string> {
  return invoke<string>("copy_session_export", { id, format });
}

export async function shareSession(
  id: SessionId,
  audience: "anyone_with_link" | "workspace",
): Promise<{ url: string }> {
  return invoke<{ url: string }>("share_session", { id, audience });
}

export async function getSettings(): Promise<Record<string, unknown>> {
  return invoke<Record<string, unknown>>("get_settings");
}

/** Status returned by `request_onboarding_permissions`. Strings, not
 *  enums, so future platform additions (e.g. Linux) don't require a
 *  type-side migration. See commands.rs for the value vocabulary. */
export interface OnboardingPermissionStatus {
  mic: PermissionResult;
  screen_recording: PermissionResult;
  notifications: PermissionResult;
}
export type PermissionResult =
  | "granted"
  | "prompted"
  | "denied"
  | "not_applicable";

/** Trigger every OS permission prompt Nugget needs (mic + screen
 *  recording + notifications) during the onboarding flow, so the user
 *  grants everything in one focused step instead of being surprised by
 *  a mic prompt on their first session. Returns the per-permission
 *  status after the prompts fire. */
export async function requestOnboardingPermissions(): Promise<OnboardingPermissionStatus> {
  return invoke<OnboardingPermissionStatus>("request_onboarding_permissions");
}

export async function updateSettings(
  patch: Record<string, unknown>,
): Promise<void> {
  await invoke("update_settings", { patch });
}

/**
 * Toggle launch-at-login. Registers/removes the OS login item and
 * persists `ui.start_at_login` in one shot — distinct from
 * `updateSettings` because the change has an OS-level side effect that
 * the generic settings patch path doesn't perform.
 */
export async function setLaunchAtLogin(enabled: boolean): Promise<void> {
  await invoke("set_launch_at_login", { enabled });
}

export interface ActivationStatus {
  activated: boolean;
}

export async function getActivationStatus(): Promise<ActivationStatus> {
  return invoke<ActivationStatus>("get_activation_status");
}

export async function activateWithCode(
  email: string,
  code: string,
): Promise<void> {
  await invoke("activate_with_code", { email, code });
}

export async function clearActivation(): Promise<void> {
  await invoke("clear_activation");
}

export interface GoogleCalendarStatus {
  enabled: boolean;
  connected: boolean;
  email: string | null;
}

/// Begin connecting Google Calendar. Returns the Google consent URL to
/// open in the system browser; then poll `getGoogleCalendarStatus` until
/// `connected` flips true (the OAuth callback lands on the backend).
export async function googleCalendarStart(): Promise<string> {
  return invoke<string>("google_calendar_start");
}

export async function getGoogleCalendarStatus(): Promise<GoogleCalendarStatus> {
  return invoke<GoogleCalendarStatus>("get_google_calendar_status");
}

export async function disconnectGoogleCalendar(): Promise<void> {
  await invoke("disconnect_google_calendar");
}

/// Record that the user dismissed the connect-Google-Calendar banner
/// (permanent = "Don't show again"; false = the ✕ snooze). Best-effort
/// telemetry only — the dismissal state is persisted via updateSettings.
export async function recordCalendarPromptDismissed(
  permanent: boolean,
): Promise<void> {
  await invoke("record_calendar_prompt_dismissed", { permanent });
}

export interface UpcomingEvent {
  id: string;
  title: string;
  /** Epoch ms. */
  start_ts: number;
  /** Epoch ms. */
  end_ts: number;
  join_url: string | null;
  /** Human attendee emails (self + room resources excluded backend-side).
   *  Ephemeral like the event itself; used to derive the counterpart's
   *  company domain for cross-call context. */
  attendee_emails?: string[];
}

export interface UpcomingEventsResult {
  connected: boolean;
  events: UpcomingEvent[];
}

/// Fetch upcoming calendar events for the "Upcoming" list. `window_minutes`
/// is clamped server-side (≤24h). Not-connected returns `{connected:false,
/// events:[]}` rather than throwing.
export async function getUpcomingCalendarEvents(
  windowMinutes: number,
): Promise<UpcomingEventsResult> {
  return invoke<UpcomingEventsResult>("get_upcoming_calendar_events", {
    windowMinutes,
  });
}

/// Best-effort telemetry: the user hit "Start now" on an upcoming event.
export async function recordUpcomingCallStarted(): Promise<void> {
  await invoke("record_upcoming_call_started");
}

/** Pre-call notes saved against an upcoming calendar event (the event itself
 *  is ephemeral; this is the one durable thing keyed by its id). */
export interface EventPrep {
  eventId: string;
  notes: string | null;
  companyDomain: string | null;
  counterpartDisabled: boolean;
  updatedAt: string;
}

/// Save (or clear) pre-call notes for an upcoming calendar event.
/// `counterpartDisabled` switches cross-call memory off for this one call;
/// a row carrying only that flag is kept, not deleted.
export async function saveEventPrep(
  eventId: string,
  notes: string,
  companyDomain: string,
  counterpartDisabled: boolean,
): Promise<void> {
  await invoke("save_event_prep", {
    eventId,
    notes: notes.trim() || null,
    companyDomain: companyDomain.trim() || null,
    counterpartDisabled,
  });
}

/// Fetch saved prep for a batch of event ids; events without notes are
/// simply absent from the result.
export async function getEventPreps(eventIds: string[]): Promise<EventPrep[]> {
  return invoke<EventPrep[]>("get_event_preps", { eventIds });
}

/** The content-facts slice (audit callSummary) of one prior call with the
 *  same company — what was learned, not how the founder performed. */
export interface PriorCallSummary {
  sessionId: string;
  title: string;
  startedAt: string;
  headline: string | null;
  keyTakeaways: string[];
  nextSteps: string[];
}

export interface CompanyCallHistory {
  /** The resolved company key (typed value normalized, or derived from
   *  attendee emails excluding your own + freemail domains). */
  domain: string | null;
  calls: PriorCallSummary[];
}

/// Look up prior completed calls with the same company, for the pre-call
/// prep blurb. Pass whichever identity is at hand; the backend resolves it.
export async function getCompanyCallHistory(args: {
  companyDomain?: string;
  attendeeEmails?: string[];
}): Promise<CompanyCallHistory> {
  return invoke<CompanyCallHistory>("get_company_call_history", {
    companyDomain: args.companyDomain ?? null,
    attendeeEmails: args.attendeeEmails ?? null,
  });
}

/// Best-effort telemetry: the About-you onboarding step finished (length
/// only — the profile text is written via updateSettings and stays local).
export async function recordOnboardingFounderContext(
  chars: number,
  hasName: boolean,
): Promise<void> {
  await invoke("record_onboarding_founder_context", { chars, hasName });
}

/// Best-effort telemetry: the website-context "Include this in my calls"
/// toggle changed on a Settings save. Callers should only invoke this when
/// the value actually differs from what was loaded, not on every save.
export async function recordFounderWebsiteContextToggled(
  enabled: boolean,
): Promise<void> {
  await invoke("record_founder_website_context_toggled", { enabled });
}

/// Record that the user finished onboarding (fires an anonymous
/// `onboarding_completed` telemetry event from the Rust side). Best-effort
/// — never block the navigation out of onboarding on it.
export async function markOnboardingComplete(): Promise<void> {
  await invoke("mark_onboarding_complete");
}

/// Which collapsed post-call surface the user opened. Telemetry only — no
/// content, and a custom mode reports `custom`, never its label.
export type ReportSurface = "deeper_report" | "ask_history";

/// Best-effort: records that a collapsed surface was opened. The digest-first
/// report assumes most readers never need the full report; this is how we
/// check. Never block a UI toggle on it.
export async function recordReportSurfaceOpened(
  surface: ReportSurface,
  mode = "",
): Promise<void> {
  await invoke("record_report_surface_opened", { surface, mode });
}

export async function getAudit(id: SessionId): Promise<Audit> {
  return invoke<Audit>("get_audit", { id });
}

/** Re-run report generation. Without `modeOverride` it re-classifies from
 *  scratch; with one ("discovery" | "sales" | "fundraising") the user is
 *  asserting the call's type — classification is skipped and that curated
 *  report is generated ("Generate {X} report instead"). */
export async function regenerateAudit(
  sessionId: string,
  modeOverride?: "discovery" | "sales" | "fundraising",
): Promise<Audit> {
  return invoke<Audit>("regenerate_audit", { sessionId, modeOverride });
}

/**
 * EXPERIMENTAL — re-run a coaching mode against a finished session's stored
 * transcript and return the nudges it would have fired live. Makes N
 * sequential LLM calls (one per coach tick), so it can take 10–60s. The
 * returned rows are transient (id 0) and are not persisted. Used by the
 * `nugget-eval` harness. The review-page panel that used to call this was
 * removed (dead UI); the command stays because the offline harness needs it.
 */
export interface TrendFinding {
  headline: string;
  callCount: number;
  rules: string[];
  examples: string[];
  drill: string;
}

export interface BestMoment {
  callTitle: string;
  headline: string;
  quote: string;
}

export interface TrendModeBlock {
  mode: string;
  label: string;
  calls: number;
  findings: TrendFinding[];
  moments: BestMoment[];
}

export interface TrendsReport {
  generatedAt: string;
  totalCalls: number;
  modes: TrendModeBlock[];
  volumes: { mode: string; label: string; calls: number }[];
  receipts: {
    mode: string;
    label: string;
    calls: number;
    rules: { rule: string; fires: number; calls: number }[];
  }[];
  volumeOnlyModes: string[];
}

/// Cross-call trends. Generated on view and cached against the stored audits,
/// so the first open after a call regenerates and repeat opens are free.
/// `refresh` forces a rebuild.
export async function getTrendsReport(refresh = false): Promise<TrendsReport> {
  return invoke<TrendsReport>("get_trends_report", { refresh });
}

export async function replaySessionNudges(
  sessionId: string,
  mode: SessionMode,
): Promise<NudgeRow[]> {
  return invoke<NudgeRow[]>("replay_session_nudges", {
    sessionId,
    mode: sessionModeToWire(mode),
  });
}

export async function startFileSession(filePath: string, mode?: SessionMode): Promise<string> {
  return invoke<string>("start_file_session", {
    filePath,
    mode: mode ? sessionModeToWire(mode) : null,
  });
}

export async function stopFileSession(sessionId: string): Promise<void> {
  await invoke("stop_file_session", { sessionId });
}

export interface StartLiveSessionOptions {
  title?: string;
  callPlan?: string[];
  plannedDurationSec?: number;
  mode?: SessionMode;
  /** Quick-start pre-call notes; feeds the live context summary the coach
   *  prompts carry. Overrides any notes saved against `calendarEventId`. */
  callContext?: string;
  /** Dead: the picker's manual company-entry field was removed, so no
   *  caller sets this anymore. Kept because `start_live_session` still
   *  takes the wire param, which now only feeds the (permanently false)
   *  `has_company` telemetry flag. */
  companyDomain?: string;
  /** Attendee emails from the upcoming event, for calendar-derived company
   *  matching (your own domain and freemail providers never match). */
  attendeeEmails?: string[];
  /** Upcoming event id — pulls any notes saved earlier via saveEventPrep. */
  calendarEventId?: string;
}

export async function startLiveSession(
  options: StartLiveSessionOptions = {},
): Promise<string> {
  return invoke<string>("start_live_session", {
    title: options.title ?? null,
    callPlan: options.callPlan ?? null,
    plannedDurationSec: options.plannedDurationSec ?? null,
    mode: options.mode ? sessionModeToWire(options.mode) : null,
    callContext: options.callContext?.trim() || null,
    companyDomain: options.companyDomain?.trim() || null,
    attendeeEmails: options.attendeeEmails ?? null,
    calendarEventId: options.calendarEventId ?? null,
  });
}

/** Why a live session ended. Mirrors the Rust `EndReason` enum
 *  (`telemetry/events.rs`) — kept in sync manually since the wire value is
 *  a plain string across the Tauri IPC boundary. */
export type EndReason = "user_stop" | "auto_stop" | "cap" | "orphan";

export async function stopLiveSession(
  sessionId: string,
  endReason: EndReason = "user_stop",
): Promise<void> {
  await invoke("stop_live_session", { sessionId, endReason });
}

export interface StartPracticeSessionOptions {
  mode?: SessionMode;
  personaId?: string;
  coached?: boolean;
  /** The specific call being rehearsed. Shapes BOTH the counterpart (which
   *  situation it plays) and, on the coached arm, the coach (so nudges are
   *  about this call, not a generic one). Discovery deliberately ignores any
   *  product knowledge it implies — see `persona::scenario_background`. */
  scenario?: string;
}

/** Start a practice (spoken AI roleplay) session against any builtin or
 *  custom coach mode + any persona (archetype or user-authored), coached
 *  or uncoached. Omitted options fall back to the Pass-1 defaults (seed
 *  VC, fundraising, coached). Requires settings.practice.enabled.
 *  Returns the session id. */
export async function startPracticeSession(
  options: StartPracticeSessionOptions = {},
): Promise<string> {
  return invoke<string>("start_practice_session", {
    mode: options.mode ? sessionModeToWire(options.mode) : null,
    personaId: options.personaId ?? null,
    coached: options.coached ?? null,
    scenario: options.scenario?.trim() || null,
  });
}

/** The counterbalanced per-install default for the coached/uncoached
 *  cards (stable hash of install_id — see practice_default_arm). */
export async function getPracticeDefaultArm(): Promise<"coached" | "uncoached"> {
  const arm = await invoke<string>("get_practice_default_arm");
  return arm === "uncoached" ? "uncoached" : "coached";
}

export async function stopPracticeSession(sessionId: string): Promise<void> {
  await invoke("stop_practice_session", { sessionId });
}

// ── Practice personas ─────────────────────────────────────────────────

/** The built-in archetype cards. Compiled-in fixtures — instant, offline. */
export async function listPracticeArchetypes(): Promise<PracticePersona[]> {
  return invoke<PracticePersona[]>("list_practice_archetypes");
}

/** User-authored personas. Backend is source of truth; falls back to the
 *  local write-through cache offline (same semantics as listCustomModes). */
export async function listPracticePersonas(): Promise<PracticePersona[]> {
  return invoke<PracticePersona[]>("list_practice_personas");
}

/** Compile a free-form counterpart description into a CompiledPersona
 *  draft for preview. `mode` is the wire call type the persona is for —
 *  the compiler shapes the counterpart's desires/behaviors to that call's
 *  methodology. `modeBrief` carries a custom coach mode's counterpart
 *  description for `custom:<id>` types. Does not persist. */
export async function compilePracticePersona(
  description: string,
  mode?: string,
  modeBrief?: string,
): Promise<CompiledPersona> {
  return invoke<CompiledPersona>("compile_practice_persona", {
    description,
    mode: mode ?? null,
    modeBrief: modeBrief ?? null,
  });
}

/** Persist a CompiledPersona as a new PracticePersona under a call type
 *  (`mode` = wire mode the persona appears under in the picker). Mints
 *  the id and records the description as compile provenance. Duplicating
 *  a persona into another call type re-saves its prose with a different
 *  mode. */
export async function savePracticePersona(
  compiled: CompiledPersona,
  description: string,
  mode: string,
): Promise<PracticePersona> {
  return invoke<PracticePersona>("save_practice_persona", { compiled, description, mode });
}

/** Persist edits to an existing user-authored persona (prose, label,
 *  voice, or its call-type assignment). Only valid for `pp_` personas —
 *  archetypes are compiled-in and read-only. */
export async function updatePracticePersona(
  id: string,
  payload: PracticePersona,
): Promise<PracticePersona> {
  return invoke<PracticePersona>("update_practice_persona", { id, payload });
}

export async function deletePracticePersona(id: string): Promise<void> {
  await invoke("delete_practice_persona", { id });
}

/** Soft-deleted personas still within the restore window (30 days). */
export async function listDeletedPracticePersonas(): Promise<PracticePersona[]> {
  return invoke<PracticePersona[]>("list_deleted_practice_personas");
}

/** Undo a soft-delete; the persona returns to the live list. */
export async function restorePracticePersona(id: string): Promise<PracticePersona> {
  return invoke<PracticePersona>("restore_practice_persona", { id });
}

/// Best-effort telemetry: the user opened the custom-mode builder from the
/// Practice setup screen.
export async function recordPracticeCreateModeClicked(): Promise<void> {
  await invoke("record_practice_create_mode_clicked");
}

// ── Compact coaching overlay ──────────────────────────────────────────
// Pure window operations; the caller decides when based on
// ui.coaching_window_mode. See src-tauri/src/commands.rs.

export async function openCoachingOverlay(startedAtMs: number): Promise<void> {
  await invoke("open_coaching_overlay", { startedAtMs });
}

export async function closeCoachingOverlay(): Promise<void> {
  await invoke("close_coaching_overlay");
}

export async function expandToFull(focusAsk: boolean): Promise<void> {
  await invoke("expand_to_full", { focusAsk });
}

export async function collapseToOverlay(): Promise<void> {
  await invoke("collapse_to_overlay");
}

/** Resize the floating overlay and keep it anchored top-right (so it grows
 *  leftward and stays on-screen instead of off the right edge). */
export async function resizeOverlay(width: number, height: number): Promise<void> {
  await invoke("resize_overlay", { width, height });
}

export async function setCoachingOverlayVisible(visible: boolean): Promise<void> {
  await invoke("set_coaching_overlay_visible", { visible });
}

export async function setSessionPaused(
  sessionId: string,
  paused: boolean,
): Promise<void> {
  await invoke("set_session_paused", { sessionId, paused });
}

/** macOS: false when Screen Recording permission is off (system audio /
 *  the other person won't be captured). Always true on other platforms. */
export async function screenRecordingPermitted(): Promise<boolean> {
  return invoke<boolean>("screen_recording_permitted");
}

export async function openScreenRecordingSettings(): Promise<void> {
  await invoke("open_screen_recording_settings");
}

export async function openMicrophoneSettings(): Promise<void> {
  await invoke("open_microphone_settings");
}

export async function openNotificationSettings(): Promise<void> {
  await invoke("open_notification_settings");
}

export type PermissionState = "granted" | "denied" | "unknown";

export interface PermissionStatus {
  mic: PermissionState;
  screen_recording: PermissionState;
  notifications: PermissionState;
}

/** Non-prompting snapshot of the OS permissions Nugget relies on. */
export async function getPermissionStatus(): Promise<PermissionStatus> {
  return invoke<PermissionStatus>("get_permission_status");
}

export async function toggleMicMute(sessionId: string): Promise<boolean> {
  return invoke<boolean>("toggle_mic_mute", { sessionId });
}

export async function getMicMuteState(sessionId: string): Promise<boolean> {
  return invoke<boolean>("get_mic_mute_state", { sessionId });
}

export interface SuggestCallPlanResult {
  questions: string[];
  insufficientContext: boolean;
  message: string | null;
}

export async function suggestCallPlan(
  prospectContext: string,
  callContext: string,
  mode?: SessionMode,
): Promise<SuggestCallPlanResult> {
  return invoke<SuggestCallPlanResult>("suggest_call_plan", {
    prospectContext: prospectContext || null,
    callContext: callContext || null,
    mode: mode ? sessionModeToWire(mode) : null,
  });
}

export type FollowupEmailKind =
  | "address_next_steps"
  | "simple_thanks"
  | "intro_request"
  | "follow_up_info"
  | "follow_up_call"
  | "next_step_confirm"
  | "surface_missed_element"
  | "recap_reframe"
  | "champion_enablement"
  | "cool_clean_exit"
  | "concrete_next_step"
  | "send_requested_materials"
  | "push_for_decision"
  | "address_objections"
  | "thank_and_step_away"
  | "something_else"
  | "custom";

export interface FollowupEmailDraft {
  subject: string;
  body: string;
}

export async function draftFollowupEmail(
  sessionId: string,
  kind: FollowupEmailKind,
  customIntent?: string,
): Promise<FollowupEmailDraft> {
  return invoke<FollowupEmailDraft>("draft_followup_email", {
    sessionId,
    kind,
    customIntent: customIntent ?? null,
  });
}

export interface EmailDraftPersisted {
  kind: FollowupEmailKind;
  subject: string;
  body: string;
  generatedAt: string;
}

export async function saveEmailDraft(
  sessionId: string,
  kind: FollowupEmailKind,
  subject: string,
  body: string,
): Promise<void> {
  await invoke("save_email_draft", { sessionId, kind, subject, body });
}

export async function getEmailDraft(
  sessionId: string,
): Promise<EmailDraftPersisted | null> {
  return invoke<EmailDraftPersisted | null>("get_email_draft", { sessionId });
}

export interface CreatePlannedSessionOptions {
  title?: string;
  callPlan?: string[];
  plannedDurationSec?: number;
  prospectContext?: string;
  callContext?: string;
  mode?: SessionMode;
}

export async function createPlannedSession(
  options: CreatePlannedSessionOptions = {},
): Promise<string> {
  return invoke<string>("create_planned_session", {
    title: options.title ?? null,
    callPlan: options.callPlan ?? null,
    plannedDurationSec: options.plannedDurationSec ?? null,
    prospectContext: options.prospectContext ?? null,
    callContext: options.callContext ?? null,
    mode: options.mode ? sessionModeToWire(options.mode) : null,
  });
}

/** Fields a duplicate is built from — satisfied by both a planned-session
 *  summary and a completed-session detail. */
export interface DuplicablePlan {
  title: string;
  mode: SessionModeWire;
  callPlan: string[];
  plannedDurationSec: number | null;
  prospectContext: string | null;
  callContext: string | null;
}

/** Create a fresh planned session from an existing plan or completed call —
 *  carries over title (as "Copy of …"), agenda, mode, duration, and context
 *  notes. Attachments are NOT copied. Returns the new planned session id. */
export async function duplicatePlan(src: DuplicablePlan): Promise<string> {
  return createPlannedSession({
    title: `Copy of ${src.title}`,
    callPlan: src.callPlan.length > 0 ? src.callPlan : undefined,
    plannedDurationSec:
      src.plannedDurationSec && src.plannedDurationSec > 0
        ? src.plannedDurationSec
        : undefined,
    prospectContext: src.prospectContext ?? undefined,
    callContext: src.callContext ?? undefined,
    mode: sessionModeFromWire(src.mode),
  });
}

export interface UpdatePlannedSessionOptions {
  id: string;
  title: string;
  callPlan?: string[];
  plannedDurationSec?: number;
  prospectContext?: string;
  callContext?: string;
  mode?: SessionMode;
}

export async function updatePlannedSession(
  options: UpdatePlannedSessionOptions,
): Promise<void> {
  await invoke("update_planned_session", {
    id: options.id,
    title: options.title,
    callPlan: options.callPlan ?? null,
    plannedDurationSec: options.plannedDurationSec ?? null,
    prospectContext: options.prospectContext ?? null,
    callContext: options.callContext ?? null,
    mode: options.mode ? sessionModeToWire(options.mode) : null,
  });
}

export async function attachFileToSession(
  sessionId: string,
  filePath: string,
): Promise<AttachmentRow> {
  return invoke<AttachmentRow>("attach_file_to_session", {
    sessionId,
    filePath,
  });
}

export async function attachUrlToSession(
  sessionId: string,
  url: string,
): Promise<AttachmentRow> {
  return invoke<AttachmentRow>("attach_url_to_session", {
    sessionId,
    url,
  });
}

export async function removeAttachment(attachmentId: number): Promise<void> {
  await invoke("remove_attachment", { attachmentId });
}

export async function listAttachments(
  sessionId: string,
): Promise<AttachmentRow[]> {
  return invoke<AttachmentRow[]>("list_attachments", { sessionId });
}

export async function deletePlannedSession(id: string): Promise<void> {
  await invoke("delete_planned_session", { id });
}

export async function listPlannedSessions(): Promise<PlannedSessionSummary[]> {
  return invoke<PlannedSessionSummary[]>("list_planned_sessions");
}

/** Context a start surface contributes on top of what the plan already
 *  holds. Notes are APPENDED to the plan's own (backend-side). Same field
 *  meanings as `StartLiveSessionOptions`. */
export interface StartFromPlanOptions {
  callContext?: string;
  /** Dead: `start_recording_from_plan` ignores this param entirely (see its
   *  Rust doc comment). Kept here only so this options type still mirrors
   *  `StartLiveSessionOptions`' shape; no caller sets it. */
  companyDomain?: string;
  attendeeEmails?: string[];
  calendarEventId?: string;
}

export async function startRecordingFromPlan(
  sessionId: string,
  options: StartFromPlanOptions = {},
): Promise<string> {
  return invoke<string>("start_recording_from_plan", {
    sessionId,
    callContext: options.callContext?.trim() || null,
    companyDomain: options.companyDomain?.trim() || null,
    attendeeEmails: options.attendeeEmails ?? null,
    calendarEventId: options.calendarEventId ?? null,
  });
}

export async function updateSessionAgenda(
  sessionId: string,
  questions: { text: string; covered: boolean }[],
): Promise<void> {
  await invoke("update_session_agenda", { sessionId, questions });
}

// ── Custom modes ────────────────────────────────────────────────────
// Mirror of the Rust commands in apps/desktop/src-tauri/src/commands.rs.
// The CompiledMode / CustomMode JSON shapes match the Rust serde
// serialization (snake_case fields, kebab-case RuleFamily values,
// snake_case SharedTrigger values).

/** Compile a free-form mode description into a CompiledMode draft for
 *  preview/editing. Does not persist. Errors if the description is empty
 *  or exceeds the backend's 8 KB cap. Optional URL summaries and persona
 *  flow through to the compiler as additional context. */
export async function compileCustomModePreview(
  description: string,
  options?: { urlSummaries?: IngestedUrl[]; persona?: string },
): Promise<CompiledMode> {
  return invoke<CompiledMode>("compile_custom_mode_preview", {
    description,
    urlSummaries: options?.urlSummaries ?? [],
    persona: options?.persona ?? null,
  });
}

/** List all custom modes for this install. Backend is source of truth;
 *  the desktop falls back to its local cache on network failure so the
 *  picker stays usable offline. */
export async function listCustomModes(): Promise<CustomMode[]> {
  return invoke<CustomMode[]>("list_custom_modes");
}

/** Persist a CompiledMode as a new CustomMode, recording the original
 *  description in `source.free_form_description` for future recompiles.
 *  Returns the saved CustomMode (with id, slug, source, version filled
 *  in by the backend — the backend may rewrite the slug on collision). */
export async function saveCustomMode(
  compiled: CompiledMode,
  description: string,
): Promise<CustomMode> {
  return invoke<CustomMode>("save_custom_mode", { compiled, description });
}

/** Persist edits to an existing CustomMode. The backend bumps the
 *  version row-side; the returned CustomMode reflects the new version
 *  and any backend-side rewrites (slug dedup, etc.). */
export async function updateCustomMode(
  id: string,
  payload: CustomMode,
): Promise<CustomMode> {
  return invoke<CustomMode>("update_custom_mode", { id, payload });
}

export async function deleteCustomMode(id: string): Promise<void> {
  await invoke("delete_custom_mode", { id });
}

/** Fetch one custom mode by id. Returns null if not found. Backend-first
 *  with cache fallback, same as listCustomModes. */
export async function getCustomMode(id: string): Promise<CustomMode | null> {
  return invoke<CustomMode | null>("get_custom_mode", { id });
}

/** Fetch + summarise a web URL on the backend. Used by the mode editor
 *  to ingest reference material (blog posts, methodology docs). The
 *  returned IngestedUrl can be passed into `compileCustomModePreview`
 *  via `options.urlSummaries`. */
export async function ingestUrl(url: string): Promise<IngestedUrl> {
  return invoke<IngestedUrl>("ingest_url", { url });
}

/// Fetch a short factual brief from the founder's own site. Returns text
/// for the founder to edit; saving is the normal Settings save.
export async function fetchFounderWebsiteContext(url: string): Promise<string> {
  return invoke<string>("fetch_founder_website_context", { url });
}

/** Mint (or return existing) share token for a custom mode. Idempotent
 *  — calling repeatedly returns the same token until revoked. */
export async function shareCustomMode(id: string): Promise<CustomModeShareInfo> {
  return invoke<CustomModeShareInfo>("share_custom_mode", { id });
}

/** Revoke an existing share. After this, the public preview endpoint
 *  and any new subscribe attempts return 410. Existing subscribers are
 *  unaffected — their copy lives on independently. */
export async function revokeCustomModeShare(id: string): Promise<void> {
  await invoke("revoke_custom_mode_share", { id });
}

/** Look up a shared mode by token. PUBLIC route — no auth headers sent.
 *  Returns a deliberately narrow shape (no full coach_rules) so the
 *  recipient sees enough to decide whether to subscribe but can't
 *  scrape the methodology. */
export async function previewSharedMode(
  shareToken: string,
): Promise<SharedModePreview> {
  return invoke<SharedModePreview>("preview_shared_mode", { shareToken });
}

/** Subscribe this install to a shared mode. Returns the new
 *  subscriber-side CustomMode (a local row that mirrors the author's
 *  payload). Daily-limited by the backend. */
export async function subscribeToSharedMode(shareToken: string): Promise<CustomMode> {
  return invoke<CustomMode>("subscribe_to_shared_mode", { shareToken });
}

/** Detach a subscriber row into an independent, editable copy.
 *  After detach the row no longer tracks the author's updates. */
export async function detachCustomMode(id: string): Promise<CustomMode> {
  return invoke<CustomMode>("detach_custom_mode", { id });
}

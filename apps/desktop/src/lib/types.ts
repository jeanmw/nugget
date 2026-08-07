export type SessionId = string;

export interface AttachmentRow {
  id: number;
  sessionId: string;
  /** Deprecated: empty string for new attachments; legacy rows keep their value. */
  bucket: string;
  kind: "file" | "url";
  name: string;
  mimeType: string;
  sizeBytes: number;
  dataPath: string | null;
  url: string | null;
  createdAt: string;
  /** Extracted page content for a `url` attachment. Written by a background
   *  ingestion after the row is created, so it is null on the row returned
   *  from `attachUrlToSession` and populated on a later read. Null also
   *  means the fetch failed or the page carried nothing usable. */
  summary?: string | null;
}
export type UtteranceId = string;
export type NudgeId = string;
export type AuditId = string;

export type Speaker = "founder" | "prospect" | "unknown";

export interface Session {
  id: SessionId;
  title: string;
  startedAt: string;
  endedAt: string | null;
  durationSec: number;
  counterpartLabel: string | null;
  status: "recording" | "processing" | "complete" | "error";
}

export type BuiltinMode = "discovery" | "sales" | "fundraising" | "general";

/**
 * Discriminated union for type-safe mode handling at TS call sites.
 *
 * On the wire (IPC + SQLite-backed backend rows), modes are flat strings:
 *   - "discovery" | "sales" | "fundraising" | "general" for built-ins
 *   - "custom:<ulid>" for user-defined modes
 *
 * Use {@link sessionModeToWire} / {@link sessionModeFromWire} to bridge
 * the two representations. Backend-derived interfaces (SessionSummary,
 * SessionDetail, PlannedSessionSummary) carry the wire string directly
 * — see {@link SessionModeWire}.
 */
export type SessionMode =
  | { kind: "builtin"; id: BuiltinMode }
  | { kind: "custom"; id: string };

/** Raw wire format as it comes back from the Rust backend / SQLite. */
export type SessionModeWire = string;

export const DISCOVERY_MODE: SessionMode = { kind: "builtin", id: "discovery" };
export const SALES_MODE: SessionMode = { kind: "builtin", id: "sales" };
export const FUNDRAISING_MODE: SessionMode = { kind: "builtin", id: "fundraising" };
export const GENERAL_MODE: SessionMode = { kind: "builtin", id: "general" };

export function sessionModeToWire(m: SessionMode): string {
  return m.kind === "builtin" ? m.id : `custom:${m.id}`;
}

export function sessionModeFromWire(s: SessionModeWire): SessionMode {
  if (s.startsWith("custom:")) {
    return { kind: "custom", id: s.slice("custom:".length) };
  }
  if (
    s === "discovery" ||
    s === "sales" ||
    s === "fundraising" ||
    s === "general"
  ) {
    return { kind: "builtin", id: s };
  }
  console.warn(
    `unknown session mode wire format: ${s}, defaulting to discovery`,
  );
  return DISCOVERY_MODE;
}

export function sessionModeEquals(a: SessionMode, b: SessionMode): boolean {
  return a.kind === b.kind && a.id === b.id;
}

export function isBuiltinMode(
  m: SessionMode,
  id: BuiltinMode,
): boolean {
  return m.kind === "builtin" && m.id === id;
}

// ── Custom mode shapes — TS mirror of the Rust structs in
//    apps/desktop/src-tauri/src/coach/custom_mode.rs. Field names are
//    snake_case to match the serde wire format (Rust uses default
//    snake_case for struct fields). RuleFamily uses kebab-case and
//    SharedTrigger uses snake_case literals — both matched here.

export interface RuleExample {
  utterance: string;
  why_flagged: string;
}

export type RuleFamily =
  | "stop-and-redirect"
  | "test-the-signal"
  | "pin-to-past"
  | "proactive"
  | "commercial-action"
  | "re-anchor";

export type SharedTrigger =
  | "compliment_warm_noise"
  | "wishy_washy"
  | "pitching_when_probing"
  | "leading_by_framing"
  | "generic_activity_claims";

/** Which side of the call a rule fires on. `user` = the person being
 *  coached (mic), `counterpart` = the other party. Mirrors the Rust
 *  RuleTarget; absent in legacy modes (treated as `user`). */
export type RuleTarget = "user" | "counterpart" | "any";

export interface MethodologyRule {
  id: string;
  name: string;
  family: RuleFamily;
  trigger: string;
  examples: RuleExample[];
  nudge_action: string;
  emoji_default: string;
  /** Which speaker this rule watches. Optional for back-compat; the
   *  desktop defaults a missing value to `user`. */
  target?: RuleTarget;
  /** Present only for deterministic "avoid these words/phrases" rules;
   *  the live coach matches these literally per utterance. */
  lexical_match?: LexicalMatch;
  /** Present only for deterministic continuous-speech timer rules; served
   *  by the transcript-time timer observer and excluded from the live LLM
   *  coach prompt (the model cannot measure elapsed time). */
  timer_match?: TimerMatch;
}

export interface LexicalMatch {
  patterns: string[];
  speaker?: "user" | "counterpart" | "any";
}

export interface TimerMatch {
  threshold_secs: number;
  speaker?: "user" | "counterpart" | "any";
}

export interface IngestedUrl {
  url: string;
  title: string;
  summary: string;
  key_concepts: string[];
  fetched_at: number;
}

export interface ModeSource {
  free_form_description: string;
  ingested_urls: IngestedUrl[];
  compiled_at: number;
  compiler_model: string;
}

/** Status of a subscriber-side row, set by the backend when the install
 *  is subscribed to (not the author of) the mode. Absent for author /
 *  detached rows. `degraded` means the share was revoked or the author's
 *  copy was deleted — the local copy still works for sessions but the
 *  UI should surface a banner. */
export type ModeSubscriptionStatus = "active" | "degraded" | "detached" | "orphan";

export interface CustomMode {
  id: string;
  slug: string;
  label: string;
  emoji: string;
  accent_color: string;
  persona: string;
  one_liner: string;
  coach_rules: MethodologyRule[];
  guidance_focus: string[];
  shared_triggers: SharedTrigger[];
  /** 1 (fewest nudges) – 5 (most nudges). Default 3. */
  nudge_level: number;
  /** Seat label for the user's own (mic) channel. Absent → FOUNDER. */
  user_label?: string;
  /** Seat label for the counterpart channel. Absent → PROSPECT. */
  counterpart_label?: string;
  source: ModeSource;
  version: number;
  /** Set only on subscriber rows. Authors and detached rows omit. */
  subscription_status?: ModeSubscriptionStatus;
}

/** What the compiler LLM is responsible for — id/slug/source/version are
 *  filled in by the caller before persisting. Mirrors the Rust
 *  CompiledMode struct in coach::custom_mode. */
export interface CompiledMode {
  label: string;
  emoji: string;
  accent_color: string;
  persona: string;
  one_liner: string;
  coach_rules: MethodologyRule[];
  guidance_focus: string[];
  shared_triggers: SharedTrigger[];
  /** 1 (fewest nudges) – 5 (most nudges). Default 3. */
  nudge_level: number;
  /** Seat labels emitted by the compiler. Absent → FOUNDER/PROSPECT. */
  user_label?: string;
  counterpart_label?: string;
}

/** Returned by `shareCustomMode`. `share_url` is the canonical link the
 *  author can share; the backend builds it from `app_base_url + token`. */
export interface CustomModeShareInfo {
  share_token: string;
  share_url: string;
  share_created_at?: number | null;
}

/** Public preview shape returned by `previewSharedMode`. Narrower than
 *  CustomMode: no full coach_rules body, no source.free_form_description.
 *  Subscribing is the gated path to the full payload. */
export interface SharedModePreview {
  label: string;
  persona: string;
  one_liner: string;
  emoji: string;
  accent_color: string;
  rule_count: number;
  ingested_url_summaries: SharedModePreviewUrl[];
  shared_triggers: SharedTrigger[];
}

export interface SharedModePreviewUrl {
  url: string;
  title: string;
  summary: string;
}

// ── Practice personas ────────────────────────────────────────────────
// Mirrors the Rust PracticePersona serde shape (snake_case fields).
// Archetypes are compiled-in fixtures (`builtin:` ids); user-authored
// personas come from the compiler and live on the backend + local cache.

export interface PersonaSource {
  free_form_description: string;
  compiled_at: number;
  compiler_model: string;
}

export interface PracticePersona {
  id: string;
  label: string;
  role: string;
  voice: string;
  prompt: string;
  /** Wire modes (call types) this persona belongs to — the picker filters
   *  by the selected call type. Empty = legacy/untagged (shown
   *  everywhere). Duplicating into another call type re-saves with a
   *  different mode. */
  modes: string[];
  source?: PersonaSource | null;
}

/** What the persona compiler emits — no id/source until saved. */
export interface CompiledPersona {
  label: string;
  role: string;
  voice: string;
  prompt: string;
}

export interface SessionSummary {
  id: SessionId;
  title: string;
  startedAt: string;
  endedAt: string | null;
  durationSec: number;
  status: string;
  /** Wire-format string from the backend — see {@link SessionModeWire}.
   *  Use {@link sessionModeFromWire} to parse into the discriminated
   *  union when needed for UI logic. */
  mode: SessionModeWire;
  nudgeCount: number;
  /** Count of nudges with severity == "critical" (distinct from total
   *  nudge count, which also includes positive "suggestion" nudges). */
  criticalFlagCount: number;
  /** Most-fired nudge.rule for the session, or null if it had no nudges.
   *  Drives the flag-chip filter on the Sessions view. */
  topFlag: string | null;
  /** Composite discovery score (0–100) derived from the session's latest
   *  audit. Null if no audit has been generated yet. */
  compositeScore: number | null;
  /** Label of the live-GENERATED coach that ran this session (the stored
   *  mode stays "general" for generated swaps). Null everywhere else. */
  autoCoachLabel?: string | null;
  /** Spoken AI-roleplay session (Practice Mode). */
  isPractice?: boolean;
}

export interface UtteranceRow {
  id: number;
  speaker: Speaker;
  text: string;
  tStart: number;
  tEnd: number;
  isFinal: boolean;
  /** 1-based distinct remote speaker index (Phase 2 multi-remote). Null for the
   *  founder, single-remote calls, and rows written before the column existed. */
  remoteLabel?: number | null;
}

export interface NudgeRow {
  id: number;
  emoji: string;
  /** Short 1–3 word category prefix; may be empty for older nudges. */
  label?: string;
  text: string;
  severity: string;
  rule: string;
  evidenceQuote: string;
  tAnchor: number;
  /** Typed-vocabulary slug ("pacing"|"commit"|"pin"|"unanswered"|"flag");
   *  null/absent for pre-Track-A rows and deterministic observations. */
  nudgeType?: string | null;
  /** Drop-reason slug when this item never surfaced live; null/absent =
   *  the founder saw it. Suppressed rows render only in the review's
   *  suppressed-moments section. */
  suppressed?: string | null;
  /** Review-surface "I'd have wanted this live" tap. */
  wantedLive?: boolean;
}

export type GuidanceKind =
  | "follow_up"
  | "might_be_missing"
  | "verify"
  | "ask_back"
  | "anticipate"
  | "surface";

export interface GuidanceCardRow {
  id: number;
  kind: GuidanceKind;
  /** Model-assigned importance. "high" pins to the overlay/panel. */
  priority: "high" | "normal";
  emoji: string;
  /** Rust-stamped family title (same four-word vocabulary as nudges);
   *  empty for rows persisted before 2026-07-23. */
  label?: string;
  text: string;
  evidenceQuote: string;
  tAnchor: number;
  createdAt: string;
  dismissed: boolean;
  /** Drop-reason slug when the card never surfaced live; null/absent =
   *  surfaced. */
  suppressed?: string | null;
  /** Review-surface "I'd have wanted this live" tap. */
  wantedLive?: boolean;
}

export type AskProvider = "anthropic" | "google" | "openai";

export interface SessionAskRow {
  id: number;
  question: string;
  answer: string;
  provider: AskProvider;
  model: string;
  createdAt: string;
}

export interface SessionDetail extends SessionSummary {
  utterances: UtteranceRow[];
  nudges: NudgeRow[];
  guidance: GuidanceCardRow[];
  asks: SessionAskRow[];
  callPlan: string[];
  /** Parallel covered-state array. Index-matched to callPlan. */
  callPlanCovered: boolean[];
  plannedDurationSec: number | null;
  prospectContext: string | null;
  callContext: string | null;
  /** All session attachments (merged; legacy bucket field ignored). */
  attachments: AttachmentRow[];
  /** The live-generated coach's rulebook, serialized as
   *  `{"compiled": CompiledMode, "description": string}` at swap time.
   *  Powers the review page's "Save this coach" affordance; nulled after
   *  a successful save. */
  autoCoachJson?: string | null;
  /** Practice sessions only: the persona snapshot
   *  `{id, label, role, voice}` taken at session start. */
  practiceJson?: string | null;
}

/** Live agenda question as managed by AgendaPanel. */
export interface AgendaQuestion {
  /** Local React key — not persisted. */
  id: string;
  text: string;
  covered: boolean;
}

export interface PlannedSessionSummary {
  id: SessionId;
  title: string;
  createdAt: string;
  /** Wire-format string from the backend — see {@link SessionModeWire}. */
  mode: SessionModeWire;
  callPlan: string[];
  plannedDurationSec: number | null;
  prospectContext: string | null;
  callContext: string | null;
}

export interface Utterance {
  id: UtteranceId;
  sessionId: SessionId;
  speaker: Speaker;
  text: string;
  tStart: number;
  tEnd: number;
  isFinal: boolean;
}

export type NudgeKind =
  | "hypothetical_accepted"
  | "leading_question"
  | "missing_evidence"
  | "compliment_trap"
  | "fluff_answer"
  | "unasked_followup"
  | "good_specific";

export interface Nudge {
  id: NudgeId;
  sessionId: SessionId;
  kind: NudgeKind;
  severity: "critical" | "warn" | "info";
  headline: string;
  detail: string;
  quote: string | null;
  suggestedFollowup: string | null;
  tAnchor: number;
  shownAt: string | null;
}

export interface Scorecard {
  specificityScore: number;
  pastEvidenceScore: number;
  founderTalkRatio: number;
  leadingQuestionRate: number;
  hypotheticalAcceptanceRate: number;
}

export interface AuditHighlight {
  kind: "win" | "miss";
  headline: string;
  quote: string;
  commentary: string;
}

export interface PlanCoverageEntry {
  question: string;
  covered: "yes" | "partial" | "no";
  note: string;
  /** Optional rewritten version of the question phrased as a sharper
   *  past-behavior ask. Present for partial/no entries when there's a
   *  clearly better way to have framed the question — teaching the
   *  founder what good discovery questions look like. */
  betterVersion?: string | null;
}

export interface CallSummary {
  headline: string;
  keyTakeaways: string[];
  nextSteps: string[];
}

// ── Discovery audit ──

export interface DiscoveryAudit {
  id: AuditId;
  sessionId: SessionId;
  createdAt: string;
  mode: "discovery";
  callSummary?: CallSummary | null;
  headline: string;
  summary: string;
  scorecard: Scorecard;
  highlights: AuditHighlight[];
  missedFollowups: { prompt: string; rationale: string }[];
  recommendedNextQuestions: string[];
  planCoverage?: PlanCoverageEntry[] | null;
  classification?: Classification;
}

// ── Sales audit ──

export type MeddicStatus = "covered" | "partial" | "absent" | "not_yet_appropriate";

export interface MeddicElement {
  status: MeddicStatus;
  evidence: string;
  gap?: string;
}

/** MEDDPICC qualification coverage. Field order matches the methodology
 *  acronym (M-E-D-D-P-I-C-C) — the grid component iterates in this order.
 *  `paperProcess` and `competition` are MEDDPICC additions; legacy
 *  audits stored pre-migration may not include them, so make them
 *  optional and fall back to a default cell at render time. */
export interface MeddicCoverage {
  metrics: MeddicElement;
  economicBuyer: MeddicElement;
  decisionCriteria: MeddicElement;
  decisionProcess: MeddicElement;
  paperProcess?: MeddicElement;
  identifyPain: MeddicElement;
  champion: MeddicElement;
  competition?: MeddicElement;
}

export interface SalesQualityScorecard {
  founderTalkRatio: number;
  questionToStatementRatio: number;
  preliminariesShare: number;
  leadingQuestionRate: number;
}

export interface SpinFlow {
  situationQuestionCount: number;
  problemQuestionCount: number;
  implicationQuestionCount: number;
  needPayoffQuestionCount: number;
  skippedImplicationInstances: number;
  comment: string;
}

export interface CommitmentSecured {
  time: string | null;
  reputation: string | null;
  money: string | null;
  level: number;
  levelLabel: string;
}

export interface NextStepCaptured {
  captured: boolean;
  what: string | null;
  when: string | null;
  who: string | null;
}

export interface FollowupEmailContext {
  primaryMissedElement: string | null;
  suggestedFollowupType: string;
}

export interface SalesAudit {
  id: AuditId;
  sessionId: SessionId;
  createdAt: string;
  mode: "sales";
  callSummary?: CallSummary | null;
  headline: string;
  summary: string;
  callQualityScorecard: SalesQualityScorecard;
  meddicCoverage: MeddicCoverage;
  spinFlow: SpinFlow;
  commitmentSecured: CommitmentSecured;
  nextStepCaptured: NextStepCaptured;
  highlights: AuditHighlight[];
  recommendedNextQuestions: string[];
  followupEmailContext: FollowupEmailContext;
  planCoverage?: PlanCoverageEntry[] | null;
  classification?: Classification;
}

// ── Fundraising audit ──

export interface InvestorResponse {
  engagementTrajectory: string;
  specificQuestionsAsked: string[];
  concernsRaised: string[];
  dispositionRead: string;
  attributionCaveat?: string | null;
}

export interface BehavioralObservation {
  timestamp: string;
  observation: string;
  quote: string;
  recommendation?: string | null;
}

export interface UnvoicedConcern {
  concern: string;
  reasoning: string;
}

export interface FundraisingFollowupEmailContext {
  suggestedFollowupType: string;
  nextStepCaptured: boolean;
  objectionsToAddress: string[];
  specificMaterialsRequested: string[];
  meetingOutcomeRead: string;
}

export interface FundraisingAudit {
  id: AuditId;
  sessionId: SessionId;
  createdAt: string;
  mode: "fundraising";
  callSummary?: CallSummary | null;
  headline: string;
  investorResponse: InvestorResponse;
  behavioralObservations: BehavioralObservation[];
  unvoicedConcerns: UnvoicedConcern[];
  recommendedFollowupActions: string[];
  whatToDoDifferently: string[];
  highlights: AuditHighlight[];
  recommendedNextQuestions: string[];
  followupEmailContext: FundraisingFollowupEmailContext;
  planCoverage?: PlanCoverageEntry[] | null;
  classification?: Classification;
}

// ── Custom-mode audit ──

/** Universal vitals that mean the same thing in every mode — no Mom Test
 *  scorecard. `founderTalkRatio` is the share of talk time taken by the
 *  call-runner (the "founder"/user side); `questionCount` is how many
 *  questions they asked. */
export interface CustomVitals {
  founderTalkRatio: number;
  questionCount: number;
}

export type RuleHandling = "well" | "mixed" | "poorly" | "not_applicable";

/** One row of the custom audit's per-rule readout. The rule's `arose`
 *  flag gates `handling`: when `arose` is false, `handling` is
 *  "not_applicable" and `quote` is empty. */
export interface RuleAssessment {
  ruleId: string;
  ruleName: string;
  arose: boolean;
  handling: RuleHandling;
  note: string;
  quote: string;
}

export interface CustomAudit {
  id: AuditId;
  sessionId: SessionId;
  createdAt: string;
  mode: "custom";
  /** The custom mode's display label, surfaced in the report header. */
  modeLabel: string;
  callSummary?: CallSummary | null;
  headline: string;
  summary: string;
  vitals: CustomVitals;
  ruleAssessments: RuleAssessment[];
  highlights: AuditHighlight[];
  recommendedNextSteps: string[];
  /** Note-only for custom sessions: classification never reroutes an
   *  explicitly chosen rubric, but a strong mismatch surfaces a
   *  "Generate {X} report instead" affordance. */
  classification?: Classification;
}

// ── Post-call classification (Pass 2 report routing) ──

/** The end-of-call classification that routed this report. Present on
 *  flex audits natively and injected into methodology/custom audits;
 *  absent on audits generated before Pass 2. */
export interface Classification {
  callType:
    | "discovery"
    | "sales"
    | "fundraising"
    | "other"
    | "unclear"
    | "not_a_call";
  /** Human phrase for the frame, e.g. "vendor evaluation". */
  callTypeLabel: string;
  confidence: "low" | "medium" | "high";
  realCall: boolean;
  /** 1-2 sentences of classifier rationale. Local artifact only. */
  reasoning: string;
  /** Who was selling, when the classifier could tell — the direction fact
   *  behind the them-selling → "other" coercion. */
  sellingParty?: "you" | "them" | "neither";
  /** True when the user forced the frame via "Generate {X} report instead". */
  overridden?: boolean;
}

export type FlexFrame = "typed" | "structural" | "not_a_call";

/** Deterministic (Rust-computed) stats — context, never grades. */
export interface FlexVitals {
  talkRatio: number;
  userQuestionCount: number;
  counterpartQuestionCount: number;
  durationSec: number;
  /** Model-assessed; absent when it couldn't judge. */
  unansweredQuestionCount?: number;
}

export interface FlexObservation {
  timestamp: string;
  kind: "win" | "miss" | "neutral";
  headline: string;
  quote: string;
  commentary: string;
}

export interface FlexOpenLoop {
  text: string;
  resolved: boolean;
}

/** The confidence-degraded report shape (typed / structural / not-a-call
 *  frames). Carries NO rubric and NO numeric scores by design. */
export interface FlexAudit {
  id: AuditId;
  sessionId: SessionId;
  createdAt: string;
  mode: "flex";
  frame: FlexFrame;
  /** Present on the typed frame ("vendor evaluation"). */
  callTypeLabel?: string;
  callSummary?: CallSummary | null;
  headline: string;
  summary: string;
  vitals: FlexVitals;
  observations: FlexObservation[];
  openLoops?: FlexOpenLoop[];
  nextStepsAssessment?: string;
  recommendedNextSteps: string[];
  classification: Classification;
}

// ── Discriminated union ──

export type Audit =
  | DiscoveryAudit
  | SalesAudit
  | FundraisingAudit
  | CustomAudit
  | FlexAudit;


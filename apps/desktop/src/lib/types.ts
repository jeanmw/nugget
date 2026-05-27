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

export type SessionMode = "discovery" | "sales" | "fundraising";

export interface SessionSummary {
  id: SessionId;
  title: string;
  startedAt: string;
  endedAt: string | null;
  durationSec: number;
  status: string;
  mode: SessionMode;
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
}

export interface UtteranceRow {
  id: number;
  speaker: Speaker;
  text: string;
  tStart: number;
  tEnd: number;
  isFinal: boolean;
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
  emoji: string;
  text: string;
  evidenceQuote: string;
  tAnchor: number;
  createdAt: string;
  dismissed: boolean;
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
  mode: SessionMode;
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
}

// ── Discriminated union ──

export type Audit = DiscoveryAudit | SalesAudit | FundraisingAudit;

export interface SingleKeyStatus {
  set: boolean;
  hint: string | null;
}

/**
 * Only Deepgram still needs a desktop-held API key (for the streaming
 * transcription WebSocket). LLM provider keys live on the backend in
 * `provider_keys`; the desktop calls the backend proxy with its install
 * id and never sees those keys.
 */
export interface AllApiKeyStatus {
  deepgram: SingleKeyStatus;
}

export type ApiKeyProvider = keyof AllApiKeyStatus;

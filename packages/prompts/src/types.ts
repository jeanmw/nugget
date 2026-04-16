/**
 * Shared types for the Discovery prompt package.
 *
 * These describe the shape of the transcript window, speaker-time stats, and
 * founder context that the prompt layers consume, plus the fixture shape used
 * by the eval harness. The runtime output contracts live in `schemas.ts`.
 */

export type Speaker = "founder" | "prospect" | "unknown";

export interface Utterance {
  speaker: Speaker;
  /** seconds from session start */
  t_start: number;
  /** seconds from session start */
  t_end: number;
  text: string;
}

export type Transcript = readonly Utterance[];

export interface SpeakerTimeStats {
  founder_seconds: number;
  prospect_seconds: number;
  /** 0..1 — fraction of spoken time the founder held */
  founder_ratio: number;
  /** seconds since the last prospect utterance ended */
  seconds_since_last_prospect_turn: number;
}

export interface FounderContext {
  /** one-line product description the founder wrote at onboarding */
  product: string;
  /** what the founder said they wanted out of this specific call */
  goal_for_call: string;
  /** optional hypothesis they're testing this call */
  hypothesis?: string;
}

export interface RecentNudge {
  rule: MomTestRule;
  text: string;
  /** seconds from session start when the nudge fired */
  fired_at: number;
}

export type MomTestRule =
  | "accepting_hypothetical"
  | "accepting_compliment"
  | "leading_question"
  | "pitching_instead_of_exploring"
  | "dominating_speaker_time"
  | "missing_concrete_next_step"
  | "missing_past_behavior_question";

export interface LiveUserMessageInput {
  rolling_window: Transcript;
  speaker_time_stats: SpeakerTimeStats;
  recent_nudges: readonly RecentNudge[];
  founder_context: FounderContext;
}

export interface AuditUserMessageInput {
  transcript: Transcript;
  founder_context: FounderContext;
  live_nudges_fired: readonly RecentNudge[];
  /** total call duration in seconds */
  duration_seconds: number;
}

/**
 * Labeled-fixture shape for the eval harness. One per JSON file in
 * `src/fixtures/`. A fixture can optionally carry a `mock_response` — the
 * MockProvider returns it verbatim so the eval pipeline is end-to-end
 * runnable without a real model.
 */
export interface Fixture {
  id: string;
  description: string;
  transcript: Utterance[];
  founder_context: FounderContext;
  /** flags the eval expects a correctly-behaving model to raise */
  expected_flags: ExpectedFlag[];
  /** optional pre-baked model response used by MockProvider */
  mock_response?: {
    live_nudge?: unknown;
    post_audit?: unknown;
  };
}

export interface ExpectedFlag {
  rule: MomTestRule;
  severity: "critical" | "warning" | "info";
  /** a substring that must appear in the flagged quote */
  quote_substring: string;
}

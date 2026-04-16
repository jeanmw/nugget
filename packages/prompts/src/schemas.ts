/**
 * Runtime output contracts for both prompt layers.
 *
 * These Zod schemas are the single source of truth for what a valid model
 * response looks like. Providers can also consume the JSON-schema forms
 * exported at the bottom via `zod-to-json-schema` — useful for passing to
 * Anthropic's tool_use / OpenAI's response_format / Gemini's JSON mode.
 */

import { z } from "zod";
import { zodToJsonSchema } from "zod-to-json-schema";

export const MomTestRuleSchema = z.enum([
  "accepting_hypothetical",
  "accepting_compliment",
  "leading_question",
  "pitching_instead_of_exploring",
  "dominating_speaker_time",
  "missing_concrete_next_step",
  "missing_past_behavior_question",
]);

export type MomTestRuleName = z.infer<typeof MomTestRuleSchema>;

/* ---------------------------------------------------------------------------
 * Live nudge layer
 * -------------------------------------------------------------------------*/

export const LiveNudgeObjectSchema = z.object({
  emoji: z.string().min(1).max(4),
  /** target ~6 words; we enforce ≤60 chars as a soft ceiling */
  text: z.string().min(1).max(60),
  severity: z.literal("critical"),
  rule: MomTestRuleSchema,
  /** verbatim transcript quote that triggered the flag */
  evidence_quote: z.string().min(1),
  /** alternative reading of the same quote — required, not optional */
  counter_interpretation: z.string().min(1),
  /** why the flag reading beats the counter-interpretation */
  why_this_over_counter: z.string().min(1),
});

/**
 * The live layer emits either `null` (no critical violation, stay silent)
 * or a single nudge. Silence is the default.
 */
export const LiveNudgeSchema = z.union([z.null(), LiveNudgeObjectSchema]);

export type LiveNudge = z.infer<typeof LiveNudgeSchema>;
export type LiveNudgeObject = z.infer<typeof LiveNudgeObjectSchema>;

/* ---------------------------------------------------------------------------
 * Post-call audit layer
 * -------------------------------------------------------------------------*/

export const FlaggedMomentSchema = z.object({
  /** seconds from session start */
  t_start: z.number().nonnegative(),
  /** verbatim transcript quote */
  quote: z.string().min(1),
  /** why this is a Mom Test violation — 1–2 sentences */
  reason: z.string().min(1),
  /** alternative reading — required */
  counter_interpretation: z.string().min(1),
  severity: z.enum(["critical", "warning", "info"]),
});

export const RuleScoreSchema = z.object({
  /** 0–100, higher is better adherence to the rule */
  score: z.number().int().min(0).max(100),
  flagged_moments: z.array(FlaggedMomentSchema),
  /** one-sentence summary shown to the founder */
  summary: z.string().min(1),
});

export const ValidationScorecardSchema = z.object({
  /** 3–5 sentence narrative from a trusted advisor, not a critic */
  narrative: z.string().min(1),
  /** up to 5 concrete signals the founder DID gather */
  concrete_signals: z.array(z.string().min(1)).max(5),
  /** up to 3 risks the founder should probe on the next call */
  risks: z.array(z.string().min(1)).max(3),
});

export const PostAuditSchema = z.object({
  per_rule: z.object({
    talk_about_their_life: RuleScoreSchema,
    ask_about_the_past: RuleScoreSchema,
    talk_less_listen_more: RuleScoreSchema,
  }),
  speaker_time: z.object({
    founder_ratio: z.number().min(0).max(1),
    prospect_ratio: z.number().min(0).max(1),
    note: z.string().min(1),
  }),
  concrete_signals_gathered: z.number().int().nonnegative(),
  hypotheticals_accepted: z.number().int().nonnegative(),
  missed_questions: z.array(z.string().min(1)),
  committed_next_steps: z.array(
    z.object({
      description: z.string().min(1),
      /** who owes what, e.g. "prospect will send ICP doc by Friday" */
      owner: z.enum(["founder", "prospect", "both"]),
      strength: z.enum(["strong", "weak", "absent"]),
    }),
  ),
  validation_scorecard: ValidationScorecardSchema,
});

export type PostAudit = z.infer<typeof PostAuditSchema>;
export type FlaggedMoment = z.infer<typeof FlaggedMomentSchema>;
export type RuleScore = z.infer<typeof RuleScoreSchema>;
export type ValidationScorecard = z.infer<typeof ValidationScorecardSchema>;

/* ---------------------------------------------------------------------------
 * JSON schema exports for provider SDKs
 * -------------------------------------------------------------------------*/

export const LiveNudgeJsonSchema = zodToJsonSchema(LiveNudgeSchema, {
  name: "LiveNudge",
  $refStrategy: "none",
}) as Record<string, unknown>;

export const PostAuditJsonSchema = zodToJsonSchema(PostAuditSchema, {
  name: "PostAudit",
  $refStrategy: "none",
}) as Record<string, unknown>;

/**
 * Precision / recall scorer — compares the rules the model flagged on each
 * fixture against the rules the fixture says it should have flagged.
 *
 * Per-rule precision/recall: TP is a fixture where both the model and the
 * fixture agree the rule applies, FP is where the model raised it but the
 * fixture didn't expect it, FN is where the fixture expected it but the model
 * missed it. This matches the cheap per-rule metric we use in the editing
 * workflow described in docs/PROMPTS.md.
 */

import type { Fixture, MomTestRule } from "../types.js";

export interface RuleStats {
  tp: number;
  fp: number;
  fn: number;
  precision: number;
  recall: number;
}

export interface RunScore {
  per_rule: Record<MomTestRule, RuleStats>;
  overall: { precision: number; recall: number; tp: number; fp: number; fn: number };
}

const ALL_RULES: MomTestRule[] = [
  "accepting_hypothetical",
  "accepting_compliment",
  "leading_question",
  "pitching_instead_of_exploring",
  "dominating_speaker_time",
  "missing_concrete_next_step",
  "missing_past_behavior_question",
];

function empty(): RuleStats {
  return { tp: 0, fp: 0, fn: 0, precision: 0, recall: 0 };
}

function finalize(s: RuleStats): RuleStats {
  const p = s.tp + s.fp === 0 ? 1 : s.tp / (s.tp + s.fp);
  const r = s.tp + s.fn === 0 ? 1 : s.tp / (s.tp + s.fn);
  return { ...s, precision: p, recall: r };
}

export function scoreRun(
  observations: Array<{
    fixture: Fixture;
    flags: Array<{ rule: string; quote: string }>;
  }>,
): RunScore {
  const per_rule: Record<MomTestRule, RuleStats> = Object.fromEntries(
    ALL_RULES.map((r) => [r, empty()]),
  ) as Record<MomTestRule, RuleStats>;

  for (const obs of observations) {
    const expectedRules = new Set(obs.fixture.expected_flags.map((f) => f.rule));
    const actualRules = new Set(
      obs.flags
        .map((f) => f.rule)
        .filter((r): r is MomTestRule =>
          (ALL_RULES as string[]).includes(r),
        ),
    );

    for (const rule of ALL_RULES) {
      const expected = expectedRules.has(rule);
      const actual = actualRules.has(rule);
      if (expected && actual) per_rule[rule].tp += 1;
      else if (!expected && actual) per_rule[rule].fp += 1;
      else if (expected && !actual) per_rule[rule].fn += 1;
    }
  }

  let tp = 0;
  let fp = 0;
  let fn = 0;
  for (const rule of ALL_RULES) {
    per_rule[rule] = finalize(per_rule[rule]);
    tp += per_rule[rule].tp;
    fp += per_rule[rule].fp;
    fn += per_rule[rule].fn;
  }

  const precision = tp + fp === 0 ? 1 : tp / (tp + fp);
  const recall = tp + fn === 0 ? 1 : tp / (tp + fn);

  return { per_rule, overall: { precision, recall, tp, fp, fn } };
}

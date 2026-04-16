/**
 * Post-audit eval entry point.
 *
 *   pnpm eval:audit
 *
 * Wires the post_audit prompt to a MockProvider and prints a scorecard.
 */

import {
  PostAuditSchema,
  type PostAudit,
  type MomTestRuleName,
  type RuleScore,
} from "../schemas.js";
import { postAuditPrompt } from "../post_audit/index.js";
import type { AuditUserMessageInput, Fixture, MomTestRule } from "../types.js";
import {
  MockProvider,
  loadFixtures,
  printEvalResult,
  relPath,
  runEval,
  type PromptUnderTest,
} from "./runner.js";

function fixtureToAuditInput(fixture: Fixture): AuditUserMessageInput {
  const lastT =
    fixture.transcript.length === 0
      ? 0
      : (fixture.transcript[fixture.transcript.length - 1]?.t_end ?? 0);
  return {
    transcript: fixture.transcript,
    founder_context: fixture.founder_context,
    live_nudges_fired: [],
    duration_seconds: Math.ceil(lastT),
  };
}

/**
 * Post-audit output doesn't carry a flat `rule` field — we have to map the
 * structured per-rule arrays back to the MomTestRule enum by looking at the
 * reason text and the `hypotheticals_accepted` counter. For the mock-driven
 * pipeline this is good enough; real providers will be judged on the parsed
 * output directly.
 */
function extractAuditFlags(
  parsed: PostAudit,
): Array<{ rule: string; quote: string }> {
  const out: Array<{ rule: string; quote: string }> = [];

  const ruleBuckets: Array<[keyof PostAudit["per_rule"], MomTestRule[]]> = [
    [
      "talk_about_their_life",
      ["pitching_instead_of_exploring", "leading_question", "accepting_compliment"],
    ],
    [
      "ask_about_the_past",
      [
        "accepting_hypothetical",
        "missing_past_behavior_question",
        "missing_concrete_next_step",
      ],
    ],
    ["talk_less_listen_more", ["dominating_speaker_time"]],
  ];

  for (const [ruleGroup, candidates] of ruleBuckets) {
    const group = parsed.per_rule[ruleGroup];
    for (const m of group.flagged_moments) {
      const lower = m.reason.toLowerCase() + " " + m.quote.toLowerCase();
      const matched = candidates.find((c) => lower.includes(c.replace(/_/g, " ")));
      out.push({
        rule: (matched ?? candidates[0]!) satisfies MomTestRuleName,
        quote: m.quote,
      });
    }
  }

  if (parsed.hypotheticals_accepted > 0) {
    out.push({ rule: "accepting_hypothetical", quote: "" });
  }
  if (parsed.speaker_time.founder_ratio > 0.6) {
    out.push({ rule: "dominating_speaker_time", quote: "" });
  }
  if (parsed.committed_next_steps.length === 0) {
    out.push({ rule: "missing_concrete_next_step", quote: "" });
  }

  return out;
}

const prompt: PromptUnderTest<typeof PostAuditSchema> = {
  id: "post_audit",
  system: postAuditPrompt.system,
  schema: postAuditPrompt.schema,
  jsonSchema: postAuditPrompt.jsonSchema,
  buildUser(fixture: Fixture): string {
    return postAuditPrompt.build(fixtureToAuditInput(fixture)).user;
  },
  pickMockResponse(fixture: Fixture): unknown {
    return fixture.mock_response?.post_audit ?? defaultEmptyAudit();
  },
  extractFlags(parsed: PostAudit): Array<{ rule: string; quote: string }> {
    return extractAuditFlags(parsed);
  },
};

function defaultEmptyAudit(): PostAudit {
  const emptyRule: RuleScore = {
    score: 100,
    flagged_moments: [],
    summary: "No data — MockProvider fallback.",
  };
  return {
    per_rule: {
      talk_about_their_life: emptyRule,
      ask_about_the_past: emptyRule,
      talk_less_listen_more: emptyRule,
    },
    speaker_time: {
      founder_ratio: 0.4,
      prospect_ratio: 0.6,
      note: "MockProvider fallback",
    },
    concrete_signals_gathered: 0,
    hypotheticals_accepted: 0,
    missed_questions: [],
    committed_next_steps: [
      {
        description: "MockProvider placeholder next step",
        owner: "both",
        strength: "weak",
      },
    ],
    validation_scorecard: {
      narrative:
        "MockProvider fallback — run this eval against a real provider for meaningful output.",
      concrete_signals: [],
      risks: [],
    },
  };
}

async function main(): Promise<void> {
  const fixturesDir = relPath(import.meta.url, "../fixtures");
  const fixtures = loadFixtures(fixturesDir);
  const responses = new Map<string, unknown>();
  for (const f of fixtures) {
    responses.set(f.id, prompt.pickMockResponse(f));
  }
  const provider = new MockProvider(responses, defaultEmptyAudit());

  const result = await runEval({
    prompt,
    provider,
    fixturesDir,
  });

  printEvalResult(result);
}

main().catch((err: unknown) => {
  process.stderr.write(`eval:audit failed: ${String(err)}\n`);
  process.exit(1);
});

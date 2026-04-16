/**
 * Live nudge eval entry point.
 *
 *   pnpm eval:live
 *
 * Wires the live_nudge prompt to a MockProvider and prints a scorecard.
 * MockProvider reads canned responses off the fixture's `mock_response.live_nudge`
 * field, so the pipeline is runnable without a real model. Actual numbers
 * require a real provider (see runner.ts TODO).
 */

import {
  LiveNudgeSchema,
  type LiveNudge,
  type MomTestRuleName,
} from "../schemas.js";
import { liveNudgePrompt } from "../live_nudge/index.js";
import type { Fixture, LiveUserMessageInput } from "../types.js";
import {
  MockProvider,
  loadFixtures,
  printEvalResult,
  relPath,
  runEval,
  type PromptUnderTest,
} from "./runner.js";

function fixtureToLiveInput(fixture: Fixture): LiveUserMessageInput {
  const windowSeconds = 60;
  const lastT =
    fixture.transcript.length === 0
      ? 0
      : (fixture.transcript[fixture.transcript.length - 1]?.t_end ?? 0);
  const cutoff = Math.max(0, lastT - windowSeconds);
  const rolling = fixture.transcript.filter((u) => u.t_end >= cutoff);

  let founderSec = 0;
  let prospectSec = 0;
  for (const u of fixture.transcript) {
    const dur = Math.max(0, u.t_end - u.t_start);
    if (u.speaker === "founder") founderSec += dur;
    else if (u.speaker === "prospect") prospectSec += dur;
  }
  const total = founderSec + prospectSec;
  const founderRatio = total === 0 ? 0 : founderSec / total;

  const lastProspect = [...fixture.transcript]
    .reverse()
    .find((u) => u.speaker === "prospect");
  const secondsSinceLastProspect =
    lastProspect === undefined ? lastT : Math.max(0, lastT - lastProspect.t_end);

  return {
    rolling_window: rolling,
    speaker_time_stats: {
      founder_seconds: founderSec,
      prospect_seconds: prospectSec,
      founder_ratio: founderRatio,
      seconds_since_last_prospect_turn: secondsSinceLastProspect,
    },
    recent_nudges: [],
    founder_context: fixture.founder_context,
  };
}

const prompt: PromptUnderTest<typeof LiveNudgeSchema> = {
  id: "live_nudge",
  system: liveNudgePrompt.system,
  schema: liveNudgePrompt.schema,
  jsonSchema: liveNudgePrompt.jsonSchema,
  buildUser(fixture: Fixture): string {
    return liveNudgePrompt.build(fixtureToLiveInput(fixture)).user;
  },
  pickMockResponse(fixture: Fixture): unknown {
    return fixture.mock_response?.live_nudge ?? null;
  },
  extractFlags(parsed: LiveNudge): Array<{ rule: string; quote: string }> {
    if (parsed === null) return [];
    return [
      {
        rule: parsed.rule satisfies MomTestRuleName,
        quote: parsed.evidence_quote,
      },
    ];
  },
};

async function main(): Promise<void> {
  const fixturesDir = relPath(import.meta.url, "../fixtures");
  const fixtures = loadFixtures(fixturesDir);
  const responses = new Map<string, unknown>();
  for (const f of fixtures) {
    responses.set(f.id, prompt.pickMockResponse(f));
  }
  const provider = new MockProvider(responses, null);

  const result = await runEval({
    prompt,
    provider,
    fixturesDir,
  });

  printEvalResult(result);
}

main().catch((err: unknown) => {
  process.stderr.write(`eval:live failed: ${String(err)}\n`);
  process.exit(1);
});

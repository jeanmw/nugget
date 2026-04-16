/**
 * Eval runner — provider-agnostic scaffolding for running prompts against
 * labeled fixtures and scoring the result.
 *
 * This package intentionally does NOT depend on any LLM SDK. To run the eval
 * against a real provider (Anthropic, OpenAI, Gemini), implement the
 * `Provider` interface in a separate script and call `runEval` with it.
 *
 * TODO: real-provider script lives at a TBD path outside this package. A
 * reference skeleton:
 *
 *   class AnthropicProvider implements Provider {
 *     constructor(private sdk: Anthropic, private model: string) {}
 *     async complete_json(system, user, jsonSchema) {
 *       const res = await this.sdk.messages.create({
 *         model: this.model,
 *         system,
 *         messages: [{ role: 'user', content: user }],
 *         tools: [{ name: 'emit', input_schema: jsonSchema, ... }],
 *         tool_choice: { type: 'tool', name: 'emit' },
 *         max_tokens: 2048,
 *       });
 *       return (res.content.find(c => c.type === 'tool_use') as any).input;
 *     }
 *   }
 */

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import type { z, ZodTypeAny } from "zod";
import type { Fixture } from "../types.js";
import { scoreRun, type RunScore } from "./scorer.js";

export interface Provider {
  /**
   * Call the underlying model and return the parsed JSON value. Throw on
   * provider errors; return the raw parsed payload (pre-Zod validation) on
   * success.
   */
  complete_json(
    system: string,
    user: string,
    jsonSchema: Record<string, unknown>,
  ): Promise<unknown>;
}

/**
 * MockProvider — returns the `mock_response` payload baked into the fixture
 * file (if any), otherwise returns `null` for live_nudge and an empty audit
 * for post_audit. Keeps the eval pipeline end-to-end runnable without a
 * real model.
 */
export class MockProvider implements Provider {
  constructor(
    private readonly responsesByFixture: Map<string, unknown>,
    private readonly fallback: unknown,
  ) {}

  async complete_json(
    _system: string,
    user: string,
    _jsonSchema: Record<string, unknown>,
  ): Promise<unknown> {
    // Very crude: grab the fixture id from the user message. The eval runner
    // injects `<fixture_id>...</fixture_id>` markers so MockProvider can find
    // the right canned response without coupling to a real model.
    const match = user.match(/<fixture_id>([^<]+)<\/fixture_id>/);
    if (match && this.responsesByFixture.has(match[1]!)) {
      return this.responsesByFixture.get(match[1]!);
    }
    return this.fallback;
  }
}

/**
 * StdoutProvider — prints the composed prompt instead of calling a model.
 * Useful when a human wants to eyeball what's actually being sent.
 */
export class StdoutProvider implements Provider {
  async complete_json(
    system: string,
    user: string,
    _jsonSchema: Record<string, unknown>,
  ): Promise<unknown> {
    process.stdout.write("--- SYSTEM ---\n");
    process.stdout.write(system + "\n");
    process.stdout.write("--- USER ---\n");
    process.stdout.write(user + "\n");
    process.stdout.write("--- END ---\n\n");
    return null;
  }
}

export interface PromptUnderTest<TSchema extends ZodTypeAny> {
  id: "live_nudge" | "post_audit";
  system: string;
  schema: TSchema;
  jsonSchema: Record<string, unknown>;
  /** builds the user message from a fixture */
  buildUser(fixture: Fixture): string;
  /** pulls the appropriate mock response off the fixture */
  pickMockResponse(fixture: Fixture): unknown;
  /** extracts rule-level flags from a (Zod-parsed) model output */
  extractFlags(parsed: z.infer<TSchema>): Array<{ rule: string; quote: string }>;
}

export interface RunEvalArgs<TSchema extends ZodTypeAny> {
  prompt: PromptUnderTest<TSchema>;
  provider: Provider;
  fixturesDir: string;
}

export interface EvalResult {
  prompt_id: string;
  per_fixture: Array<{
    fixture_id: string;
    passed: boolean;
    notes: string[];
  }>;
  scorecard: RunScore;
}

export function loadFixtures(dir: string): Fixture[] {
  const files = readdirSync(dir).filter((f) => f.endsWith(".json"));
  return files
    .sort()
    .map((f) => JSON.parse(readFileSync(join(dir, f), "utf8")) as Fixture);
}

export async function runEval<TSchema extends ZodTypeAny>(
  args: RunEvalArgs<TSchema>,
): Promise<EvalResult> {
  const fixtures = loadFixtures(args.fixturesDir);
  const perFixture: EvalResult["per_fixture"] = [];

  const observations: Array<{
    fixture: Fixture;
    flags: Array<{ rule: string; quote: string }>;
  }> = [];

  for (const fixture of fixtures) {
    const user =
      `<fixture_id>${fixture.id}</fixture_id>\n` +
      args.prompt.buildUser(fixture);

    let raw: unknown;
    try {
      raw = await args.provider.complete_json(
        args.prompt.system,
        user,
        args.prompt.jsonSchema,
      );
    } catch (err) {
      perFixture.push({
        fixture_id: fixture.id,
        passed: false,
        notes: [`provider threw: ${(err as Error).message}`],
      });
      observations.push({ fixture, flags: [] });
      continue;
    }

    const parseResult = args.prompt.schema.safeParse(raw);
    if (!parseResult.success) {
      perFixture.push({
        fixture_id: fixture.id,
        passed: false,
        notes: [
          `schema validation failed: ${parseResult.error.issues
            .map((i) => `${i.path.join(".")}: ${i.message}`)
            .join("; ")}`,
        ],
      });
      observations.push({ fixture, flags: [] });
      continue;
    }

    const flags = args.prompt.extractFlags(parseResult.data);
    observations.push({ fixture, flags });
    perFixture.push({
      fixture_id: fixture.id,
      passed: true,
      notes: [`model raised ${flags.length} flag(s)`],
    });
  }

  const scorecard = scoreRun(observations);

  return {
    prompt_id: args.prompt.id,
    per_fixture: perFixture,
    scorecard,
  };
}

export function printEvalResult(result: EvalResult): void {
  const out = process.stdout;
  out.write(`\n=== Eval: ${result.prompt_id} ===\n\n`);

  for (const row of result.per_fixture) {
    const mark = row.passed ? "PASS" : "FAIL";
    out.write(`[${mark}] ${row.fixture_id}\n`);
    for (const n of row.notes) {
      out.write(`       ${n}\n`);
    }
  }

  out.write("\n--- Scorecard (per rule) ---\n");
  for (const [rule, s] of Object.entries(result.scorecard.per_rule)) {
    out.write(
      `  ${rule.padEnd(34)}  precision=${s.precision.toFixed(2)}  recall=${s.recall.toFixed(2)}  (tp=${s.tp}, fp=${s.fp}, fn=${s.fn})\n`,
    );
  }
  out.write(
    `  ${"OVERALL".padEnd(34)}  precision=${result.scorecard.overall.precision.toFixed(2)}  recall=${result.scorecard.overall.recall.toFixed(2)}\n\n`,
  );

  out.write(
    "NOTE: MockProvider responses are canned, so these numbers only test the pipeline.\n" +
      "      Run the eval against a real provider to get meaningful precision/recall.\n\n",
  );
}

/** Resolves a sibling path relative to the caller's `import.meta.url`. */
export function relPath(metaUrl: string, rel: string): string {
  return fileURLToPath(new URL(rel, metaUrl));
}

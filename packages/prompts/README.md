# @discovery/prompts

The Mom Test prompt package for Discovery. Houses both prompt layers, the
shared type/schema definitions, and a tiny eval harness that can be pointed at
any model provider via a small interface.

This package is the single source of truth for prompts. The Rust desktop
backend and the Hono thin backend both import from here — never inline a
prompt anywhere else. See `docs/PROMPTS.md` at the repo root for the editing
workflow.

## Layout

```
src/
├── index.ts              barrel export
├── schemas.ts            Zod schemas + zod-to-json-schema exports
├── types.ts              Transcript, Utterance, Context, Fixture types
├── live_nudge/
│   ├── system.md.ts      live coach system prompt (~12s loop)
│   ├── user_template.md.ts
│   ├── version.json
│   └── index.ts          build() that composes system + user + schema
├── post_audit/
│   ├── system.md.ts      post-call Methodology Audit system prompt
│   ├── user_template.md.ts
│   ├── version.json
│   └── index.ts
├── eval/
│   ├── runner.ts         fixture loader + provider-agnostic runner
│   ├── scorer.ts         precision / recall per Mom Test rule
│   ├── run-live.ts       wires the runner to the live_nudge prompt
│   └── run-audit.ts      wires the runner to the post_audit prompt
└── fixtures/
    ├── accepts-hypothetical-01.json
    ├── dominates-speaker-time-01.json
    ├── leads-the-witness-01.json
    └── good-discovery-01.json
```

## Three load-bearing patterns

The prompts in this package fight LLM agreeability bias with three patterns
that must not be removed in refactors. All three appear as explicit numbered
rules inside the system prompts themselves — grep for `LOAD-BEARING` to find
them.

### 1. Skepticism framing

The system prompt tells the model its job is to *catch false positives*, not
celebrate signal. Without it, the model will pronounce every call successful
and flag nothing.

### 2. Evidence requirement

Every flag must cite a verbatim transcript quote as `evidence_quote`. No
evidence, no flag.

### 3. Counter-interpretation requirement

Before confirming a flag, the model must articulate one alternative reading
of the same quote and explain why the flag interpretation is still more
likely. This is the single biggest lever against agreeability bias because
it forces the model to argue against itself before committing.

## Running the eval

```bash
pnpm eval:live    # run live_nudge eval set against MockProvider
pnpm eval:audit   # run post_audit eval set against MockProvider
```

Both scripts load every JSON fixture in `src/fixtures/`, run the chosen
prompt against a `MockProvider` (which returns canned `mock_response`
payloads written into the fixture file), and print a precision/recall
scorecard per Mom Test rule.

To run the eval against a real model provider (Anthropic, OpenAI, Google),
implement the `Provider` interface in `src/eval/runner.ts` in a separate
script and call `runEval` with it. The provider interface is intentionally
tiny:

```ts
interface Provider {
  complete_json(
    system: string,
    user: string,
    jsonSchema: Record<string, unknown>,
  ): Promise<unknown>;
}
```

This keeps `@discovery/prompts` free of model-SDK dependencies — the package
can be imported from Node, the Hono backend, or transpiled for any JS runtime
without dragging in anthropic/openai SDKs.

## Editing a prompt

1. Edit `live_nudge/system.md.ts` or `post_audit/system.md.ts`.
2. Bump `version.json` in the same folder and add a changelog line.
3. Run `pnpm eval:live` or `pnpm eval:audit` against a real provider.
4. If precision or recall regresses on any rule by >5 points, either revert
   or add a fixture that justifies the change.
5. Commit the prompt edit + version bump + any new fixture in one commit.

Full workflow in `docs/PROMPTS.md`.

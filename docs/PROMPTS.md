# Prompt editing workflow

Every Mom Test prompt in Discovery lives in `packages/prompts/`. This doc explains how to change one safely.

## Where prompts live

```
packages/prompts/
├── live_nudge/
│   ├── system.md.ts       # Mom Test rules, skepticism framing, output schema
│   ├── user_template.md.ts # Rolling window + stats + recent nudges
│   └── version.json       # Prompt version — bumped on every edit
├── post_audit/
│   ├── system.md.ts
│   ├── user_template.md.ts
│   └── version.json
├── fixtures/              # Labeled transcripts used for eval
└── eval/                  # Eval runner
```

Prompts are TypeScript template files (`.md.ts`) so they can interpolate config (current speaker-time, rolling window length, founder context) while still reading as markdown in the editor.

## Editing a prompt

1. **Edit the template.** Only change `system.md.ts` or `user_template.md.ts` — never inline a prompt in desktop or backend code.
2. **Bump the version.** Open `packages/prompts/<layer>/version.json` and increment the version. Write a one-sentence changelog entry explaining what changed and why.
3. **Run the eval locally.**
   ```bash
   pnpm eval:live    # for live_nudge changes
   pnpm eval:audit   # for post_audit changes
   ```
   The eval runs the new prompt against every labeled fixture and reports precision/recall per Mom Test rule.
4. **Check for regressions.** If precision or recall drops on any rule by more than 5 points, either fix the prompt or add a counter-example fixture that justifies the change.
5. **Commit.** Bundle the prompt edit, the version bump, and any new fixtures into a single commit with a clear message. Conventional commit prefix: `feat(prompts):` or `fix(prompts):`.

## Hard constraints

The Mom Test prompts rely on three load-bearing patterns that must not be removed in simplification refactors:

### 1. Skepticism framing

The system prompt explicitly instructs the model that its job is to *catch false positives*, not celebrate signal. LLMs default to agreeable, and agreeable is the exact failure mode the Mom Test is designed to prevent. If you strip the skepticism framing, the model will flag nothing and pronounce every call successful.

### 2. Evidence requirement

Every flag the model raises must cite a transcript quote as `evidence_quote` in the output. This forces the model to ground its claims in actual conversation, not vibes. If a flag has no evidence, it's not a flag.

### 3. Counter-interpretation requirement

Before confirming a flag, the model must propose one alternative reading of the same quote and explain why the flag interpretation is still more likely. This is the single biggest lever against agreeability bias — it forces the model to argue against itself before committing.

Removing any of these three will break the prompt in ways the eval set is designed to catch. Don't.

## Adding a new fixture

Fixtures live in `packages/prompts/fixtures/`. Each fixture is a JSON file with:

```json
{
  "id": "accepts-hypothetical-01",
  "description": "Founder accepts 'I would totally pay for that' as signal",
  "transcript": [
    { "speaker": "founder", "text": "..." },
    { "speaker": "prospect", "text": "..." }
  ],
  "expected_flags": [
    {
      "rule": "accepting_hypotheticals",
      "severity": "critical",
      "quote_substring": "I would totally pay"
    }
  ]
}
```

Run the eval after adding a fixture to make sure the prompt still handles it correctly.

## When in doubt

- Read `packages/prompts/live_nudge/system.md.ts` end-to-end before editing. It's long for a reason.
- If you're not sure whether a change will regress, write the fixture first, watch the eval fail, then edit the prompt to make it pass.
- When the eval says the prompt got better but your gut says it got worse, trust your gut and write a fixture that captures what you noticed.

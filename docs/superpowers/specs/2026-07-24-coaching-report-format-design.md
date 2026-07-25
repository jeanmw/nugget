# Coaching report format v2 + pinned ask bar

**Date:** 2026-07-24
**Branch:** `feat/report-format-v2` (off `main`)
**Status:** design approved, pending implementation plan

## Problem

Two complaints from dogfooding, both about delivery rather than substance.

**The report is a wall of text.** The analysis is good — the directness is right, the
observations land. But it arrives as long prose the reader has to mine. Measured against
real stored audits:

| Field | Actual size |
|---|---|
| `headline` | 36–40 words |
| `summary` | 1,853–2,081 chars (7–9 bullets, ~30 words each) |
| `highlights[].commentary` | 47–76 words each |
| `recommendedNextSteps[]` | 34–53 words each |
| `observations[].headline` (flex) | 12–19 words |
| `highlights[].headline` (custom) | 3–8 words |

The root cause is **redundancy, not any single long field**: `summary` restates what
`highlights[].commentary` already says, in a different register. The report tells you
everything twice. Secondary cause: headline length is inconsistent across the five audit
modules, so the same UI reads differently depending on which coach ran.

**Asking is buried.** The ask surface is a slide-in panel behind a right-edge tab (live)
or a collapsible right rail (review). The rail's other contents duplicate what is already
on the page. Ask history exists but is hard to reach, and there is no single obvious place
to ask a question about the call.

## Non-goals

- Changing what the audit *analyzes*. The methodology, the skepticism framing, the
  evidence requirement, the mode-specific rubrics all stay exactly as they are.
- Adding new analysis fields. (One optional extraction is scoped in Phase 4; it surfaces
  content the model already produces, and it is explicitly cuttable.)
- Touching the Summary tab. It stays as-is.
- Touching the pill's inline ask.
- Adding scores or a rubric to flex. That invariant does not bend.

## Design

### Principle: no field renders as a paragraph, anywhere

This applies to the Deeper report too, not only the digest — otherwise the wall of text
just relocates. Every prose field in all five modes becomes bullets or a single short
line.

Current prose offenders:

| Mode | Prose fields |
|---|---|
| Discovery | `summary`, `highlights[].commentary`, `missedFollowups[].rationale` |
| Sales | `summary`, `meddicCoverage[].evidence` + `.gap`, `spinFlow.comment` |
| Fundraising | `investorResponse.engagementTrajectory` + `.dispositionRead`, `behavioralObservations[].observation`, `unvoicedConcerns[].reasoning` |
| Custom | `summary`, `ruleAssessments[].note` |
| Flex | `summary`, `observations[].commentary`, `nextStepsAssessment` |

Enforced twice over: prompt-level instruction plus word caps in all five audit modules,
and a shared renderer with no prose fallback branch to regress into.

### The digest

The Coaching report tab opens with a scannable digest built **entirely from fields that
already exist in all five audit shapes**. No schema change in Phases 1–3.

```
BIG PICTURE
You got real evidence on the billing pain but never
tested whether they'd pay for it.

── WHAT YOU DID WELL ──────────────────────────────
● You anchored on a real past incident instead of
  asking if it's a problem.
    "we lost two days in March re-keying it"
● You let the silence sit after the pricing question.
    "…yeah, I guess we'd have to justify it"

── WHAT TO IMPROVE ────────────────────────────────
● You took a hypothetical as proof of demand.
    "yeah we'd definitely pay for that"
● You pitched before you understood the workaround.
    "so what we've built is —"

── ASK NEXT TIME ──────────────────────────────────
① "Walk me through the last time this broke."
● "Who else had to sign off on that?"

▸ Deeper report
```

Per-block sourcing and caps:

| Block | Source | Today | Cap |
|---|---|---|---|
| Big picture | `headline` | 36–40 words | ≤25 words |
| What you did well | `highlights` / `observations` where `kind == "win"` → `headline` + `quote` | 3–19 words | 10–14 words, full sentence |
| What to improve | same, `kind == "miss"` | 3–19 words | 10–14 words, full sentence |
| Ask next time | `recommendedNextQuestions` (discovery/sales/fundraising) or `recommendedNextSteps` (custom/flex) | 34–53 words | ≤15 words, action first |

`commentary` is retained and good — it is simply not *first*. It expands beneath its
bullet on click, as 1–2 bullets (never a compressed paragraph).

`summary` moves into the Deeper report wholesale. It is the duplicate and the single
largest text block on the page.

**"What you could improve on" and "key coaching moments" are one block, not two.** A miss
and a coaching moment are the same event; splitting them says the same thing twice with
different verbs. Each improvement bullet carries the critique, the quote, and (Phase 4)
the replacement line.

**No "Focus for next call" block.** It would require a new field, which is against the
tighten-don't-rebuild grain. Instead the next-steps list is ordered by leverage and item
① is given visual weight — same benefit, no new analysis.

### Mode adaptation

One `ReportDigest` component, five adapters. Section headers stay constant so the UI is
learnable; what fills them is pure methodology. Mode-specific tightenings:

- **Custom** — of 8 `ruleAssessments` in a real audit, only 3 `arose`. The 5 that did not
  currently render as full cards saying "this didn't come up". Collapse those to one line
  ("5 rules didn't come up"); card only the rules that fired.
- **Flex** — `neutral` observations and `openLoops` move to the Deeper report. Wins and
  misses surface; neutrals are not coaching. Still no rubric, still no scores.
- **All five** — one shared headline word cap, so the digest reads identically regardless
  of which coach ran.

### Stats

All retained, all inside the Deeper report, none deleted: discovery's scorecard, sales'
MEDDPICC grid + SPIN flow, fundraising's investor read, custom's rule assessments, flex's
vitals.

### Tabs

Unchanged: *Summary / Coaching report / Transcript / Follow-up email*. Only the Coaching
report tab's rendering changes.

### The pinned ask bar

One `AskBar` component, pinned to the bottom, collapsible up and down, used in **both**
the review page and the expanded live call view.

```
┌──────────────────────────────────────────────┐
│  Report / Transcript / …                     │
│  …content, no right rail…                    │
├──────────────────────────────────────────────┤
│ ▲  Ask about this call…                 [→]  │  ← collapsed
└──────────────────────────────────────────────┘

┌──────────────────────────────────────────────┐
│  …content…                                   │
├──────────────────────────────────────────────┤
│ ▼  Ask                                       │
│    ┌────────────────────────────────────┐    │
│    │ What did she say about pricing?    │    │
│    │ ● During call · 12:04              │    │
│    │   › She quoted $40k…               │    │
│    │                                    │    │
│    │ Why did the demo stall?            │    │
│    │ ● After call                       │    │
│    │   › You pivoted at 31:10…          │    │
│    └────────────────────────────────────┘    │
│    Ask about this call…                 [→]  │
└──────────────────────────────────────────────┘
```

- **Review** — `Sidebar` is deleted outright. Its two jobs are already covered elsewhere:
  "Recommended next action" becomes the emphasized ① next-step in the digest, and the
  guidance list already lives in the transcript's "Coaching history" section. The bar
  renders at route level so it spans all tabs.
- **Live** — replaces the `GuidancePanel` slide-in. The pill's inline ask is untouched.
- **History needs no backend work.** `session_asks` stores every ask regardless of origin
  and `getSession` returns them all, live included. `LiveSession` already syncs asks fired
  from the pill into the same list.
- **"During call" / "After call" labels are derived**, not stored. `origin` is not
  persisted, but comparing `ask.createdAt` against the session's `endedAt` yields the same
  answer with no migration.
- **Collapse state** persists in `localStorage`, matching the existing sidebar convention.

### Guidance pin board

Removing the live `GuidancePanel` removes the only place high-priority guidance is
*pinned* during a call — it still renders in the transcript gutter, but that scrolls away.
The collapsed bar therefore carries the most recent high-priority card as a one-line
dismissible strip above the input. The pin board folds into the bar rather than
disappearing, and the dismiss affordance moves with it.

## Phasing

1. **`ReportDigest` + adapters, UI only.** Renders from existing stored audits. Existing
   per-mode report components become the collapsed "Deeper report" body. No Rust changes,
   so every audit already on disk renders in the new format immediately.
2. **Prompt caps.** Word caps + "bullets, never paragraphs" across all five audit modules.
   Purely additive to output quality; old audits unaffected.
3. **`AskBar`.** Review first (delete `Sidebar`), then live (replace `GuidancePanel`,
   fold in the pin board).
4. **Optional — `betterMove` extraction.** The "say this instead" sentence already exists,
   buried mid-paragraph in `commentary` ("The fix is one sentence: …", "The move was to
   propose a specific date…"). Promoting it to its own nullable field surfaces the most
   actionable line in the report. One field across five modules. Additive and
   nullable-tolerant, so stored audits still render — they just show a miss without its
   replacement line. **Explicitly cuttable** without affecting Phases 1–3.

## Risks

- **Old audits have label-style headlines.** Custom writes 3–8-word labels where the
  digest wants 10–14-word sentences. They render fine, just terser, until regenerated. The
  regenerate button already exists.
- **Deleting `Sidebar` removes `cmd+\`.** The shortcut currently toggles the rail; it
  should be rebound to the ask bar's collapse rather than silently dropped.
- **Flex must stay rubric-less.** The digest's shared layout must not leak scores into
  flex. Test-assert it.
- **`GuidancePanel` is used by both live and review.** Review passes `readOnly` +
  `hideTrigger`; live does not. Removing it from both at once is the intent, but the live
  path also carries the compact-overlay toggle (`onToggleOverlay`), which must survive the
  move — it is the only reachable overlay toggle in compact mode.

## Telemetry

Per the project convention that every new user-facing surface is instrumented: an event
for Deeper-report expansion (are people opening it, or is the digest sufficient?) and one
for ask-bar expansion + ask-from-bar. Counts and enums only, no content.

## Testing

- Adapter unit tests: one per mode, asserting each block fills from the right source and
  that flex yields no scores.
- Render tests against real stored audit fixtures for all five modes, including a legacy
  audit missing newer fields.
- Ask-bar tests: history ordering, during/after label derivation from `endedAt`, collapse
  persistence.
- Manual: dogfood a real call end-to-end, confirm the digest reads well at both extremes
  (a 4-minute call and a 60-minute one).

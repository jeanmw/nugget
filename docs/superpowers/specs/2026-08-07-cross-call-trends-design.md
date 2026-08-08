# Cross-call trends report — design

**Status:** approved 2026-08-07, implementing.

## Problem

Every coaching report describes one call. Nothing tells a founder what they do
*repeatedly*, which is where the coachable behaviour actually lives. The data
to answer it already exists and is unused: 66 audited sessions and 269 stored
nudges on a single dogfood install, with recurring rules plainly visible
(`pitching instead of exploring` — 13 fires across 5 separate calls).

## Shape

A **Trends** destination off Home. Digest-first, mirroring the per-call
report's structure so it reads as native.

**Findings (top).** One block per mode with enough calls, capped at the top
three by volume. Each names a recurring habit, cites evidence, and gives a
drill.

**Receipts (below the fold).** Call volume by mode, and the recurring-rule
table the findings were computed from — so the headline is checkable rather
than trusted.

## How a finding is produced

1. **SQL finds the pattern.** Nudges grouped by `rule`, joined to completed
   non-practice sessions of one mode, ranked by **distinct calls** rather than
   total fires: a rule hitting five calls once each is a habit, thirteen fires
   in one call is a bad day.
2. **A model phrases it.** Handed the counts plus a few evidence quotes, and
   told to write the sentence and the drill.

The model never discovers a trend, only words one. A habit that isn't in the
counts cannot appear, and every number on screen is checkable against the
table below it. Same principle as the attached-link extraction: the model
labels and phrases, it does not find.

## Scoping — forced by the data

Rule ids are mode-specific (`VC-06` is fundraising, `F-01` discovery), so
findings cannot cross modes. Blocks are stacked per mode with no picker: the
page is useful without interaction, and a mode below the floor is silently
absent rather than padded.

## Refusals

- **Fewer than 3 completed calls in a mode** → that mode has no block.
- **Fewer than 3 in total** → the page says so rather than manufacturing
  insight from two calls.
- **General mode contributes volume only** — observation-only, so it has no
  methodology rules to recur. Stated on the page, since on a dogfood install
  it is a third of all calls and its absence would otherwise read as a bug.
- **No score trend and no talk-ratio trend.** `ReportDigestModel` deliberately
  carries no score so per-call reports don't read as scorekeeping, and
  talk-ratio is already excluded from the composite because it "reads as
  finger-wagging" (`store/mod.rs`). Both objections compound over months.

## Freshness

Generated **on view, cached, invalidated when a new audit lands** — the
pattern practice reports already use to control COGS. "Updated after every
call" holds, because the first view after a call regenerates, without paying
for a report nobody opens.

## Counting decisions

- **Suppressed nudges count.** Suppression governs whether a nudge was shown
  live, not whether the behaviour occurred; for a habit, the behaviour is the
  fact.
- **Practice sessions are excluded.** Rehearsal shouldn't move a founder's
  read on how their real calls are going. Revisit if practice volume grows.

## Known gap

Rule ids are unevenly humanised — discovery has phrases
(`pitching instead of exploring`), fundraising has opaque ids (`VC-06`). The
model falls back to evidence quotes when a rule has no phrase. Filling in the
missing phrases is separate work.

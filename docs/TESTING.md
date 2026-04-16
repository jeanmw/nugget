# Testing Discovery without a real call

Running a real discovery call to test Discovery is slow, expensive, and not reproducible. This doc lays out four progressively-more-realistic ways to exercise the app locally, plus the automated checks that run in CI. Use the lightest level that answers the question you're trying to answer.

## The four levels

| Level | What it tests | Needs real audio? | Needs API keys? | Deterministic? | Use when |
|---|---|---|---|---|---|
| **1. UI preview** | Frontend layout, design iteration, Framer Motion, typography, copy | No | No | Yes | You're iterating on what a screen looks like |
| **2. Transcript replay** | Coach loop, Methodology Audit, store/share, full data flow | No | Optional (can mock) | Yes | You're iterating on prompts, scoring logic, or the end-to-end data flow |
| **3. Audio file replay** | Audio capture → Deepgram → coach → audit pipeline | No (plays from file) | Yes (Deepgram) | Mostly | You're debugging the transcription path or testing real Deepgram behavior |
| **4. Live smoke test** | Everything, including stealth flags and ScreenCaptureKit | Yes (speaker playback) | Yes | No | Pre-release sanity check |

**Default during development: Level 2.** Transcript replay is the sweet spot for day-to-day work — it exercises the whole coaching pipeline, it's reproducible, and it doesn't burn API credits if you wire up a mock provider.

---

## Level 1 — UI preview (no session, no backend)

The fastest feedback loop. You boot `pnpm dev`, navigate to a route, and iterate on the design with hot reload.

### What's available today

- **`/audit/:id`** — the Methodology Audit view is pre-populated with inline mock data (pulled from the desktop scaffold). You can navigate to any id like `/audit/demo` and see the full editorial layout, scorecard hero, pull-quotes, and flag list. Swap the inline mock for whatever you want to design against.
- **`/settings`** — API key state, model-picker UI, theme and nudge-style toggles.
- **`/onboarding`** — the multi-step first-run flow.
- **`/`** (Home) — empty-state with "Press ⌘⇧M to start."
- **Pill window** — the floating pill runs in its own Tauri window. For quick preview work, point your browser at `http://localhost:1420/pill` with the Vite dev server running (no Tauri needed) to see the pill in isolation.

### How to run

```bash
pnpm dev
```

Then navigate by typing the URL in the dev window's address bar (if you've enabled it) or by editing `src/App.tsx` to temporarily default-route to the screen you're working on.

### What it doesn't test

Anything that touches Rust — audio capture, transcription, storage, model calls, IPC commands. If you're testing those, use Level 2.

---

## Level 2 — Transcript replay (recommended dev default)

You pick a labeled transcript fixture from `packages/prompts/src/fixtures/`, feed it through the live coaching loop as if it were streaming from Deepgram, then run the post-call Methodology Audit on the full thing, and see all of it surface in the app UI. No audio hardware, no microphone, no Deepgram.

### Fixtures ship with the repo

Four labeled fixtures already exist, each with a full transcript + expected flags:

| Fixture | Scenario |
|---|---|
| `accepts-hypothetical-01.json` | Prospect says "I'd totally pay for that," founder celebrates it as signal |
| `dominates-speaker-time-01.json` | Founder pitches for 80% of the call instead of exploring |
| `leads-the-witness-01.json` | Founder asks "Don't you think X is frustrating?" and treats the yes as signal |
| `good-discovery-01.json` | A genuinely good call — negative example; nothing should flag |

Each fixture is JSON with `transcript`, `founder_context`, and `expected_flags`. They're shared between the eval runner and the replay mode so the same fixtures drive both.

### How it's wired (v1 design)

A dev-only Tauri command `dev_replay_fixture(fixture_id)` will:

1. Load the fixture JSON (path = `packages/prompts/src/fixtures/<id>.json`)
2. Create a session row in local SQLite
3. For each `Utterance` in the transcript, insert it into the `utterances` table and advance a virtual clock
4. Every 12 virtual seconds, call the live coach loop on the rolling window and persist any nudges
5. At end-of-transcript, run the post-call Methodology Audit on the full transcript
6. Return the session ID

The React frontend adds a **"Replay a fixture"** dropdown on the Home route (dev build only — gated behind `#[cfg(debug_assertions)]` in Rust and `import.meta.env.DEV` in TS). Picking a fixture calls the command and then navigates to `/audit/:id`.

You can flip between a **real** model provider (actually calls Anthropic — costs a few cents per replay) and a **mock** provider (reads canned responses from the fixture's `mock_response` field, free, instant) via a toggle in Settings. The mock provider is the default so you can replay forever without burning credits.

### Status

- **Fixtures: ready** (4 shipped in `packages/prompts/src/fixtures/`)
- **Mock provider: ready** (`packages/prompts/src/eval/runner.ts`)
- **Rust `dev_replay_fixture` command: not yet implemented** — it's scaffolded as a `todo!()` stub in `src-tauri/src/commands.rs` and is the next thing to build. When built, it will reuse the existing `Store`, `CoachLoop`, and audit pipeline modules end-to-end, so it's also the first real integration test of those.
- **Frontend replay UI: not yet implemented**

Until replay is wired, use Level 1 for UI work and the eval runners (`pnpm eval:live` / `pnpm eval:audit`) for prompt-quality work.

### Why this is the right default

- **Deterministic** — same fixture, same output (when using the mock provider). Regression-safe.
- **Fast** — no audio capture, no network, no Rosetta, no permissions. Hits all the Rust modules end-to-end.
- **Cheap** — free with the mock provider; a few cents with real Anthropic.
- **Exercises the product** — the paths it touches are exactly the paths a real call would touch, minus the audio subsystem.
- **Reuses existing artifacts** — the prompt eval fixtures double as replay fixtures. One source of truth.

---

## Level 3 — Audio file replay

Not built in v1, but the design is worth documenting now so we don't accidentally box it out.

Instead of pointing `AudioSource` at the mic + system-audio tap, point it at a local WAV or MP3 file and stream the samples into Deepgram as if they were live. The audio path is the only thing mocked; transcription and everything downstream runs exactly as in production.

**When this is worth building:**

- You're debugging Deepgram behavior (speaker diarization edge cases, latency, interim-results ordering) and need real streaming, not canned transcripts.
- You're validating audio capture against a known-good recording before a release.
- You want to replay a real dogfood call you recorded (with consent) as a regression test.

**How it would work:**

Add a new `AudioSource` impl — `FileAudioSource` — that reads a WAV file and pushes chunks at wall-clock rate onto the same `Receiver<AudioChunk>` the real mic/system source uses. Gate it behind `#[cfg(debug_assertions)]` and a CLI flag. The `Transcriber` trait doesn't know the difference.

---

## Level 4 — Live smoke test

The real thing. Use this before every release or when you're testing something that only matters under real load.

**Setup:**

1. Put a known discovery-call recording on your speakers (not headphones — the system-audio tap needs the output).
2. Open Zoom or Meet in a solo meeting.
3. Start a Discovery session (`⌘⇧M`).
4. Play the recording.
5. Stop the session, watch the audit render.

**Things to check:**

- **Stealth:** open Zoom's screen-share preview and confirm the floating pill does NOT appear. Check the participant list — no bot.
- **Diarization:** does Deepgram correctly attribute the founder vs. prospect lines? If your recording has two voices that sound similar, diarization can blur — that's a fixture problem, not a product bug.
- **Nudges:** do any fire during playback? Are they sensible given what's in the recording?
- **Audit:** does the Methodology Audit render correctly? Are the flagged quotes accurate? Is the Validation Scorecard reasonable?
- **Storage:** close the app, reopen, confirm the session is in the history.
- **Share:** share the scorecard to your teammate's account, confirm they can view it.

**What to NOT do:** use a real prospect as your smoke test. Record yourself or a friend reading from a script, or use a public podcast snippet with both sides audible. Never run Discovery against a real call without the other party's consent.

---

## Prompt eval set

Separate from integration testing but related. The eval runners score the Mom Test prompts against labeled fixtures without actually touching the desktop app:

```bash
pnpm eval:live     # live-nudge prompt scored against fixtures
pnpm eval:audit    # post-call audit prompt scored against fixtures
```

These run against a `MockProvider` by default so the pipeline is always exercisable. To run against a real provider (Anthropic, OpenAI, Gemini), wire up an implementation in `packages/prompts/src/eval/run-live.ts` — it's a small edit. Any prompt change must pass the eval set before merging (see [`PROMPTS.md`](PROMPTS.md)).

---

## What runs in CI

Planned GitHub Actions workflow (see [`DISTRIBUTION.md`](DISTRIBUTION.md) for the release pipeline):

- `pnpm lint`
- `pnpm typecheck`
- `pnpm test` (Vitest for the backend + desktop frontend)
- `cargo test -p discovery` (Rust unit tests)
- `pnpm eval:live && pnpm eval:audit` with the mock provider (pipeline check only, not quality scoring)
- Release builds: macOS + Windows binaries via `tauri build`, notarized/signed

**What we explicitly don't automate:**

- Level 3 or 4 — audio-file or live smoke tests. These are manual for now. If we add automated audio-replay tests later, they'd run only on release tags, not on every PR, because they need signed model credentials and burn real money.

---

## Recommended day-to-day workflow

1. **Design iteration:** Level 1 (UI preview).
2. **Prompt tuning:** `pnpm eval:live` / `pnpm eval:audit` + re-read `docs/PROMPTS.md`.
3. **Feature work on coach loop, store, audit pipeline:** Level 2 (transcript replay) once the `dev_replay_fixture` command is built. Until then, wire up a one-off script that calls into the Rust modules directly.
4. **Pre-release sanity check:** Level 4 (live smoke test) on both macOS and Windows.

If you find yourself reaching for Level 4 during normal dev work, you're moving too slow — figure out what Level 2 isn't covering and build it.

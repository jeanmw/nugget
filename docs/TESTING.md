# Testing Nugget without a real call

Running a real discovery call to test Nugget is slow, expensive, and not reproducible. This doc lays out three progressively-more-realistic ways to exercise the app locally, plus the automated checks that run in CI. Use the lightest level that answers the question you're trying to answer.

## The three levels

| Level | What it tests | Needs real audio? | Needs API keys? | Deterministic? | Use when |
|---|---|---|---|---|---|
| **1. UI preview** | Frontend layout, design iteration, Framer Motion, typography, copy | No | No | Yes | You're iterating on what a screen looks like |
| **2. Audio file replay** | Audio capture → Deepgram → coach → guidance → audit pipeline | No (plays from file) | Yes (Deepgram + Anthropic) | Mostly | You're debugging transcription, coach, or audit behavior end-to-end |
| **3. Live smoke test** | Everything, including stealth flags, stereo capture, AEC | Yes (speaker playback) | Yes | No | Pre-release sanity check |

**Default during development: Level 2.** File replay is the sweet spot — it exercises the full Rust pipeline through the real app without needing a second person on the line.

---

## Level 1 — UI preview (no session, no backend)

The fastest feedback loop. You boot `pnpm dev`, navigate to a route, and iterate on the design with hot reload.

### What's available today

- **`/audit/:id`** — the Methodology Audit view loads the real audit for a session id via `get_audit`. Generate one by running a file session end-to-end, then navigate to `/audit/<session_id>`.
- **`/settings`** — API key state, model-picker UI, theme and nudge-style toggles.
- **`/modes`** — custom-mode list + editor (`ModeEditor`, rule cards, emoji/accent pickers, share/subscribe dialogs). Heavy on layout + Framer Motion, so it's a good Level-1 design surface. Note the compile / URL-ingest / save actions hit the backend (`/v1/modes/*`) and need a running backend + install auth — those parts are Level 2, not Level 1.
- **`/onboarding`** — the multi-step first-run flow.
- **`/`** (Home) — empty-state with "Press ⌘⇧M to start."
- **Pill window** — the floating pill runs in its own Tauri window. For quick preview work, point your browser at `http://localhost:1420/pill` with the Vite dev server running (no Tauri needed) to see the pill in isolation.

### How to run

```bash
pnpm dev
```

Then navigate by typing the URL in the dev window's address bar (if you've enabled it) or by editing `src/App.tsx` to temporarily default-route to the screen you're working on.

### What it doesn't test

Anything that touches Rust — audio capture, transcription, storage, model calls, IPC commands. For those, use Level 2.

---

## Level 2 — Audio file replay (recommended dev default)

Point the session at a local MP3/WAV instead of a live mic. Transcription, coach, guidance, audit, and UI all run exactly as in a real call — the only difference is where the PCM samples come from.

**How it's wired:** `apps/desktop/src-tauri/src/audio/file_source.rs` decodes the file via symphonia and streams it to Deepgram at real-time pace. `start_file_session` in `commands.rs` is the entry point. The frontend exposes this through the file picker on Home ("Use an audio file" flow).

**When this is the right tool:**

- You're debugging Deepgram behavior (speaker diarization edge cases, latency, interim-results ordering) and need real streaming, not a canned transcript.
- You're validating audio capture / coach / audit end-to-end without a real call.
- You want to replay a real dogfood call you recorded (with consent) as a regression check.

**Caveat:** file replay is mono, so there's no deterministic per-channel speaker attribution — Deepgram's diarization does it. Live stereo sessions (mic + system loopback) get the stronger channel-based path.

---

## Level 3 — Live smoke test

The real thing. Use this before every release or when you're testing something that only matters under real load.

**Setup:**

1. Put a known discovery-call recording on your speakers (not headphones — the system-audio tap needs the output).
2. Open Zoom or Meet in a solo meeting.
3. Start a Nugget session (`⌘⇧M`).
4. Play the recording.
5. Stop the session, watch the audit render.

**Things to check:**

- **Stealth:** open Zoom's screen-share preview and confirm the floating pill does NOT appear. Check the participant list — no bot.
- **Diarization:** does Deepgram correctly attribute the founder vs. prospect lines? If your recording has two voices that sound similar, diarization can blur — that's a fixture problem, not a product bug.
- **Nudges:** do any fire during playback? Are they sensible given what's in the recording?
- **Audit:** does the Methodology Audit render correctly? Are the flagged quotes accurate? Is the Validation Scorecard reasonable?
- **Storage:** close the app, reopen, confirm the session is in the history.
- **Share:** share the scorecard to your teammate's account, confirm they can view it.

**What to NOT do:** use a real prospect as your smoke test. Record yourself or a friend reading from a script, or use a public podcast snippet with both sides audible. Never run Nugget against a real call without the other party's consent.

---

## What runs in CI

Planned GitHub Actions workflow (see [`DISTRIBUTION.md`](DISTRIBUTION.md) for the release pipeline):

- `pnpm lint`
- `pnpm typecheck`
- `pnpm test` (Vitest for the backend + desktop frontend)
- `cargo test -p nugget` (Rust unit tests)
- Release builds: macOS + Windows binaries via `tauri build`, notarized/signed

**What we explicitly don't automate:**

- Level 2 and 3 — audio-file or live smoke tests. These are manual for now. If we add automated audio-replay tests later, they'd run only on release tags, not on every PR, because they need signed model credentials and burn real money.

---

## Recommended day-to-day workflow

1. **Design iteration:** Level 1 (UI preview).
2. **Prompt tuning:** edit the relevant `SYSTEM_PROMPT` inline in the Rust module that owns the surface (`coach/loop.rs`, `coach/guidance.rs`, `coach/ask.rs`, `audit/mod.rs`), then run Level 2 against a representative MP3 to see the behavior change. For the classifier / live-selector / coach prompts there's also the offline **`nugget-eval`** harness: a dev-only bin in its own workspace crate `apps/desktop/eval/` (`cargo run -p nugget-eval -- --help`) that reuses the production prompt builders + parsing + replay windowing over a read-only COPY of the local dogfood DB (quit the app, copy `nugget.db` + `-wal` + `-shm` together), calling Anthropic directly via `ANTHROPIC_API_KEY`. Study 1 measures classification accuracy vs transcript length (+ custom-mode matcher mis-match); Study 2 compares a live-generated coach against the curated one on the same call via `drive_replay`. `--dry-run` prints call counts + cost first. It's a separate workspace crate (not a `[[bin]]` in the app package), so `tauri build` and CI never touch it — CI never runs it anyway (burns real tokens).
3. **Feature work on coach loop, store, audit pipeline:** Level 2 (file replay) — exercises the full Rust stack minus the live mic.
4. **Pre-release sanity check:** Level 3 (live smoke test) on both macOS and Windows.

If you find yourself reaching for Level 4 during normal dev work, you're moving too slow — figure out what Level 2 isn't covering and build it.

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

---

## Testing pre-call / cross-call context (2026-08)

The context features (pre-call notes, event prep, cross-call company memory, founder context in practice) span backend → Rust → UI. Unit coverage lives in `coach/crosscall.rs`, `store/mod.rs`, `practice/persona.rs`, `practice/counterpart.rs`, and the backend's `integrations_google.test.ts`. Manual checks, cheapest first:

**Seed cross-call history without real calls.** The DB is plaintext SQLite, so fake a prior company call directly:

```sql
INSERT INTO sessions (id, title, started_at, status, mode, counterpart_domain, is_practice, duration_sec)
VALUES ('fake-1', 'Acme intro', '2026-07-20T15:00:00Z', 'complete', 'discovery', 'acme.com', 0, 1800);
INSERT INTO audits (id, session_id, created_at, audit_json)
VALUES ('aud-1', 'fake-1', '2026-07-20T16:00:00Z',
'{"callSummary":{"headline":"They lose ~3 customers a month to onboarding drop-off.","keyTakeaways":["Duct-taping Zapier + spreadsheets"],"nextSteps":["Send pricing by Friday"]}}');
```

There is no picker field to type a company into anymore (Part A, 2026-08-10), so seeding needs a calendar event to hang off: the key is always derived from an invite's attendee emails. Create (or reuse) an event whose attendee is on the `acme.com` domain, see Company-key derivation below for how, then start it from the Upcoming list, either straight off `Start now` or after opening its editor first to confirm the history panel already reads `Previously with acme.com` with the seeded call listed. Expect the `cross-call context: injecting prior-call history` log line once the call starts; mid-call, contradict a seeded fact and see whether a nudge bites. Also seed a practice row / a `status='recording'` row with the same domain and confirm they're excluded.

**Pre-call notes → nudges.** Start with notes containing a distinctive fake term; confirm `live context summarization: succeeded` in logs and `sessions.call_context` + `live_context_summary` in the DB; mention the term mid-call — the coach should treat it as a known entity, not vague.

**Company-key derivation (needs Mode B — the attendee-email change is in the Hono backend).** Create test calendar events and open each one's editor in the Upcoming list to check the derived association: colleague-on-your-domain + gmail + two `acme.com` addresses → `Linked to acme.com` (or `Previously with acme.com` once history exists); internal-only invite → no association shown; gmail-only counterpart → their full address as a person-level key. Matching-rule reference: `coach/crosscall.rs` (`derive_counterpart_domain`, `normalize_company_key`) and `docs/DECISIONS.md` 2026-08-05/06.

**Remove / undo an association (2026-08-10).** In the Upcoming editor, click `remove` on a derived association, either the history panel's or the no-history-yet `Linked to…` chip's, and confirm it flips to `Not linked to past calls` with `undo`. Close and reopen the same event's editor and confirm it still shows removed (`event_prep.counterpart_disabled` persisted server-side, not just local component state). Click `undo` and confirm the original association reappears. Then start that call and confirm `sessions.counterpart_domain` is null despite the invite carrying a derivable domain. Removal is per calendar event instance, not per recurring series: a repeating meeting needs removing on each instance separately.

**Event prep persistence.** Save notes on an upcoming event → relaunch → still there, prefills the picker on Start now. Start via the reminder toast WITHOUT touching the picker fields → `call_context` still lands on the row (the `calendar_event_id` fallback). Clear both fields → row deleted.

**Founder website context fetch (2026-08-10).** Settings → founder section → enter a real domain, click `Fetch`. Expect either a short prose brief in the textarea below or the "Could not read that page" message for a JS-shell site. Edit the fetched text, hit Save, and confirm `settings.founder.website_context` persists on reload; unlike the plain website URL above it, this field does not autosave. Change the website field to a different domain without re-fetching and save: expect the mismatch warning ("This was fetched from…") to appear. Toggle "Include this in my calls" off and confirm the block is absent from a live coach prompt while the typed `what_youre_working_on` text still comes through on its own.

**Saved plan started from a non-plan surface (2026-08-07).** The regression this guards is silent: the call records fine, it just has none of the prep. Create a plan with an agenda + prospect/call notes + an attachment, then start it from somewhere OTHER than its own card — Home's "Start session", the meeting-detected toast, or an Upcoming event — by picking it from the picker's "Start from a saved plan" list. Confirm: no new session row appears (the planned row flipped to `recording` — check `SELECT id, status FROM sessions WHERE status='recording'`); `live context summarization: succeeded` in the logs; the agenda shows in the live AgendaPanel. Then the merge case: put notes on an upcoming event AND on a plan, start the plan from that event → `sessions.call_context` holds BOTH, separated by "Added just before the call:". Start from an untouched prefilled picker → the same text must appear ONCE, not twice. Finally, open the picker from a LIVE session's mode banner → the plan list must be absent (`offerSavedPlans={false}`; picking a plan there would be meaningless).

**Attached-link extraction (2026-08-07).** Attach a URL to a plan, wait a few seconds, then check `sqlite3 <db> "SELECT url, summary FROM session_attachments WHERE kind='url'"` — the summary should carry `WHO THEY ARE` / `THEY CLAIM` labels, not a tidy marketing paragraph. The assertions that matter: a claim on the page ("saves teams 10 hours a week") must appear UNDER the `THEY CLAIM … not verified` label, never as a bare statement, and named products/people from the page must show up so the coach stops flagging them as vague mid-call. Try a JS-heavy SPA marketing site too — expect `summary` to stay NULL (the `insufficient_content` path) rather than a plausible-sounding description invented from the domain. Then start the session and confirm `live context summarization: succeeded`; mention a product name from the page mid-call and check the coach treats it as known. Finally, start a session immediately after attaching (before ingestion lands) — the prompt should carry the bare URL plus the "do not infer anything about it" caveat, and the call should still work.

**Onboarding.** `localStorage.removeItem("nugget.onboardingSeen")` + reload. Check prefill from existing settings, "Skip for now" vs "Save and continue" labels, and that the saved text shows in Settings afterward.

**Practice counterpart grounding.** Set founder context ("AI note-taker for veterinary clinics"). Discovery practice: the persona should live in that world (vocabulary, workflows) but be UNAWARE of your product — probe with "have you heard of my product?"; it must not discuss your solution. Fundraising: the investor opens like someone who skimmed the blurb. Clear founder context → persona reverts to generic. Both A/B arms carry the background (it's engine-side, not coach-side).

**Telemetry caveat:** debug builds stub telemetry entirely, so `pre_call_notes_saved` / `cross_call_context_injected` / `onboarding_founder_context_saved` won't flow locally — the Rust round-trip tests + backend Zod schema are the verification.

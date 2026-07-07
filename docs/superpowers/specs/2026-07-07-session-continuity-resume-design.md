# Session continuity + resume — design

**Date:** 2026-07-07
**Branch:** `feat/session-continuity-resume`
**Status:** approved (design), implementation in progress

## Problem

Two related gaps in the live-call lifecycle:

1. **Navigating in the app looks like it stops the call.** The recording is owned by a
   long-lived Rust task (the app-global session map in `commands.rs`), so navigation does
   **not** actually cancel it. But leaving the `/session/live?sid=…` route unmounts
   `LiveSession`, which (a) tears down every event listener — so transcript/nudges stop
   updating and `session:stream_lost` goes unheard — and (b) calls `closeCoachingOverlay()`,
   killing the compact-mode pill that was the only visible "recording" indicator. The call
   keeps running blind, and a stream hiccup during that window can end it with nobody
   watching. To the user this reads as "the call stopped." Jean hit this after opening a
   custom-mode link and navigating to `/modes` to subscribe.

2. **No way to resume an ended call.** Once a session ends (manual stop, auto-stop, or an
   accidental close/crash), there is no path back into it. A premature or accidental end is
   unrecoverable.

## Goals

- A live call keeps running **and stays visible/controllable** across all in-app navigation,
  until the user explicitly stops it or it is auto-detected as ended.
- After an accidental/recent end, the user can **resume the same session** — one continuous
  transcript, as if the call never ended.

## Non-goals (this branch)

- **Tightening the auto-stop detection thresholds.** Today they are deliberately conservative
  (60s window-absence + 60s countdown + recent-speech suppression) because a wrong auto-stop
  truncates a real call irrecoverably. Once Resume exists that downside is cheap, which
  *removes* the pressure to make detection snappier — and changing detection is a separate
  truncation-risk surface. Logged as a fast-follow, to be revisited with `end_reason` data.
- Deep-link (`nugget://`) handling. Custom-mode links are still pasted manually.
- Resuming old, deliberately-stopped calls (a day-old call shows no Resume).

## Decisions (from brainstorming)

- **Continuity model:** persistent app-wide session bar (full mode) / pill (compact mode),
  tied to the session not the route. Overlay stays up (non-dismissible mid-call) until a real
  stop.
- **Resume model:** reopen the **same** session row and append — single timeline with a
  "— resumed —" divider. The earlier audit is superseded by the audit generated at the next
  real stop (latest-wins by `created_at`, so no explicit invalidation needed).
- **Resume eligibility:** report-screen Resume shows when the call ended **< 15 min ago**;
  orphan-recovery (a `recording` row with no live task, i.e. app was killed mid-call) is
  offered on next launch regardless of age.
- **Delivery:** one branch, two commits — Phase 1 (continuity) then Phase 2 (resume).

## Verified current-state facts (grounding)

- Session row: `sessions(id, title, started_at, ended_at, duration_sec, status, nudge_count, mode, …)`,
  `status ∈ {recording, complete, planned}`, default `recording`
  (`apps/desktop/src-tauri/src/store/mod.rs:40`).
- `start_live_session` creates the row (`create_session`, status defaults to `recording`),
  then `run_live_recording` attaches audio + spawns coach/guidance loops and inserts an
  `ActiveSession` into the session map. `run_live_recording` assumes the row exists but loads
  **no** prior transcript/nudges (`commands.rs:2074`, `:2959`).
- `stop_live_session` removes the map entry, broadcasts cancel, and `finish_session` sets
  `status='complete'`, `ended_at`, `duration_sec` (`commands.rs:3043`, `store/mod.rs:429`).
  Then `spawn_audit_generation` inserts an `audits` row (`commands.rs:924`).
- Audits: multiple rows per session allowed; readers use `ORDER BY created_at DESC LIMIT 1`
  (`store/mod.rs`).
- `LiveSession` renders only events streamed **after** mount; transcript/nudge state start
  empty (`LiveSession.tsx:366`). No DB hydration on live mount.
- `list_sessions` returns everything `status != 'planned'`; **no** orphan handling for
  `recording` rows left by a crash (`store/mod.rs:524`).
- Telemetry: `SessionStarted` / `SessionEnded` / `AuditGenerated` in
  `telemetry/events.rs`; `SessionEnded` has no `end_reason`.

## Architecture — units

Each unit has one purpose and a defined interface; ordered by phase.

### Phase 1 — continuity

**U1. `get_active_session` command + `ActiveSessionProvider` (React context)**
- Rust: a command that reads the session map and returns
  `Option<{ session_id, mode, started_at, paused }>` (the map is the source of truth; it is
  empty on boot, so this also implicitly reports "no active session").
- React: a context provider mounted at the app root that calls `get_active_session` on load
  (surviving webview reloads) and updates on the existing start/stop events. Consumers: the
  session bar and any screen that needs "is a call live right now."
- Depends on: session map (exists).

**U2. `SessionBar`**
- App-wide indicator rendered in the root layout (outside the router outlet) whenever
  `ActiveSessionProvider` reports a live session **and** compact mode is off (compact already
  floats the pill). Shows `● Recording · <timer> · <mode>` with **Back to call** (navigates to
  `/session/<id>?sid=<id>`) and **Stop** (same flow as the in-view Stop → `stop_live_session`
  then navigate to report).
- Depends on: U1, existing `stopLiveSession`.

**U3. Overlay lifecycle decouple**
- Remove `closeCoachingOverlay()` from the `LiveSession` unmount cleanup
  (`LiveSession.tsx:1188`). Overlay teardown moves to the actual stop path (`handleStop` /
  auto-stop), so the pill lives for the session, not the screen. Keep the mid-call
  non-dismissible behavior.
- Depends on: nothing new.

**U4. Live-view hydration on mount**
- On live mount with `?sid=`, hydrate transcript/nudges/guidance from `get_session_with_data`
  before/alongside subscribing to live events, de-duped by id so a row that both exists in the
  DB and arrives as a live event isn't doubled. Makes navigate-back seamless and is a
  prerequisite for showing prior conversation on resume.
- Depends on: `get_session_with_data` (exists).

### Phase 2 — resume

**U5. `end_reason` column + plumbing**
- Migration adds `sessions.end_reason TEXT` (nullable). Populate in the stop paths:
  `user_stop` (manual), `auto_stop` (meeting-ended), `cap` (4h watchdog), `orphan`
  (reconciled at launch). Add `end_reason` to `SessionEnded` telemetry attrs.
- Depends on: migration + `finish_session` signature change.

**U6. `resume_live_session(session_id)` (Rust)**
- Eligibility guard: row exists, `status='complete'`, **and** (`ended_at` within 15 min **or**
  invoked from orphan recovery). Reject otherwise.
- Revert the row: `status='recording'`, `ended_at=NULL` (keep prior `duration_sec` as a base;
  final stop recomputes total).
- Re-enter recording: `run_live_recording` gains a `resume: bool` (or a preloaded-context
  param). On resume it loads prior utterances into the in-memory `TranscriptBuffer` as
  **context only** (so the coach has history but does not re-flag already-seen lines), then
  spawns loops + attaches audio + inserts the map entry as normal.
- Emit `session_resumed` telemetry.
- Insert a lightweight "resumed" transcript divider marker for the UI timeline.
- Depends on: U5 (uses `end_reason` for eligibility signal), U4 (UI shows prior lines).

**U7. Orphan recovery on launch**
- Startup scan (after the map is known empty) for `status='recording'` rows. For each, prompt
  the user: **Resume** (→ `resume_live_session`) or **Close** (→ finalize as `complete` with
  `end_reason='orphan'` and a best-effort `ended_at`/duration). Prevents zombie "recording"
  rows accumulating.
- Depends on: U6, U5.

**U8. Resume affordances (UI)**
- Report screen: a **Resume call** button shown when the session `status='complete'` and
  `ended_at` < 15 min ago.
- Orphan prompt: surfaced at launch (U7).
- Depends on: U6, U7.

## Data flow

- **Navigation (Phase 1):** route change → `LiveSession` unmounts, but session map + Rust
  tasks untouched; `ActiveSessionProvider` still reports live → `SessionBar`/pill visible on
  every screen. Back to call → route to `?sid=` → `LiveSession` mounts → U4 hydrates full
  transcript from DB, resubscribes to live events. Nothing about the recording changed.
- **Resume (Phase 2):** report/orphan Resume → `resume_live_session` reverts the row + preloads
  transcript context + re-attaches audio → same session id streams new utterances appended to
  the same rows → `SessionBar`/live view show one continuous timeline → next real stop
  finalizes + generates a fresh audit that supersedes the old one.

## Error handling

- `resume_live_session` on an ineligible/expired session → typed error; UI hides/greys the
  button rather than erroring mid-flow.
- Audio device changed since the original call → resume re-runs the same capture path as a
  fresh start, including the mono/stereo fallback; a failed re-attach surfaces the existing
  start-failure UX.
- Orphan **Close** must be resilient: if the row can't be finalized cleanly it stays
  `recording` and is offered again next launch (no data loss).
- Hydration de-dup: DB rows + live events reconciled by id so no duplicate transcript lines.

## Testing

- Rust unit: `resume_live_session` eligibility matrix (recent/expired/orphan/wrong-status);
  `finish_session` writes `end_reason`; migration applies idempotently.
- Rust unit: resume preloads transcript as context and does not duplicate DB utterances.
- Frontend: `ActiveSessionProvider` reflects start/stop; `SessionBar` visible only when live +
  full mode; hydration de-dups by id.
- Manual (per `docs/TESTING.md`): start call → navigate to `/modes`, subscribe to a custom
  mode, return → transcript intact, bar/pill never disappeared, one continuous session; stop →
  Resume from report within 15 min → appended timeline; kill app mid-call → relaunch → orphan
  prompt → Resume.

## Telemetry (per CLAUDE.md "instrument every new user-facing feature")

- New `session_resumed` event: `source ∈ {report, orphan}`, `elapsed_since_end_sec`,
  `prior_duration_sec`, `carried_utterances`.
- `SessionEnded` gains `end_reason`.
- Counts/enums/bools only — no content — per the telemetry rule.

## Open / fast-follow

- Revisit auto-stop detection timing once `end_reason` data shows how often `auto_stop` fires
  and how many are followed by a resume (a proxy for false positives).

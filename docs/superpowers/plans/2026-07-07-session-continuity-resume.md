# Session Continuity + Resume Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A live call keeps running and stays visible/controllable across all in-app navigation until an explicit or auto-detected stop, and a recently/accidentally ended call can be resumed as one continuous session.

**Architecture:** The recording already lives in a long-lived Rust task keyed by session id in an app-global session map; the frontend only reflects it. Phase 1 makes the frontend stop owning session lifecycle: an app-root React context mirrors the Rust map, a persistent bar/pill stays up for the session (not the route), and the live view hydrates its transcript from the DB on mount. Phase 2 adds a Rust `resume_live_session` that reverts the session row to `recording`, preloads prior transcript as coach context, and re-attaches audio to the same id, surfaced via a report-screen button and a launch-time orphan-recovery prompt.

**Tech Stack:** Tauri v2, Rust (tokio, anyhow/thiserror, tracing, rusqlite), React + TypeScript (strict), Tailwind, Framer Motion, Zustand-free cross-window via Tauri events.

## Global Constraints

- **Rust errors:** `anyhow` app-level, `thiserror` library-level; `tokio` async; `tracing` for logs; never `println!` in library code.
- **TypeScript:** strict mode, no `any`, explicit return types on exported functions, Tailwind for styles, Framer Motion for animation.
- **Telemetry:** events carry counts/enums/bools only — never transcript/nudge/audit/prompt content or user-typed strings. New Rust `Event` variants live in `apps/desktop/src-tauri/src/telemetry/events.rs`; the backend Zod schema in `services/backend/src/routes/telemetry.ts` is the second gate.
- **Migrations:** add `NNNN_<name>.sql` in `services/backend/migrations/` only for backend; the **desktop** SQLite schema is defined/migrated in `apps/desktop/src-tauri/src/store/mod.rs` — follow the existing in-file `CREATE TABLE`/`ALTER TABLE` migration pattern there, never edit an already-shipped migration statement in a way that breaks existing DBs (use `ALTER TABLE … ADD COLUMN` guarded like the existing `mode` column add).
- **Pill/overlay rules (do not violate):** the pill is a separate Tauri window (`pill`, `/pill`, `PillWindow.tsx`), non-dismissible mid-call, converted to an NSPanel on macOS — never call `set_focusable()` on it; it reads Rust events, not main-window state.
- **Content protection:** any window showing coaching content must stay content-protected; do not add a new window here (reuse bar in main window + existing pill).
- **Commits:** conventional commits, one logical change per commit. Phase 1 = its own commit(s); Phase 2 = its own commit(s). Co-Author trailer:
  `Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>`
- **Tests:** `cargo test -p nugget` for Rust; `pnpm test` for frontend; `pnpm typecheck` + `pnpm lint` before each commit.

---

## PHASE 1 — Continuity

### Task 1: `get_active_session` command (Rust)

**Files:**
- Modify: `apps/desktop/src-tauri/src/commands.rs` (near `stop_live_session` / `set_session_paused`, ~line 3043–3151)
- Modify: `apps/desktop/src-tauri/src/lib.rs` (register command in the `invoke_handler` list)
- Modify: `apps/desktop/src/lib/ipc.ts` (add typed wrapper)

**Interfaces:**
- Consumes: existing `get_session_map(&app)`, `ActiveSession { started_at, paused, mic_muted, … }`, and the session's `mode` (fetch from the DB row via the existing store, since `ActiveSession` does not hold mode).
- Produces: Tauri command `get_active_session() -> Result<Option<ActiveSessionInfo>, String>` where
  ```rust
  #[derive(serde::Serialize)]
  pub struct ActiveSessionInfo {
      pub session_id: String,
      pub mode: String,          // wire-format mode string
      pub started_at: String,    // rfc3339
      pub paused: bool,
  }
  ```
  TS mirror in `ipc.ts`:
  ```typescript
  export interface ActiveSessionInfo {
    session_id: string;
    mode: string;
    started_at: string;
    paused: boolean;
  }
  export async function getActiveSession(): Promise<ActiveSessionInfo | null> {
    return invoke<ActiveSessionInfo | null>("get_active_session");
  }
  ```

- [ ] **Step 1: Write the failing Rust test.** In `commands.rs` tests module (or the nearest existing `#[cfg(test)]` in that file), add a test that builds a session map with one inserted `ActiveSession` and asserts the lookup helper returns `Some` with the right id, and `None` when empty. Because commands need an `AppHandle`, extract the pure logic into a testable helper:
  ```rust
  // in commands.rs
  fn active_session_info(
      map: &std::collections::HashMap<String, ActiveSession>,
      mode_lookup: impl Fn(&str) -> Option<String>,
  ) -> Option<ActiveSessionInfo> {
      let (id, sess) = map.iter().next()?; // single active session by product invariant
      Some(ActiveSessionInfo {
          session_id: id.clone(),
          mode: mode_lookup(id).unwrap_or_else(|| "discovery".to_string()),
          started_at: sess.started_at.to_rfc3339(),
          paused: sess.paused.load(std::sync::atomic::Ordering::Relaxed),
      })
  }

  #[test]
  fn active_session_info_reports_single_session() {
      let mut map = std::collections::HashMap::new();
      let (tx, _rx) = tokio::sync::watch::channel(false);
      map.insert("sid-1".to_string(), ActiveSession {
          cancel_tx: tx,
          started_at: chrono::Utc::now(),
          mic_muted: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
          paused: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
          audio_health: std::sync::Arc::new(crate::audio::channel_health::AudioChannelHealth::default()),
      });
      let info = active_session_info(&map, |_| Some("sales".into())).unwrap();
      assert_eq!(info.session_id, "sid-1");
      assert_eq!(info.mode, "sales");
      assert!(info.paused);
  }

  #[test]
  fn active_session_info_none_when_empty() {
      let map = std::collections::HashMap::new();
      assert!(active_session_info(&map, |_| None).is_none());
  }
  ```
  (Adjust `AudioChannelHealth::default()` to the real constructor if it lacks `Default` — check `audio/channel_health.rs` and use its actual test/new constructor.)

- [ ] **Step 2: Run it and confirm it fails.** `cargo test -p nugget active_session_info` → FAIL (helper undefined).

- [ ] **Step 3: Implement `active_session_info` helper + the command.**
  ```rust
  #[tauri::command]
  pub async fn get_active_session(app: tauri::AppHandle) -> Result<Option<ActiveSessionInfo>, String> {
      let session_map = get_session_map(&app);
      let map = session_map.lock().await;
      let db = app.state::<std::sync::Arc<crate::store::Store>>();
      let db = std::sync::Arc::clone(&db);
      Ok(active_session_info(&map, |id| db.session_mode(id).ok().flatten()))
  }
  ```
  Add a `Store::session_mode(&self, id: &str) -> Result<Option<String>>` in `store/mod.rs` that does `SELECT mode FROM sessions WHERE id = ?1` (mirror the existing single-column read helpers).

- [ ] **Step 4: Register + wrapper.** Add `get_active_session` to the `invoke_handler![…]` in `lib.rs`; add the `getActiveSession` wrapper + `ActiveSessionInfo` interface to `ipc.ts`.

- [ ] **Step 5: Run tests + typecheck.** `cargo test -p nugget active_session_info` → PASS; `pnpm typecheck` → clean.

- [ ] **Step 6: Commit.**
  ```bash
  git add apps/desktop/src-tauri/src/commands.rs apps/desktop/src-tauri/src/lib.rs apps/desktop/src-tauri/src/store/mod.rs apps/desktop/src/lib/ipc.ts
  git commit -m "feat(session): expose get_active_session for cross-route continuity

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

---

### Task 2: `ActiveSessionProvider` React context

**Files:**
- Create: `apps/desktop/src/context/ActiveSessionContext.tsx`
- Modify: `apps/desktop/src/App.tsx` (wrap the app root with the provider, above the router)
- Test: `apps/desktop/src/context/ActiveSessionContext.test.tsx`

**Interfaces:**
- Consumes: `getActiveSession` from `ipc.ts` (Task 1); existing Tauri events for session start (emitted by `run_live_recording`) and the stop flow.
- Produces:
  ```typescript
  export interface ActiveSessionState {
    active: ActiveSessionInfo | null;
    refresh: () => Promise<void>;
  }
  export function useActiveSession(): ActiveSessionState;
  export function ActiveSessionProvider(props: { children: React.ReactNode }): JSX.Element;
  ```

- [ ] **Step 1: Write the failing test.** Mock `ipc.ts` so `getActiveSession` returns a session, render a probe component using `useActiveSession`, assert it exposes the active id after mount.
  ```typescript
  import { render, screen, waitFor } from "@testing-library/react";
  import { ActiveSessionProvider, useActiveSession } from "./ActiveSessionContext";
  vi.mock("../lib/ipc", () => ({
    getActiveSession: vi.fn().mockResolvedValue({ session_id: "sid-9", mode: "discovery", started_at: "2026-07-07T00:00:00Z", paused: false }),
  }));
  function Probe() { return <div>{useActiveSession().active?.session_id ?? "none"}</div>; }
  it("hydrates active session on mount", async () => {
    render(<ActiveSessionProvider><Probe /></ActiveSessionProvider>);
    await waitFor(() => expect(screen.getByText("sid-9")).toBeInTheDocument());
  });
  ```

- [ ] **Step 2: Run it, confirm fail.** `pnpm test ActiveSessionContext` → FAIL (module missing).

- [ ] **Step 3: Implement the provider.** On mount call `getActiveSession()` and store it; expose `refresh`. Subscribe with Tauri `listen` to the session-start event (find the exact event name emitted at session start — search for `emit(` around `run_live_recording`; if none exists for "started", have the start flow in `Home.tsx`/`LiveSession.tsx` call `refresh()` after `startLiveSession` and after `stopLiveSession`). Keep the interface above. Explicit return types on exported functions.

- [ ] **Step 4: Run test, confirm pass.** `pnpm test ActiveSessionContext` → PASS.

- [ ] **Step 5: Wrap the app.** In `App.tsx`, wrap the top-level tree (above the router/routes, so the context is available to a bar rendered in the layout) with `<ActiveSessionProvider>`. Ensure the pill route `/pill` is unaffected (it renders before gates; it must not depend on this provider). `pnpm typecheck` + `pnpm lint`.

- [ ] **Step 6: Commit.**
  ```bash
  git add apps/desktop/src/context/ActiveSessionContext.tsx apps/desktop/src/context/ActiveSessionContext.test.tsx apps/desktop/src/App.tsx
  git commit -m "feat(session): app-root ActiveSessionProvider mirroring the live session

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

---

### Task 3: `SessionBar` persistent indicator

**Files:**
- Create: `apps/desktop/src/components/SessionBar.tsx`
- Modify: the app's persistent layout shell (the component that renders the sidebar/header around routed content — locate it in `App.tsx`; render `<SessionBar />` there, outside the `<Routes>` outlet)
- Test: `apps/desktop/src/components/SessionBar.test.tsx`

**Interfaces:**
- Consumes: `useActiveSession()` (Task 2); existing `stopLiveSession` from `ipc.ts`; `useNavigate`; the existing compact-mode setting (`ui.coaching_window_mode === "compact"`) to suppress the bar in compact mode (pill covers it).
- Produces: `export function SessionBar(): JSX.Element | null;`

- [ ] **Step 1: Write the failing test.** With `useActiveSession` mocked to a live session and compact mode off, assert the bar renders "Recording", a running timer element, mode label, and "Back to call" + "Stop" buttons; with no active session it renders `null`; with compact mode on it renders `null`.
  ```typescript
  it("renders when live and full mode", () => { /* mock active + full → getByText('Recording'), getByRole('button', {name:/back to call/i}) */ });
  it("renders nothing without an active session", () => { /* active=null → container empty */ });
  it("hidden in compact mode", () => { /* compact → container empty */ });
  ```

- [ ] **Step 2: Run, confirm fail.** `pnpm test SessionBar` → FAIL.

- [ ] **Step 3: Implement `SessionBar`.** Returns `null` when `!active` or compact mode. Otherwise a slim Tailwind bar pinned at the app-frame level: `● Recording · <MM:SS from started_at, ticking> · <human mode label> · [Back to call] [Stop]`. "Back to call" → `navigate(\`/session/\${active.session_id}?sid=\${active.session_id}\`)`. "Stop" → `await stopLiveSession(active.session_id); navigate(\`/session/\${active.session_id}\`)` then `refresh()`. Reuse the existing mode-label mapping used elsewhere (search for where mode strings are humanized, e.g. in `Modes.tsx` or a `lib/modes` helper) rather than duplicating. Framer Motion for the enter/exit of the bar.

- [ ] **Step 4: Run, confirm pass.** `pnpm test SessionBar` → PASS.

- [ ] **Step 5: Mount it.** Render `<SessionBar />` in the persistent layout shell (not inside a route). Verify it does not render on `/pill`. `pnpm typecheck` + `pnpm lint`.

- [ ] **Step 6: Commit.**
  ```bash
  git add apps/desktop/src/components/SessionBar.tsx apps/desktop/src/components/SessionBar.test.tsx apps/desktop/src/App.tsx
  git commit -m "feat(session): app-wide SessionBar keeps a live call visible across navigation

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

---

### Task 4: Decouple overlay teardown + hydrate live view from DB

**Files:**
- Modify: `apps/desktop/src/routes/LiveSession.tsx` (unmount cleanup at ~1185–1190; add hydration effect near the live-listener setup ~566–698)
- Test: extend `apps/desktop/src/routes/LiveSession` test if one exists, else add `apps/desktop/src/routes/LiveSession.hydrate.test.tsx` covering the de-dup reducer as a pure function.

**Interfaces:**
- Consumes: existing `get_session_with_data` (expose a typed `getSessionWithData(sid)` wrapper in `ipc.ts` if not already present — it's used by review; reuse that wrapper).
- Produces: a pure helper `mergeTranscript(existing: TranscriptLine[], incoming: TranscriptLine[]): TranscriptLine[]` deduped by id, exported for test.

- [ ] **Step 1: Write the failing test for the merge helper.**
  ```typescript
  import { mergeTranscript } from "./LiveSession";
  it("dedupes transcript lines by id", () => {
    const a = [{ id: "u1", text: "hi" }] as any;
    const b = [{ id: "u1", text: "hi" }, { id: "u2", text: "yo" }] as any;
    expect(mergeTranscript(a, b).map((l) => l.id)).toEqual(["u1", "u2"]);
  });
  ```

- [ ] **Step 2: Run, confirm fail.** `pnpm test LiveSession` → FAIL (`mergeTranscript` undefined).

- [ ] **Step 3a: Implement + export `mergeTranscript`** in `LiveSession.tsx` (dedupe by `id`, preserve order, incoming wins on conflict).

- [ ] **Step 3b: Remove overlay teardown from unmount.** In the effect returning the cleanup at ~1185, drop the `void closeCoachingOverlay();` line so navigation no longer closes the pill. Move that call into `handleStop` (after the stop IPC) and into the auto-stop handler path, so the overlay is torn down only on a real end. Verify `handleStop` still navigates to the report.

- [ ] **Step 3c: Hydrate on live mount.** Add an effect that, when `isLive && sessionId`, calls `getSessionWithData(sessionId)` once and seeds `lines` (via `mergeTranscript`), `reviewNudges`, and guidance from the persisted rows, then lets the existing live listeners append. Guard so it runs once per sid.

- [ ] **Step 4: Run tests + manual.** `pnpm test LiveSession` → PASS. Manual: start a call, speak, navigate to `/modes` and back → prior transcript still shown; pill did not disappear during the excursion.

- [ ] **Step 5: Typecheck/lint.** `pnpm typecheck` + `pnpm lint`.

- [ ] **Step 6: Commit.**
  ```bash
  git add apps/desktop/src/routes/LiveSession.tsx apps/desktop/src/lib/ipc.ts apps/desktop/src/routes/LiveSession.hydrate.test.tsx
  git commit -m "fix(session): keep pill alive across navigation and hydrate live view from DB

  Overlay teardown moves from LiveSession unmount to the actual stop path, and
  the live view now seeds transcript/nudges/guidance from persisted rows on mount
  so navigating away and back no longer blanks the call.

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

**PHASE 1 GATE:** Manually verify the reported scenario end-to-end (start call → open a custom-mode link → navigate to `/modes` → subscribe → return): call never visibly stops, bar/pill present throughout, transcript intact. This is the shippable milestone.

---

## PHASE 2 — Resume

### Task 5: `end_reason` column + telemetry attr

**Files:**
- Modify: `apps/desktop/src-tauri/src/store/mod.rs` (schema: add `end_reason TEXT` via guarded `ALTER TABLE`; change `finish_session` to accept + write it)
- Modify: `apps/desktop/src-tauri/src/commands.rs` (`stop_live_session` passes `user_stop`; auto-stop path passes `auto_stop`; cap watchdog passes `cap`)
- Modify: `apps/desktop/src-tauri/src/telemetry/events.rs` (`SessionEndedAttrs` gains `end_reason: EndReason` enum)
- Modify: `services/backend/src/routes/telemetry.ts` (extend the `session_ended` Zod attrs to allow the new enum)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, serde::Serialize)]
  #[serde(rename_all = "snake_case")]
  pub enum EndReason { UserStop, AutoStop, Cap, Orphan }
  // store:
  pub fn finish_session(&self, id: &str, ended_at: &str, duration_sec: i64, end_reason: &str) -> Result<()>;
  ```

- [ ] **Step 1: Write the failing store test.** Add a rusqlite in-memory test: create a session, `finish_session(id, ts, 42, "auto_stop")`, then `SELECT status, end_reason` → `("complete", "auto_stop")`. (Follow the existing store test harness in `store/mod.rs`; if none, construct `Store` against `:memory:`.)

- [ ] **Step 2: Run, confirm fail.** `cargo test -p nugget finish_session` → FAIL (arity/column).

- [ ] **Step 3: Implement.** Add the guarded column add next to the existing `mode` column migration (pattern: attempt `ALTER TABLE sessions ADD COLUMN end_reason TEXT`, ignore "duplicate column" error exactly as the existing code does). Update `finish_session` to `SET … end_reason = ?4`. Add `EndReason` enum to `events.rs` and the `end_reason` field to `SessionEndedAttrs`. Thread the value through the three call sites (`stop_live_session` → `UserStop`; the meeting-ended auto-stop finalizer → `AutoStop`; `spawn_cap_watchdog`/`session:cap_reached` finalizer → `Cap`). Extend the backend Zod `session_ended` schema to accept `end_reason` as one of the four strings.

- [ ] **Step 4: Run tests.** `cargo test -p nugget` → PASS; `pnpm --filter backend test` (or `pnpm backend:test` if defined) → PASS.

- [ ] **Step 5: Commit.**
  ```bash
  git add apps/desktop/src-tauri/src/store/mod.rs apps/desktop/src-tauri/src/commands.rs apps/desktop/src-tauri/src/telemetry/events.rs services/backend/src/routes/telemetry.ts
  git commit -m "feat(telemetry): record end_reason on session end

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

---

### Task 6: `resume_live_session` (Rust core)

**Files:**
- Modify: `apps/desktop/src-tauri/src/commands.rs` (new command + refactor `run_live_recording` to accept resume context)
- Modify: `apps/desktop/src-tauri/src/store/mod.rs` (`reopen_session`, `session_end_meta` helpers)
- Modify: `apps/desktop/src-tauri/src/lib.rs` (register command)
- Modify: `apps/desktop/src/lib/ipc.ts` (`resumeLiveSession` wrapper)

**Interfaces:**
- Consumes: `run_live_recording`, `get_session_with_data`, session map, `EndReason` (Task 5).
- Produces:
  ```rust
  // store:
  pub struct SessionEndMeta { pub status: String, pub ended_at: Option<String>, pub started_at: String, pub mode: String, pub duration_sec: i64 }
  pub fn session_end_meta(&self, id: &str) -> Result<Option<SessionEndMeta>>;
  pub fn reopen_session(&self, id: &str) -> Result<()>; // status='recording', ended_at=NULL
  // command:
  #[tauri::command]
  pub async fn resume_live_session(app: tauri::AppHandle, session_id: String, from_orphan: bool) -> Result<(), String>;
  ```
  TS: `export async function resumeLiveSession(sessionId: string, fromOrphan: boolean): Promise<void>;`
- Eligibility (pure, testable):
  ```rust
  const RESUME_WINDOW_SECS: i64 = 15 * 60;
  fn resume_eligible(meta: &SessionEndMeta, now: chrono::DateTime<chrono::Utc>, from_orphan: bool) -> bool {
      if meta.status != "complete" && !(from_orphan && meta.status == "recording") { return from_orphan && meta.status == "recording"; }
      if from_orphan { return true; }
      match meta.ended_at.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) {
          Some(end) => now.signed_duration_since(end.with_timezone(&chrono::Utc)).num_seconds() <= RESUME_WINDOW_SECS,
          None => false,
      }
  }
  ```

- [ ] **Step 1: Write the failing eligibility test.**
  ```rust
  #[test]
  fn resume_eligible_matrix() {
      let now = chrono::Utc::now();
      let base = |status: &str, ended: Option<String>| SessionEndMeta {
          status: status.into(), ended_at: ended, started_at: now.to_rfc3339(), mode: "discovery".into(), duration_sec: 10,
      };
      let recent = Some((now - chrono::Duration::minutes(5)).to_rfc3339());
      let stale  = Some((now - chrono::Duration::minutes(30)).to_rfc3339());
      assert!(resume_eligible(&base("complete", recent.clone()), now, false));   // recent report resume
      assert!(!resume_eligible(&base("complete", stale.clone()), now, false));   // too old
      assert!(resume_eligible(&base("recording", None), now, true));             // orphan
      assert!(resume_eligible(&base("complete", stale), now, true));             // orphan overrides age
      assert!(!resume_eligible(&base("planned", None), now, false));
  }
  ```

- [ ] **Step 2: Run, confirm fail.** `cargo test -p nugget resume_eligible` → FAIL.

- [ ] **Step 3: Implement eligibility + store helpers.** Add `resume_eligible`, `session_end_meta` (`SELECT status, ended_at, started_at, mode, duration_sec`), and `reopen_session` (`UPDATE sessions SET status='recording', ended_at=NULL WHERE id=?1`).

- [ ] **Step 4: Refactor `run_live_recording` for resume.** Add a param `resume: Option<ResumeContext>` where `ResumeContext { prior_started_at: chrono::DateTime<Utc>, prior_utterances: Vec<Utterance> }`. When `Some`: (a) set the `ActiveSession.started_at` to `prior_started_at` (so `finish_session` duration spans the whole call); (b) seed the in-memory `TranscriptBuffer` with `prior_utterances` as **context only** — mark them already-processed so the coach loop does not re-flag them (inspect `TranscriptBuffer` / coach loop for the "since last processed" cursor and set it past the preloaded lines); (c) skip the fresh-row assumptions. Existing callers pass `None`.

- [ ] **Step 5: Implement the command.**
  ```rust
  #[tauri::command]
  pub async fn resume_live_session(app: tauri::AppHandle, session_id: String, from_orphan: bool) -> Result<(), String> {
      let db = app.state::<std::sync::Arc<crate::store::Store>>();
      let db = std::sync::Arc::clone(&db);
      let meta = db.session_end_meta(&session_id).map_err(|e| e.to_string())?
          .ok_or_else(|| "session not found".to_string())?;
      if !resume_eligible(&meta, chrono::Utc::now(), from_orphan) {
          return Err("session not resumable".into());
      }
      let data = db.get_session_with_data(&session_id).map_err(|e| e.to_string())?;
      db.reopen_session(&session_id).map_err(|e| e.to_string())?;
      let started = chrono::DateTime::parse_from_rfc3339(&meta.started_at)
          .map(|d| d.with_timezone(&chrono::Utc)).unwrap_or_else(|_| chrono::Utc::now());
      let ctx = ResumeContext { prior_started_at: started, prior_utterances: data.utterances };
      run_live_recording(&app, session_id.clone(), plan_from(&data), None, started, &meta.mode /*, resume: Some(ctx) */)
          .await.map_err(|e| e.to_string())?;
      // telemetry emitted inside run_live_recording resume branch (Task 9)
      Ok(())
  }
  ```
  (Wire the `resume: Some(ctx)` argument per the Step 4 signature; `plan_from` reuses the persisted call plan.)

- [ ] **Step 6: Register + wrapper + tests.** Register in `lib.rs`; add `resumeLiveSession` to `ipc.ts`. `cargo test -p nugget` → PASS; `pnpm typecheck`.

- [ ] **Step 7: Commit.**
  ```bash
  git add apps/desktop/src-tauri/src/commands.rs apps/desktop/src-tauri/src/store/mod.rs apps/desktop/src-tauri/src/lib.rs apps/desktop/src/lib/ipc.ts
  git commit -m "feat(session): resume_live_session reopens and appends to the same session

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

---

### Task 7: Resume from the report screen (UI)

**Files:**
- Modify: `apps/desktop/src/routes/*` review/report component (the `ReviewSession` reached via `/session/:id`; locate it from `SessionRouter` in `App.tsx:77`)
- Modify: `apps/desktop/src/lib/ipc.ts` if a `ended_at`/status field isn't already on the session detail type
- Test: alongside the report component

**Interfaces:**
- Consumes: `resumeLiveSession` (Task 6); the session detail's `status` + `ended_at`; `useNavigate`; `useActiveSession().refresh` (Task 2).
- Produces: a **Resume call** button visible iff `status === "complete" && ageMinutes(ended_at) < 15`.

- [ ] **Step 1: Write the failing test.** Pure helper `canResumeFromReport(status: string, endedAt: string | null, now: number): boolean`; assert true for complete+recent, false for complete+stale and non-complete.

- [ ] **Step 2: Run, confirm fail.** `pnpm test` for that spec → FAIL.

- [ ] **Step 3: Implement helper + button.** Implement `canResumeFromReport`. In the report component render **Resume call** when it returns true; on click: `await resumeLiveSession(id, false); await refresh(); navigate(\`/session/\${id}?sid=\${id}\`)`. Match existing report button styling.

- [ ] **Step 4: Run, confirm pass + manual.** `pnpm test` → PASS. Manual: stop a call, land on report, click Resume within 15 min → live view reopens with the prior transcript, new speech appends.

- [ ] **Step 5: Typecheck/lint + commit.**
  ```bash
  git add apps/desktop/src/routes apps/desktop/src/lib/ipc.ts
  git commit -m "feat(session): Resume call button on the recent-call report

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

---

### Task 8: Orphan recovery on launch

**Files:**
- Modify: `apps/desktop/src-tauri/src/store/mod.rs` (`list_recording_sessions() -> Result<Vec<String>>`)
- Modify: `apps/desktop/src-tauri/src/commands.rs` (`list_orphan_sessions` command; `close_orphan_session` command finalizing with `end_reason='orphan'`)
- Modify: `apps/desktop/src/App.tsx` or a small `OrphanRecoveryGate` component shown at startup
- Create: `apps/desktop/src/components/OrphanRecoveryPrompt.tsx`
- Modify: `ipc.ts` wrappers

**Interfaces:**
- Consumes: `session_end_meta`, `finish_session(…, "orphan")` (Task 5), `resume_live_session(…, from_orphan=true)` (Task 6).
- Produces:
  ```rust
  #[tauri::command] pub async fn list_orphan_sessions(app: AppHandle) -> Result<Vec<OrphanSession>, String>; // {session_id, title, started_at}
  #[tauri::command] pub async fn close_orphan_session(app: AppHandle, session_id: String) -> Result<(), String>;
  ```
  Orphan = a `recording` row whose id is **not** in the session map (map is empty at boot, so effectively all `recording` rows on a fresh launch).

- [ ] **Step 1: Write the failing store test.** Insert two sessions (`recording`, `complete`), assert `list_recording_sessions()` returns only the recording id.

- [ ] **Step 2: Run, confirm fail.** `cargo test -p nugget list_recording_sessions` → FAIL.

- [ ] **Step 3: Implement store + commands.** `list_recording_sessions` (`SELECT id FROM sessions WHERE status='recording'`). `list_orphan_sessions` filters those absent from the live map (join titles/started_at). `close_orphan_session` → `finish_session(id, now, computed_duration, "orphan")`; on error leave the row `recording` (offered again next launch).

- [ ] **Step 4: Frontend prompt.** `OrphanRecoveryPrompt` lists orphans with **Resume** (→ `resumeLiveSession(id, true)` then navigate to `?sid=`) and **Close** (→ `closeOrphanSession(id)`). Mount it at startup after the activation/onboarding gates but before normal home render, only when `listOrphanSessions()` is non-empty. Do not block `/pill`.

- [ ] **Step 5: Tests + manual.** `cargo test -p nugget` → PASS. Manual: start a call, hard-kill the app (or `kill -9` the dev process), relaunch → prompt appears → Resume reopens the session; separately verify Close finalizes it and it stops reappearing.

- [ ] **Step 6: Typecheck/lint + commit.**
  ```bash
  git add apps/desktop/src-tauri/src/store/mod.rs apps/desktop/src-tauri/src/commands.rs apps/desktop/src-tauri/src/lib.rs apps/desktop/src/components/OrphanRecoveryPrompt.tsx apps/desktop/src/App.tsx apps/desktop/src/lib/ipc.ts
  git commit -m "feat(session): recover orphaned recording sessions on launch

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

---

### Task 9: `session_resumed` telemetry

**Files:**
- Modify: `apps/desktop/src-tauri/src/telemetry/events.rs` (new `SessionResumed` variant)
- Modify: `apps/desktop/src-tauri/src/commands.rs` (emit inside the resume branch of `run_live_recording`)
- Modify: `services/backend/src/routes/telemetry.ts` (Zod schema for `session_resumed`)
- Modify: `services/backend/src/routes/admin.ts` (surface the event; unknown types render as "no data" until wired)

**Interfaces:**
- Produces:
  ```rust
  pub struct SessionResumedAttrs {
      pub source: ResumeSource,       // Report | Orphan
      pub elapsed_since_end_sec: u32,
      pub prior_duration_sec: u32,
      pub carried_utterances: u32,
  }
  ```

- [ ] **Step 1: Write the failing test.** In `events.rs` tests, assert `SessionResumed(SessionResumedAttrs{…}).event_type()` (or the serialized `type` field) equals `"session_resumed"` and serializes source as `"report"`/`"orphan"` — mirror the existing event-serialization test pattern in that file.

- [ ] **Step 2: Run, confirm fail.** `cargo test -p nugget session_resumed` → FAIL.

- [ ] **Step 3: Implement.** Add the variant + attrs following the existing `SessionEnded` shape; emit it in the resume branch (compute `elapsed_since_end_sec` from prior `ended_at`, `prior_duration_sec` from `SessionEndMeta.duration_sec`, `carried_utterances` from the preloaded count; pass `source` down from the `from_orphan` flag). Add the Zod schema; add an admin panel row/definition.

- [ ] **Step 4: Tests.** `cargo test -p nugget` → PASS; backend test → PASS.

- [ ] **Step 5: Commit.**
  ```bash
  git add apps/desktop/src-tauri/src/telemetry/events.rs apps/desktop/src-tauri/src/commands.rs services/backend/src/routes/telemetry.ts services/backend/src/routes/admin.ts
  git commit -m "feat(telemetry): session_resumed event + admin surface

  Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>"
  ```

---

## Self-review notes

- **Spec coverage:** U1→T1, U2→T2, U3+U4→T4, U5→T5, U6→T6, U7→T8, U8→T7+T8, telemetry→T5+T9. All spec units mapped.
- **Duration correctness:** T6 Step 4 sets `ActiveSession.started_at` to the original row `started_at` so `finish_session` (which computes `now - started_at`) yields the full span — matches the spec's stated nuance.
- **Audit supersession:** no invalidation task needed — the next real stop's `spawn_audit_generation` inserts a newer `audits` row and readers take latest-by-`created_at` (verified). No plan gap.
- **Type consistency:** `finish_session` 4-arg signature is introduced in T5 and reused in T6/T8; `resume_eligible`/`SessionEndMeta`/`ResumeContext` defined in T6 and consumed in T7/T8; `resumeLiveSession(sessionId, fromOrphan)` signature stable across T6/T7/T8.
- **Open risk to verify during execution:** the exact session-start event name for T2 and the `TranscriptBuffer` "already-processed" cursor for T6 Step 4 — both must be read from source, not assumed.

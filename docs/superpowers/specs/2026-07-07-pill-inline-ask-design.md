# Design: In-pill "Ask Nugget" + naturalize Ask answers

Date: 2026-07-07
Status: DONE — shipped in `v0.2.0-beta.2`. Parts 1 & 2 + cross-window sync + telemetry all
on `main`. Focus behavior validated on-device by the user ("tested it, seems good").
Telemetry landed (backend deployed first, then the build cut): `AskAsked{origin}` +
`ModelCallCompleted{surface:ask}` + provider `complete_text` usage plumbing, plus the admin
"Ask usage by surface" panel. `min_version` floor intentionally NOT bumped yet — gated on
the auto-update end-to-end check per the release checklist.

## Problem

Two dogfooding issues with real-time "Ask Nugget":

1. **Answers read like a CRM.** The Ask pipeline (`coach/ask.rs`) feeds the model a
   transcript labeled with *seat tokens* — for Discovery mode those default to the
   literal ALL-CAPS `FOUNDER` / `PROSPECT`. The system prompt then instructs the model
   to "Refer to each party by their label (FOUNDER / PROSPECT)", so those tokens leak
   verbatim into prose. On a non-sales call (e.g. a designer check-in) calling the other
   person "PROSPECT" is jarring and wrong.

2. **Asking mid-call is buried behind the meeting.** In compact (pill) mode the pill's
   "Ask" button calls `expand_to_full`, which `unminimize + show + set_focus`es the main
   window. But the main window is a regular `NSWindow`; macOS refuses to place it on
   another app's fullscreen Space (the exact reason the pill itself is a non-activating
   `NSPanel`). So when Meet is fullscreen — the common case — the window comes up behind
   the meeting and the user has to hunt for it.

## Goals

- Ask answers refer to people naturally in all three surfaces (live full window, review,
  and the new pill surface).
- Ask a question **inside the pill** during a live call, with the answer rendered in the
  pill — no window switch, works over fullscreen Meet.
- Works on **macOS and Windows**.

## Non-goals

- Redesigning the full-window `GuidancePanel` ask UX (it already works).
- Any change to how asks are persisted or surfaced in review.
- Rate limiting (pre-existing TODO in `ask.rs`, out of scope here).

## Context: the pipeline already spans three surfaces

`ask_session` (`commands.rs`) → `coach::ask::answer_question` is shared by:

- **Live full window** — `LiveSession.tsx` → `GuidancePanel` (exists)
- **Post-call review** — `ReviewSession.tsx` → `GuidancePanel` (exists)
- **Pill** — *net-new UI in this work*

So the only new *surface* is the pill. The prompt fix (Part 1) lands in all three at once
because they share `coach/ask.rs`.

## Part 1 — Naturalize Ask answers (`coach/ask.rs`)

Prompt-only change. Keep the seat labels in the *transcript* we feed the model (needed for
grounding + `[mm:ss]` citations). Change only the *output* instructions:

- Address the user (the `user_label` party) as **"you"**.
- Refer to the counterpart by a **name if the transcript clearly reveals one**, otherwise a
  natural term ("she" / "he" / "they", or a role like "the designer" if evident). Never
  echo the ALL-CAPS seat token in prose.
- Keep intact: answer-only-from-transcript, explicit "not supported" when ungrounded,
  `[mm:ss]` citations, verbatim double-quoted quotes.

The system prompt still names both labels so the model knows whose lines are "you" vs the
other party — it just must not surface the tokens in prose. Existing unit tests
(`build_user_prompt_*`) assert transcript formatting and still hold; adjust
`system_prompt_names_both_seat_labels` only if wording requires.

## Part 2 — Inline ask in the pill

The pill (`routes/PillWindow.tsx`, window label `pill`, route `/pill`) is a separate Tauri
window on both platforms. React UI + Rust plumbing are platform-agnostic; only focus
behavior differs by OS (see Validation).

**UI** — layout top→bottom: `[header]` · `[nudge feed, flex]` · `[answer drawer, only when
present]` · `[ask input, always visible]`.
- Compact ask input pinned at the bottom of the pill (mirrors `GuidancePanel`'s form:
  textarea + send button, Enter submits, Shift+Enter newline). Always present.
- On submit: call the existing `ask_session` command directly (the pill is a webview with
  IPC), open the **answer drawer** with the same loading skeleton, then render the answer
  there. The drawer is a dedicated zone (not interleaved into the nudge feed) with a
  "You asked: …" label and a **✕** collapse control. It shows the **latest** Q&A only —
  older asks live in the full window / review, not stacked in the pill (keeps it lean).
- **Answer drawer is always scrollable** (`max-height` + `overflow-y-auto`) with its own
  scroll, so long answers scroll regardless of pill height and a new nudge in the feed
  above never scrolls the answer away.

**Grow / shrink behavior** (resolved with user):
- **Compact** (~240px) by default: nudge feed + input, no drawer.
- **Grows** to (~420px) the moment a question is submitted (drawer opens).
- **Stays expanded while an answer is showing** — deliberately does NOT auto-shrink on
  input blur (that would yank the answer away the instant the user moves the cursor to
  scroll it). Growth is tied to "a drawer is open", not "input has focus".
- **Shrinks back on explicit close** — the drawer's **✕** collapses it → pill returns to
  compact. Asking again reopens the drawer with the new answer.
- Auto-resets to compact on new session / Stop (`coaching:overlay_started` /
  `session:complete` already clear pill state).

- Repurpose the pill's current "Ask" header button → **"Expand"** (opens the full window
  via `expand_to_full(false)`), preserving the path to the richer full-window ask +
  guidance view.

**Plumbing**
- Thread the active `session_id` to the pill via the overlay lifecycle (today it only gets
  `started_at_ms` in `coaching:overlay_started`). Add `session_id` to that payload; the
  pill stores it and passes it to `ask_session`.
- Extract `renderMarkdown` out of `GuidancePanel` into a shared module (e.g.
  `lib/markdown.tsx`) so the pill and panel render answers identically.
- Broadcast a `coach:ask` global event carrying the new `SessionAskRow` after insert, so
  the pill and main-window ask lists stay in sync during a live call. (Both already persist
  to DB, so review is unaffected.) The main window switches to appending from this event to
  avoid divergence/dupes.

**Telemetry** (per CLAUDE.md: instrument new user actions, counts/enums only)
- Tag the ask telemetry event with a `surface` enum (`pill` / `full` / `review`). No
  content, per the no-content rule.

## Validation (the empirical risk)

Build the pill input **first** and confirm focus behavior before building the rest:

- **macOS:** non-activating `NSPanel` (`pill_panel.rs`, `can_become_key_window: true`,
  `becomes_key_only_if_needed: true`). Confirm a DOM `<textarea>` takes keystrokes without
  activating the app or bouncing off the fullscreen Meet Space. DOM focus does **not** call
  `set_focusable()` — stay clear of that landmine (it panics on the swizzled panel class).
- **Windows:** plain always-on-top window with `WDA_EXCLUDEFROMCAPTURE`. Confirm typing
  works and screen-capture invisibility still holds while the input has focus (clicking to
  type may activate the pill window — acceptable).

**Fallback** if a platform's panel won't take input cleanly: that platform degrades the
pill "Ask" to expand-to-full (current behavior), while the other keeps inline ask.

## Commit plan (direct to `main`, incremental)

1. Part 1 — prompt fix + test tweak.
2. Extract shared `renderMarkdown`.
3. `session_id` → pill plumbing.
4. Pill ask UI (input + inline answer + grow/scroll) — **validate focus here.**
5. `coach:ask` sync event + telemetry `surface`.

## Open questions resolved

- Pill growth is acceptable (user OK'd), provided answers are scrollable — reflected above.
- Grow/shrink: answer opens a drawer; stays expanded while showing; shrinks only on
  explicit ✕ close (or session reset). Never auto-shrinks on input blur.

## Deferred / fast-follow

- Pill-side ask history (drawer shows only the latest Q&A for now; full history is in the
  full window / review). Stack or page older asks in the drawer if dogfooding wants it.

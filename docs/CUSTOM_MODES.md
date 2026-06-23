# Custom modes

User-authored coaching modes. A founder, VC, PM, recruiter, or anyone else who takes a specific kind of call can describe (in plain English, plus optional reference URLs) the moves they want to be held accountable for, and Nugget compiles that description into a structured rulebook the live coach + guidance + audit pipelines execute against. Sits alongside the built-in `discovery`, `sales`, and `fundraising` modes.

Status: shipped as **(experimental)** in Phase 1. Subscribe-share works; full editor works; URL ingestion works; a dedicated custom-mode post-call audit ships (see [Audit](#audit)); replay-against-a-past-call ships as an experimental panel (see [Replay](#replay)). Phase 2 items (curated templates, two-way collab, per-mode configurable scorecard dimensions) are tracked in [ROADMAP.md](./ROADMAP.md).

---

## User flow

### Authoring

1. Top nav → **Modes** → `/modes`
2. **+ Create new mode** → editor opens
3. **Describe** the mode: free-form textarea (cap 4000 chars). The kind of call you take, the moves you want flagged, the patterns that mean "real signal" vs. "warm noise" in your context.
4. Optionally **paste reference URLs** (cap 5). Each one is fetched + summarized server-side via Anthropic Haiku and surfaces as a confirmable card. The compiler weaves the summaries into its input.
5. **Compile** → backend calls Claude Opus 4.8 (`claude-opus-4-8`) with the `COMPILER_SYSTEM_PROMPT` (server-side, see [Iteration](#iteration)). Returns a `CompiledMode` JSON with 5–12 rules.
6. **Edit** rule cards: name, family (from a closed enum of 6), trigger (natural-language describing the transcript pattern), nudge action (≤8-word imperative), examples (utterance + why-flagged), emoji. Reorder via arrow buttons. Header fields (label, persona, one-liner, emoji via the [EmojiPicker](../apps/desktop/src/components/EmojiPicker.tsx), accent color) are inline-editable. **Re-compile** preserves edits to rules whose `id` is unchanged; new rules from re-compile are appended; user-deleted rules stay deleted.
7. **Save** → backend persists as a `CustomMode`, mode appears in the picker on Home and in the Modes list.

### Using

In the mode picker on Home (or via the meeting-detected toast), custom modes appear alongside built-ins with the user-chosen emoji + accent color. Selecting one starts a session whose live coach + guidance use the custom mode's compiled prompt, with the non-negotiable safety floor (skeptical stance + counter-interpretation + NOT_A_VIOLATION + TONE_RULES + OUTPUT_FORMAT) wrapped around the user's rules at runtime — the compiler can't disable any of these because they're added by Rust code, not by the prompt body.

### Sharing

One-way live sync (subscribe-on-import). **Author → many subscribers, one direction.**

**Author publishes:**
1. On `/modes`, click **Share** on an owned mode → `ShareModeDialog` opens
2. The dialog renders a preview of exactly what will be sent (label / persona / one-liner / rule count — same fields the recipient sees on the public preview endpoint) plus a PII regex warning if it spots emails or phone-shaped strings in the description or rules
3. **Create share link** → backend mints a 128-bit token (random base64url, 22 chars). Idempotent: re-clicking returns the same token unless previously revoked.
4. Shareable URL: `${APP_BASE_URL}/m/<token>` (e.g. `https://nugget.rocks/m/AbCd…`). The URL is informational — there is no clickable web handler in v1. The recipient pastes it into their app (see below). A `nugget://m/<token>` URL handler is a Phase 2 follow-up.
5. Copy + send via Slack / email / wherever.

**Recipient subscribes:**
1. On `/modes`, click **Subscribe from link** → `SubscribeFromLinkDialog` opens
2. Paste the share URL or just the raw token. The dialog strips a `/m/` prefix if present.
3. Calls `GET /v1/modes/preview/:share_token` (unauthenticated route — limited fields, no full rule bodies) and renders the preview card
4. **Subscribe** → `POST /v1/modes/subscribe/:share_token`. Backend creates a subscriber row under the recipient's `install_id` with `subscribed_to_mode_id = author.id`. Subscriber row caches the author's current payload locally.
5. Mode now appears in the recipient's picker with a small `Subscribed` badge and renders as **read-only** in the editor. Edits to subscribed modes are blocked — the recipient must **Detach** to fork.

**Live sync semantics:**
- Author edits a shared mode → backend bumps `version` + updates `payload` → on every subscriber's next `GET /v1/modes` / `GET /v1/modes/:id`, the backend hydrates the subscriber's row with the author's current payload (subscription_status: `active`). The next session the subscriber starts uses the updated rules.
- Author revokes the share link → `share_revoked_at` set. Preview page 410s; future subscribers blocked. Existing subscribers' rows fall back to their cached payload with `subscription_status: 'degraded'` and a "no longer maintained" banner.
- Author soft-deletes the mode → subscribers get `subscription_status: 'orphan'`, same UX as revocation.
- Subscriber clicks **Detach** → backend snapshots the current upstream payload, clears `subscribed_to_mode_id`, sets `detached_at`. The row becomes a normal editable mode. Irreversible — can't re-subscribe to the same upstream without a second action from the author.

**Privacy:**
- Nothing is ever shared without the author's explicit click on Share + confirmation in the dialog.
- `GET /v1/modes/preview/:share_token` deliberately omits `coach_rules` and `source.free_form_description` — anyone with the link sees the headline metadata but not the authored rule bodies. The full rules only land on subscribe.
- Author's `install_id`, email, or any identity is never exposed in any response.
- PII sniffer in the share dialog (regex for emails + phone-shaped strings) surfaces a non-blocking warning before mint.

---

## Architecture

### Data model

A `CustomMode` is a JSON blob stored opaquely server-side in the `custom_modes.payload` TEXT column. Top-level indexable fields are also columns: `id`, `install_id`, `slug`, `label`, `share_token`, `subscribed_to_mode_id`, `version`, `created_at`, `updated_at`, `deleted_at`.

Body schema (owned by the Rust serde types in [`apps/desktop/src-tauri/src/coach/custom_mode.rs`](../apps/desktop/src-tauri/src/coach/custom_mode.rs)):

```rust
struct CustomMode {
  id, slug, label, emoji, accent_color,
  persona, one_liner,
  coach_rules: Vec<MethodologyRule>,
  guidance_focus: Vec<String>,            // 3–5 themes for the guidance surface
  shared_triggers: Vec<SharedTrigger>,    // references to hand-tuned constants
  user_label: Option<String>,             // seat label for the mic channel; None → FOUNDER
  counterpart_label: Option<String>,      // seat label for system audio; None → PROSPECT
  source: ModeSource,                     // for re-compilation
  version: u32,
}

struct MethodologyRule {
  id, name, family: RuleFamily,           // 6 closed-set values
  trigger: String,                        // plain-English transcript pattern
  examples: Vec<RuleExample>,
  nudge_action: String,                   // ≤8 words, imperative
  emoji_default: String,
  target: RuleTarget,                     // which speaker the rule watches; default User
}

enum RuleTarget {                         // snake-serialized; default User
  User, Counterpart, Any,                 // User→mic (Founder), Counterpart→system (Prospect)
}

enum RuleFamily {                         // kebab-serialized
  StopAndRedirect, TestTheSignal, PinToPast,
  Proactive, CommercialAction, ReAnchor,
}

enum SharedTrigger {                      // snake-serialized
  ComplimentWarmNoise, WishyWashy, PitchingWhenProbing,
  LeadingByFraming, GenericActivityClaims,
}
```

The backend treats the payload as opaque — body validation is the desktop's job. Top-level `id` / `slug` / `label` / `version` on the row are stitched over the stored payload before any read response, so slug-collision renames (server appends `-2`, `-3` on `UNIQUE(install_id, slug)` conflicts) are visible to the client.

### Seat orientation

Nugget's coach was originally built around one seat: the user is the performer being coached (mic = `FOUNDER`), and the counterpart's words are evidence, never flagged. A whole class of calls inverts that — a VC taking a pitch, a recruiter screening a candidate, a journalist vetting a source — where the user is the *evaluator* and the *other party* is the subject.

Two additive, defaulted fields model this:

- **`MethodologyRule.target`** (`user` | `counterpart` | `any`, default `user`) — which channel the rule fires on. `user`→Founder (mic), `counterpart`→Prospect (system audio), mirroring `lexical_match.speaker` and `lexical::speaker_matches`. The compiler infers the user's seat from the description and sets each rule's target; evaluator-seat modes key their "catch the hype/red-flags" rules to `counterpart` and still keep a few `user` rules (getting wooed, not probing).
- **`user_label` / `counterpart_label`** — display tokens substituted wherever the transcript is rendered into a prompt or surfaced to the user (coach, guidance, Ask, audit, export). `None` falls back to the historical `FOUNDER` / `PROSPECT`. The compiler emits `user_label = "YOU"` and a domain `counterpart_label` (`FOUNDER`, `CANDIDATE`, `SOURCE`…). Built-in modes keep their fixed mapping (`BuiltinMode::seat_labels` — fundraising `INVESTOR`, else `FOUNDER`/`PROSPECT`); `commands.rs::resolve_seat_labels` is the single resolver.

Everything defaults to today's behavior, so built-in modes and any custom mode compiled before seat support render byte-identical. **Existing custom modes must be regenerated to pick up counterpart targeting** — their stored rules have no `target` (→ `user`) and no labels (→ FOUNDER/PROSPECT). The runtime coach prompt switches to a seat-aware variant (permitting counterpart critique) only when a mode has counterpart/any rules or non-default labels (`coach::prompts::custom`, gated on `CustomMode::has_counterpart_rules`).

### Backend

- **Migration:** `services/backend/migrations/0008_custom_modes.sql` — table + sharing columns + three partial indexes (per-install non-deleted, share-token-active, subscription-active).
- **Service:** [`services/backend/src/services/custom_mode.service.ts`](../services/backend/src/services/custom_mode.service.ts) — CRUD + sharing + hydration. Hydration logic: when a subscriber row is read, the service looks up the author's row by `subscribed_to_mode_id`; if author is healthy, returns the author's current `payload` with the subscriber's local `id` / `slug` overlaid AND side-effects a write to the subscriber's cached payload so live sessions survive future author actions.
- **Routes:** [`services/backend/src/routes/modes.ts`](../services/backend/src/routes/modes.ts). Authenticated routes mount under `/v1/modes/*` behind `requireInstallAuth` ([`lib/install_auth.ts`](../services/backend/src/lib/install_auth.ts)). The `/preview/:share_token` route is the only unauthenticated route, mounted at top level.
- **Compiler prompt:** [`services/backend/src/lib/custom_mode_compiler_prompt.ts`](../services/backend/src/lib/custom_mode_compiler_prompt.ts). Server-owned so prompt iteration ships without a desktop release. The desktop's runtime expansion (`coach::prompts::custom::coach_system_prompt`) is a separate prompt and still lives in Rust.
- **URL ingestion:** SSRF-hardened. HTTPS-only; `dns.lookup` resolves the host and rejects private IPv4 (10/8, 172.16/12, 192.168/16, 169.254/16, 127/8, 100.64/10, 0/8) and private IPv6 (::1, fc00::/7, fe80::/10, IPv4-mapped re-validated). 8s timeout, 2MB body cap, content-type allowlist (html / markdown / plaintext / pdf). PDF currently graceful-degrades with a "paste content into description" note. Summarizer is Haiku via `ProviderKeyService.reveal`.
- **Rate limits** (in-memory token buckets, per install or per IP for the unauthenticated preview):
  - compile: 5/min per install
  - ingest-url: 10 calls/min AND 5 distinct URLs/min per install
  - subscribe: 20/day per install
  - preview: 30/min per IP

### Desktop

- **Storage layer:** [`apps/desktop/src-tauri/src/store/custom_modes.rs`](../apps/desktop/src-tauri/src/store/custom_modes.rs) — `<app_data_dir>/custom_modes.json` write-through cache. Backend is source of truth; cache exists for the session-start fast path (avoid blocking recording on network RTT) and for offline-tolerant reads on `list_custom_modes` + `get_custom_mode`. Writes (`save`/`update`/`delete`/`subscribe`/`detach`/`share`) fail hard if backend is unreachable — there is no offline-write queue.
- **Tauri commands** ([`commands.rs`](../apps/desktop/src-tauri/src/commands.rs)): `list_custom_modes`, `get_custom_mode`, `save_custom_mode`, `update_custom_mode`, `delete_custom_mode`, `compile_custom_mode_preview`, `ingest_url`, `share_custom_mode`, `revoke_custom_mode_share`, `preview_shared_mode`, `subscribe_to_shared_mode`, `detach_custom_mode`. All thin wrappers over the corresponding backend route via [`backend::authed_request`](../apps/desktop/src-tauri/src/backend/mod.rs) (or `unauthed_url` for preview).
- **Runtime selector:** in `commands.rs::run_live_recording`, the existing prompt selector branches on `SessionMode::Custom(id)` and loads the cached `CustomMode` via the synchronous `load_custom_mode_sync` helper, then calls `coach::prompts::custom::coach_system_prompt(&mode)` and `guidance_system_prompt(&mode)`. Session start never blocks on a network call — relies on the cache being fresh from a recent picker open or `list_custom_modes`.
- **Runtime expansion:** [`coach::prompts::custom`](../apps/desktop/src-tauri/src/coach/prompts/custom.rs). Wraps the user's rules in non-negotiable safety framing structurally: skeptical-stance preamble + counter-interpretation guard + `NOT_A_VIOLATION` false-positive list + `TONE_RULES` + `OUTPUT_FORMAT` are all added by Rust code. A user's compiled mode cannot disable these.

### Frontend (React)

- **Route:** [`apps/desktop/src/routes/Modes.tsx`](../apps/desktop/src/routes/Modes.tsx). Lists owned + subscribed modes with status badges, Edit / Share / Delete / Detach actions, "+ Create new mode" + "Subscribe from link" buttons. Also shows a read-only "Built-in modes" reference section (discovery / sales / fundraising) at the bottom — hard-coded card list, not backed by `CustomMode` payloads since built-ins are hand-tuned Rust prompts. The data here duplicates the picker's `BUILTIN_OPTIONS` and must be kept in sync if a new built-in ships.
- **Editor:** [`components/ModeEditor.tsx`](../apps/desktop/src/components/ModeEditor.tsx). Two-pane: compose (description + URL ingestion list + Compile) + edit (header + rule-card list + Save). Re-compile merges by `rule.id`.
- **Rule card:** [`components/RuleCardEditor.tsx`](../apps/desktop/src/components/RuleCardEditor.tsx). All fields editable; arrow reorder; add/remove examples.
- **URL ingestion list:** [`components/UrlIngestionList.tsx`](../apps/desktop/src/components/UrlIngestionList.tsx). Accumulating list, cap 5.
- **Sharing dialogs:** [`components/ShareModeDialog.tsx`](../apps/desktop/src/components/ShareModeDialog.tsx), [`components/SubscribeFromLinkDialog.tsx`](../apps/desktop/src/components/SubscribeFromLinkDialog.tsx).
- **Emoji picker:** [`components/EmojiPicker.tsx`](../apps/desktop/src/components/EmojiPicker.tsx). Curated emojis in 12 themed groups + free-text fallback.
- **Nav:** Top-bar entry in [`components/AppShell.tsx`](../apps/desktop/src/components/AppShell.tsx) (`Calls / Reports / Modes / Settings / Help`).

---

## Lexical "avoid these words" rules

Some rules are literal — "flag every time I say *synergy*", "catch *um/uh/like*", "stop me saying *circle back*". These don't fit the periodic LLM coach: the 12s tick plus the ~90s same-rule debounce fires them at most once or twice a call, so a "flag every occurrence" rule badly under-fires.

For these, the compiler attaches a `lexical_match` to the rule:

```json
"lexical_match": { "patterns": ["synergy", "synergistic", "synergies"], "speaker": "user" }
```

At runtime (`coach::lexical::LexicalMatcher`, built per session from the custom mode and run in the utterance-forwarding task — both file-replay and live paths) each finalized utterance is scanned for whole-word, case-insensitive matches. A match fires a **count-aware** nudge ("×3 — swap in a concrete benefit") immediately, with a short ~4s per-rule debounce so a stutter-repeat isn't machine-gunned. This bypasses the LLM tick and the same-rule debounce entirely, so every occurrence is caught.

Scope and guardrails:
- **Custom modes only**, **avoid-polarity only.** The compiler emits `lexical_match` only when the rule is genuinely about literal surface strings *and* the intent is to stop saying them; judgment/behavior/timing rules ("flag leading questions", "a claim without a number") omit it and stay on the normal coach. When in doubt the compiler omits it (rule 11 in the compiler prompt).
- Built-in modes never produce lexical rules.
- The matcher emits ordinary `Nudge`s into the same channel as the coach loop, so lexical nudges show in the pill/feed, persist, and reach the audit like any other.
- Inflections are expanded explicitly by the compiler (not stemmed); `speaker` defaults to the user.

---

## The safety floor

Per `CLAUDE.md`: "Mom Test prompts rely on explicit skepticism framing + evidence requirement + counter-interpretation requirement to fight LLM agreeability bias. Don't remove these in 'simplification' refactors."

Custom modes inherit this rule and enforce it **structurally**, not via prompt convention:

- The runtime template in `coach::prompts::custom::coach_system_prompt` always prepends the skeptical-stance section (with the counter-interpretation guard) and always appends `NOT_A_VIOLATION` + `TONE_RULES` + `OUTPUT_FORMAT`. The compiled rules go in the middle.
- The compiler prompt enumerates the same constraints and refuses cheerleader-y rules at compile time, but that's belt; the runtime wrapper is the suspenders.
- The output schema is fixed (max 8-word `text`, mandatory `evidence_quote`, `severity` enum). A custom rule cannot widen these.
- Shared trigger references are resolved by code; rules that name `compliment_warm_noise` get the hand-tuned canonical text spliced in, not whatever the compiler hallucinated.

The agreeability-bias risk is real because the compiler is itself an LLM compiling LLM-driven prompts. The runtime wrapper is the load-bearing defense, not the compiler.

---

## Audit

Custom modes get a dedicated post-call audit ([`apps/desktop/src-tauri/src/audit/custom.rs`](../apps/desktop/src-tauri/src/audit/custom.rs)) rather than reusing the discovery scorecard. The dispatch in `commands.rs` (both `spawn_audit_generation` and `regenerate_audit`) is four-way: sales → fundraising → custom (`if let Some(cm)`) → discovery default.

**The mode's own `coach_rules` are the rubric.** `build_system_prompt(&mode)` turns each compiled rule into a row the auditor must assess — there is no fixed scorecard. The output (`CustomAudit`) carries:

- `vitals: CustomVitals` — a small generic block (`founder_talk_ratio`, `question_count`), the only fixed numbers since they're mode-agnostic.
- `rule_assessments: Vec<RuleAssessment>` — one per compiled rule: `{ rule_id, rule_name, arose, handling, note, quote }`. The auditor decides whether each rule's pattern arose and how well the user handled it, citing a transcript quote.
- `call_summary` (`headline` / `keyTakeaways` / `nextSteps`) — the same content-vs-methodology split as the discovery audit, scaled to call length (no fixed bullet caps).
- `headline`, `summary`, `highlights`, `recommended_next_steps`.

The audit's `FRAMING` constant re-asserts the non-negotiable skeptical stance + evidence requirement + counter-interpretation verbatim, and it treats the live nudges that fired during the call as ground-truth signal when grading rule handling. The audit runs on whichever model the `audit` surface is assigned (routed through the proxy, same as the other modes' audits) — it is not pinned to a specific model in code.

Rendered by [`components/CustomReport.tsx`](../apps/desktop/src/components/CustomReport.tsx), selected in `CoachingReport.tsx` on `audit.mode === "custom"`.

## Replay

`ReplayPanel` ([`components/ReplayPanel.tsx`](../apps/desktop/src/components/ReplayPanel.tsx), mounted in [`routes/ReviewSession.tsx`](../apps/desktop/src/routes/ReviewSession.tsx)) re-runs the live coach over a finished call's persisted transcript and shows what *would* have fired. Experimental affordance — useful for iterating on a mode without taking a fresh call.

- **Command:** `replay_session_nudges(session_id, mode)` ([`commands.rs`](../apps/desktop/src-tauri/src/commands.rs)) → `Vec<NudgeRow>`. Resolves the coach system prompt for the requested mode via [`coach::replay::resolve_coach_system_prompt`](../apps/desktop/src-tauri/src/coach/replay.rs) (works for any builtin or custom mode), runs on the `live` surface model.
- **Fidelity:** `coach::replay::drive_replay` steps a synthetic call-clock in `COACH_TICK` increments, pushing finalized utterances at the tick boundary at/after each `t_end`, then applies the identical 90s rolling window, Context/New split, per-rule `DEBOUNCE_SECS`, and evidence anchoring the live loop uses — so the replayed nudges match what the live coach would have produced. Sequential by design (not latency-sensitive; avoids proxy rate limits).
- **Scope:** nudges only. Replay does not re-run the post-call audit.

---

## Iteration

### Tuning the compiler prompt

The compiler prompt lives in [`services/backend/src/lib/custom_mode_compiler_prompt.ts`](../services/backend/src/lib/custom_mode_compiler_prompt.ts). Edit, redeploy the backend, retest by compiling a fresh mode. No desktop release needed.

The prompt enumerates: the strict output schema, the 6 rule families, the 5 shared triggers, the non-negotiables (skeptical stance, evidence cite, counter-interpretation), the plain-language-action rule, and one full worked example (`VC Pitch Coach`). When tweaking, keep the worked example load-bearing — few-shot examples drive output quality more than instructions alone.

### Tuning the runtime expansion

The runtime template in [`coach::prompts::custom`](../apps/desktop/src-tauri/src/coach/prompts/custom.rs) controls what wraps the user's rules. Edit, rebuild the desktop. Test by running a real call against a saved custom mode and observing what the live coach flags.

A manual snapshot test is available: `cargo test dump_vc_coach_prompt -- --ignored --nocapture` renders the runtime-expanded prompt for a fixture `VC Pitch Coach` mode so you can eyeball it.

### Dogfooding loop

1. Create or pick a saved custom mode
2. Start a real call (or replay an audio file via [`audio/file_source.rs`](../apps/desktop/src-tauri/src/audio/file_source.rs) for repeatable testing)
3. Watch the live coach: are nudges firing on the right moments? Too aggressively? Missing obvious patterns?
4. Iterate: edit individual rules (`/modes` → Edit) for fine adjustments; recompile from a refined description for structural changes; tune the compiler prompt for compounding improvements across everyone's modes.

---

## Known limitations / future work

These are deferred to Phase 2 unless dogfooding signal pushes one forward:

- **No clickable share-link handler.** `nugget://m/<token>` URL scheme + custom Tauri handler would make share links one-click for the recipient.
- **`ShareModeDialog` opens un-minted every time.** No `share_token` on the list payload, so the dialog has to re-mint (idempotent, but adds a click). Fix: add `share_token` + `share_url` + `share_created_at` to the list response.
- **No curated template gallery.** Phase 2 ships 3–5 hand-tuned templates (VC pitch coach, PM user interview, recruiter screen, support escalation, journalist source interview) via the same subscribe path — they're modes owned by an internal install, surfaced in the create-mode flow as "Start from a template."
- **Audit dimensions aren't user-configurable yet.** Custom modes get their own post-call audit (`audit/custom.rs`, see [Audit](#audit)) — a generic `CustomVitals` block plus per-rule pass/miss assessments derived from the mode's own `coach_rules`, not the discovery scorecard. What's still deferred is letting the author *define* their own scorecard dimensions; today the vitals (`founder_talk_ratio`, `question_count`) are fixed and the rest is keyed off the compiled rules. Phase 2 introduces author-configurable scorecard dimensions per mode.
- **`coach::ask` (the user-driven Q&A surface) is mode-agnostic.** Its system prompt hardcodes "discovery-call analyst." Phase 2 reads the active mode's persona + rules into the Ask prompt.
- **Replay UI is experimental + nudges-only.** Replay-against-a-past-session ships (`ReplayPanel` in `ReviewSession`, see [Replay](#replay)) but is gated as experimental and re-runs only the live coach over the historical transcript — it doesn't re-run the post-call audit. Surfacing the would-have-fired audit alongside the replayed nudges is deferred.
- **No two-way collaborative editing.** One-way subscribe-on-import is intentional for v1 (see [DECISIONS.md](./DECISIONS.md) and the design plan). Two-way needs a permissions model + conflict UI + real-time sync.
- **Diff-on-update banner.** When an author pushes an update to subscribers, they currently see only an opaque "the mode changed." Phase 2 adds a visible diff ("2 new rules, 1 removed — review") to mitigate the live-sync poisoned-mode risk at scale.
- **No "pause updates" without detaching.** Subscribers either get all updates or detach into a fork. Middle ground (subscribe but pin to a version) is Phase 2.
- **PII sniffer is permissive.** Phone regex catches version strings like `v0.1.0-beta.27`. Non-blocking warning, but worth narrowing if it annoys.

---

## When changing this feature

Update this doc in the same PR. `docs/CUSTOM_MODES.md` is treated as first-class — any change to the data model, routes, sharing semantics, or safety guarantees must be reflected here immediately.

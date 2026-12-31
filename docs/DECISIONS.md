# Nugget — Decision Log

This is the "why" behind every major architectural choice. Intended audience: your future self, your colleagues, and anyone who joins the project and asks "why did they do it *this* way?"

Every future architectural change should append a dated entry at the bottom so the history stays legible.

---

## Why a native desktop app (not a browser extension or web app)

- **Stealth recording requires OS-level system audio access.** Browsers can only capture tabs or explicitly-shared audio streams; they can't pull the mixed system output the way Granola does. That alone kills the web-app option for a "bot-free recording" wedge.
- **Screen-capture invisibility requires native window flags.** `NSWindowSharingNone` (macOS) and `WDA_EXCLUDEFROMCAPTURE` (Windows) are OS primitives; browsers don't expose them. This matters because the floating pill needs to be invisible to the user's *own* screen-share — otherwise the pill becomes a live demo of "I'm being coached right now" to every prospect they share their screen with.
- **Global hotkeys and menu-bar/tray presence** are native-only.
- **Trust.** Users running sensitive discovery calls trust local-first apps more than "another tab in the browser."
- **Trade-off:** We pay in install friction, auto-update complexity (code signing, notarization on both platforms), and a bigger build matrix. Worth it — the product is impossible to make as a web app.

## Why Tauri 2 (not Electron, Flutter, native-per-platform)

| Option | Binary size | Memory | Native audio access | Mac/Windows parity | Dev velocity |
|---|---|---|---|---|---|
| **Tauri 2** ⭐ | ~10 MB | Low | Rust has great `cpal`, `screencapturekit-rs`, `wasapi-rs` crates | Excellent | High once Rust is bootstrapped |
| Electron | ~150 MB | High | Possible via native node addons — you write or adopt platform-specific C++ | Good | Highest (everyone knows Node) |
| Flutter desktop | ~40 MB | Medium | Platform channels required per OS — meaningful extra work | OK | Medium |
| Native per-platform | Smallest per-binary | Lowest | Best possible | 2× UI work | Slow |

**Why Tauri won:**
- Rust backend is a great fit for the performance-sensitive parts (audio ring buffers, WebSocket transcription streaming, SQLite with encryption) *and* it's a clean boundary for secrets — API keys can live exclusively in the Rust layer and never touch the webview.
- Tauri 2's plugin ecosystem covers global shortcuts, tray icons, auto-updater, notifications, and secure storage — all the boring glue.
- The smaller binary matters for a stealth-oriented product. A 150 MB Electron install is a commitment; a 10 MB Tauri install disappears into your menu bar.
- One codebase, two targets. Native-per-platform was never realistic for a pre-PMF app.

**Trade-offs we're accepting:**
- Rust learning curve for JS-first contributors. Mitigated by keeping business logic in TypeScript where possible and using Rust only for audio + secrets + DB.
- Smaller ecosystem than Electron. For our surface (audio, SQLite, HTTP, WebSocket) everything we need exists.
- Tauri 2 is newer than Electron. Pin versions aggressively.

**If we ever need to migrate:** The Rust backend is plain Rust and could be wrapped by an Electron app via N-API. The React frontend is portable. No lock-in beyond the Tauri IPC bridge.

## Why Rust for the desktop backend crate

- **Audio ring buffers + real-time streaming** benefit from predictable performance and no GC pauses.
- **Secret handling** is easier in a language where secrets never accidentally cross an IPC boundary into a JS runtime that could log them.
- **SQLite ecosystem** (`rusqlite`, `sqlx`) is mature.
- **WebSocket streaming** (`tokio-tungstenite`) is battle-tested.
- **Cross-platform audio crates** (`cpal`, OS-specific bindings) are the cleanest option.
- **Tauri requires it.** We'd use Rust whether we wanted to or not once we picked Tauri.

**Alternative considered:** Go backend with Wails. Wails is fine but its Mac audio story is weaker and the ecosystem is smaller. Rust won on audio-crate depth.

## Why TypeScript + React for the frontend

- Tauri's webview runs web tech natively.
- React is the most-hired-for, best-documented UI runtime; easy to onboard collaborators.
- TypeScript catches wiring errors in the IPC layer between Rust and frontend.
- Framer Motion, Tailwind, and the rest of the design tooling are all first-class in React.

**Alternative considered:** Svelte. Lighter and faster, would produce a smaller bundle. React won on ecosystem maturity and collaborator availability. Revisit for v2 if bundle size becomes a real constraint.

## Why Deepgram Nova-3 for transcription

| Option | Streaming latency | Diarization | Price | Retention | Fit |
|---|---|---|---|---|---|
| **Deepgram Nova-3** ⭐ | ~300 ms | Strong, built-in | $0.0043/min | Zero-retention flag available | Best overall |
| AssemblyAI Universal Streaming | ~400 ms | Strong | Similar | ZDR available | Solid alternative |
| OpenAI Whisper API | Batch-only | None (external required) | $0.006/min | 30 days default | Wrong tool — no streaming |
| whisper.cpp (local) | ~1–2 s | Weak (needs pyannote bolt-on) | Free | Local | Privacy-mode fallback |
| Apple Speech framework | Real-time | None | Free | Local | macOS-only — can't be default |
| WhisperX | Offline | Strong (pyannote) | Free | Local | Batch-only — can't be default |

**Why Deepgram:**
- Lowest latency of the cloud options. The live nudge loop is gated on transcript freshness — a slow transcriber means stale nudges.
- Diarization is first-party and reliable. Diarization is the *specific* signal the Mom Test uses — "how much is the founder talking vs the prospect." Without it, half our analysis collapses.
- Zero-retention header makes the privacy story defensible.
- What Granola uses in production.

**Trade-offs:**
- Cloud dependency — users need internet, and sensitive audio does leave the device (mitigated by ZDR).
- Vendor risk — if Deepgram changes pricing or terms, we swap to AssemblyAI. The `Transcriber` trait makes this a one-file change.

**When we'd swap:**
- If pricing doubles → evaluate AssemblyAI.
- If a credible user asks for local-only → ship whisper.cpp mode.
- Never to OpenAI's Whisper API — no streaming, wrong tool.

## Why Claude (Haiku/Sonnet/Opus) as default models

- **Structured output is best-in-class.** Anthropic's JSON mode + tool use produce fewer schema violations than the alternatives on our kind of prompt (evidence-citation + counter-interpretation). This matters a lot for the strict nudge schema.
- **Prompt caching is mature and cheap.** 90% discount on cached system prompts, and our use case (one big Mom Test system prompt reused every 12 seconds) is exactly what prompt caching was designed for. Anthropic's cache semantics are the most predictable of the three.
- **Agreeability bias mitigation.** It's a problem everywhere, but Claude's explicit skepticism framing + evidence-citation pattern + `<thinking>` tags make it the easiest to steer away from false positives.

**Why Haiku 4.5 for live nudges:**
- TTFT under a second, fast enough that a nudge can land while the conversational moment is still current.
- ~10× cheaper than Sonnet, which matters because live nudges dominate per-call API volume (hundreds of calls vs one for the audit).
- Strong enough for pattern-matching the Mom Test genre ("did the founder just accept a hypothetical?").

**Why Sonnet 4.6 for post-call audit:**
- Strong long-context reasoning (30-min transcripts ≈ 6K tokens).
- Best structured Methodology Audits in early testing.
- ~1/5th the cost of Opus for ~80% of the quality on this task.

**Why Opus 4.6 as optional power mode:**
- For users who care more about quality than cost or latency.
- Gated behind a setting, not the default, because per-call cost on Opus is meaningful.

**What would make us swap:**
- Gemini 2.5 Flash beats Haiku on the eval set → flip live layer to Gemini.
- GPT-5 beats Sonnet on Methodology Audit eval → flip post-call layer.
- A credible local model (Llama 4 or similar) beats Haiku → add a local-nudge option for the privacy tier.

## Why multi-provider model abstraction from day one

We ship a `ModelProvider` trait with Anthropic/OpenAI/Google impls so flipping a layer to a different provider is a config change, not a rebuild. Once the Mom Test eval set exists, we measure precision/recall across providers per layer and the defaults follow the data. This also means:

- No provider lock-in.
- Users on the managed tier can be auto-routed to the best-performing provider per layer without a client update.
- Commercial customers with provider preferences (e.g. "we already have an Azure OpenAI contract") can be accommodated with a config change.

## Why the thin backend (not pure-client or full-cloud)

- **Pure-client** (BYO keys, no server) is what we ship for dogfooding. Fastest to ship, zero ops cost, strongest privacy. But: no sharing, no managed tier, no metered billing.
- **Full-cloud** (accounts, cloud sessions, team dashboards) is what we'd ship if we were already commercial. But it means storing sensitive call content from day one, which balloons the compliance surface.
- **Thin backend** splits the difference: it handles *only* auth, license/usage metering, shared-artifact storage, and (in managed tier) API key proxying. Raw transcripts and audits still live on-device.

**What the thin backend actually does:**
1. Magic-link auth (email → token → signed session)
2. Workspace membership + invites
3. Shared-artifact storage (encrypted artifact bodies, access checks, revocation)
4. Static share viewer (web page for anyone-with-link mode in v1.5)
5. API key proxy for managed tier (Stripe-gated, usage-capped)
6. License check for the desktop app

**What the thin backend does NOT do:**
- Store raw audio
- Store unshared transcripts or audits
- Store user prompts
- Hold any content that didn't come through an explicit "share" action

## Why Hono + TypeScript for the backend

- Modern, lightweight, first-class TypeScript.
- Small surface area — no bloat, no heavy ORM, fast cold starts.
- Edge-runtime-compatible if we ever want to deploy to Cloudflare Workers.
- Excellent Zod integration for request validation.
- Much better DX than Express; much lighter than NestJS.

**Alternative considered:** Rust with Axum. Language parity with the desktop app would be nice, and Axum is wonderful, but the iteration speed on backend features (Stripe, Resend, Postmark, Zod validators) is meaningfully faster in TS. We keep the option open to rewrite in Rust if a specific subsystem (e.g. the API proxy hot path) needs it.

## Why magic-link auth (not passwords, OAuth, SSO)

- **Passwords** are a compliance and UX tax. Reset flows, hashing, breach risk. Not worth it.
- **Google/Microsoft OAuth** is nice UX but forces us to pick providers, and adds OAuth consent screens, scope requests, and a refresh-token layer we don't need.
- **SSO** (Okta, etc.) is enterprise-tier. Overkill for pre-PMF.
- **Magic links** are what Linear, Notion, and Granola all use. One backend flow serves sign-up, sign-in, and invite acceptance. Minimal surface area. Revocable. Works for any email domain (including gmail+gmail early teams).

**Trade-off:** dependency on email delivery. Mitigate by using a deliverability-focused provider (Resend or Postmark), not raw SMTP.

## Why Resend for email

- Deliverability-focused transactional email provider.
- Generous free tier (3K emails/mo) and modern DX.
- If invites start landing in spam, we upgrade to Postmark (famous for inbox placement).
- Not SES / Mailgun / SendGrid — all workable but Resend's DX is notably better for a small team.

## Why local SQLite + field-level encryption (not SQLCipher, not cloud-first)

- **Cloud-first** means storing sensitive content from day one → compliance burden.
- **SQLCipher** encrypts the whole DB file but adds a native C dep that complicates Tauri's code signing and notarization on both OSes. Each new native dep is another thing that can break signing on macOS release.
- **Field-level AES-GCM** encrypts only the sensitive columns (transcript bodies, nudges, audit text) with a key held in OS keychain. Metadata (timestamps, session IDs, speaker-time stats) stays plaintext for queryability. No native deps beyond the `aes-gcm` Rust crate.
- **Threat model:** stolen laptop, curious roommate, unencrypted backup. Field-level covers all three. SQLCipher would also cover "attacker with DB-file access plus shell access plus attached debugger" but that's not a threat model we're prioritizing for v1.

**When we'd upgrade to SQLCipher:** if a commercial customer requires it in a contract. Not a day-one decision.

## Why manual start (not auto-detect, not calendar)

- **Auto-detect** (watching for Zoom/Meet/Teams processes) creates false positives on personal calls and requires cross-platform process-enumeration code that's a constant maintenance tax.
- **Calendar integration** requires OAuth to Google + Microsoft, a backend to handle the dance, and calendars are wrong ~30% of the time for founders (rescheduled, overrun, intro-chain calls).
- **Manual start** is what Granola does, and Granola's users don't complain about it. One hotkey or one click.
- Manual gives the user a clean moment to run the consent disclosure line, which matters both legally and ethically.

## Why BYO keys for dogfooding, managed for commercial

- **Dogfooding (now):** BYO API keys (Deepgram + Anthropic). Zero COGS risk, zero metered billing infra, strongest privacy story. Users paste keys once, stored in OS keychain.
- **Commercial (later):** Managed tier at ~$29/mo flat with a 1,500 min/mo transcription cap. Backend proxies all API calls, applies cap, handles billing via Stripe. Free tier with BYO keys stays around as a growth channel.
- **Per-user COGS estimate:** ~$9/mo typical, ~$22/mo heavy user (40–80 calls/mo, 30 min avg).

---

## Change log

Append dated entries below whenever you make a decision that reverses, amends, or meaningfully extends any of the above.

### 2026-07-02 — Deepgram: opt out of the Model Improvement Program (`mip_opt_out=true`), not just retention
The transcription privacy story above rested entirely on the `dg-retention: none` header. That header only governs whether Deepgram *stores* request content after processing — it is a separate control from the **Model Improvement Program (MIP)**, which governs whether Deepgram may *train* on request content. Retention=none does not, on its face, exclude our audio from training use (the same distinction that AU-compliance guidance calls out). We were sending neither the param nor carrying a contractual training-exclusion, so every stream ran at the account's MIP default.

**Change:** both stream URLs (mono + stereo) now carry `mip_opt_out=true`, built in one place via `build_listen_url()` in `transcribe/deepgram.rs` with a unit-test regression guard so nobody drops it in a refactor (mirrors the retention-header care). This is the belt; the suspenders — a written no-training / model-improvement-exclusion commitment in the Deepgram DPA — is still an open action item and the enforceable guarantee we'd show for compliance. Note `lib/legal.ts`'s "we don't train" language is scoped to the LLM completion providers ("models we own or control"); Deepgram is covered only by generic third-party language, so the param is currently our only technical control over transcription-side training.

<!-- Example:
### 2026-05-12 — swapped Haiku → Gemini 2.5 Flash for live nudges
On the eval set, Gemini 2.5 Flash hit 94% precision vs Haiku's 91% at half the per-call cost.
Prompt caching behavior verified. Config default updated in `apps/desktop/src-tauri/src/coach/defaults.rs`.
-->

### 2026-05-28 — session modes go open: built-in Fundraising + user-authored custom modes

Discovery was the only call type the coach understood; Sales (MEDDPICC) was added behind a closed enum. This change makes the mode set **open** and ships two things at once: a built-in **Fundraising** mode and a **custom mode** system where users author their own coaching rulebook. Full feature detail lives in [CUSTOM_MODES.md](./CUSTOM_MODES.md); the decisions worth recording here:

**Open enum (`Builtin(BuiltinMode) | Custom(String)`), not a flat string.** The Rust `SessionMode` is a discriminated enum (mirrored as a TS discriminated union `{ kind: "builtin"; id } | { kind: "custom"; id }`). Closed match arms at the call sites force every new surface (prompt selection, audit dispatch, state-loop gating) to handle the custom case explicitly rather than silently defaulting. Each built-in mode owns parallel prompt + audit modules — `coach/prompts/{sales,fundraising}.rs` + `audit/{sales,fundraising}.rs` — so a new built-in is additive, not a rewrite of a shared prompt.

**The custom-mode compiler lives server-side; the safety floor lives in Rust.** A user describes their mode in plain English (+ optional reference URLs, fetched & summarized via Haiku under SSRF guards); the backend compiles that into a structured rulebook via Claude Opus 4.8 (`services/backend/src/lib/custom_mode_compiler_prompt.ts`). Server-side so we can tune the compiler without a desktop release. But the non-negotiable skeptical-stance + evidence + counter-interpretation framing (the CLAUDE.md agreeability-bias defense) is **wrapped around the user's rules at runtime by Rust code** (`coach/prompts/custom.rs`), not by the compiler — a compiled mode structurally cannot disable it. The compiler is belt; the runtime wrapper is suspenders.

**Mode-aware audit instead of forcing the discovery scorecard.** Custom modes get `audit/custom.rs`, whose rubric *is* the mode's own compiled rules (per-rule arose/handling assessments) plus a small mode-agnostic vitals block — not `specificity_score`/`leading_question_rate`/etc., which only make sense for discovery. Author-configurable scorecard dimensions are still deferred.

**One-way subscribe-share, not two-way collaboration.** Sharing is opt-in, per-mode, link-based (128-bit token). A recipient subscribes and gets a read-only live mirror — author edits propagate to subscribers automatically; subscriber edits are blocked until they **Detach** into an editable fork. We deliberately did *not* build two-way collab: it needs a permission model + conflict UI + real-time sync, and the answers depend on usage patterns we don't have yet. ~3 days for one-way vs. ~3 weeks for collab we'd probably get wrong without telemetry. This is consistent with the "local-only export + share, cloud share deferred" posture for raw artifacts (see that change-log entry below) — modes are user-authored *config*, not call content, so sharing them doesn't move transcripts off-device.

Shipped as **(experimental)**. Replay-against-a-past-call (`coach/replay.rs` + `ReplayPanel`) also landed as an experimental iteration aid — re-runs the live coach over a stored transcript on a synthetic clock so a mode can be tuned without taking a fresh call.

### 2026-05-07 — soft-stop with 60s countdown for auto-stop on call end (not hard auto-stop)

Shipped automatic session-stop when the detected meeting window goes away. Two design choices we'll second-guess:

**Soft-stop with countdown vs. hard auto-stop.** A wrong auto-stop truncates a real call mid-flight, splits the audit, and loses the agenda — strictly worse than the current "session ran too long, eats Deepgram dollars" pain. So we never stop without a 60-second window for the user to click "Keep recording." The banner is the user's last line of defense against false positives.

**60-second thresholds throughout.** The meeting detector emits `meeting:ended` once the meeting app's window has been continuously absent for `END_THRESHOLD = 60s` (deliberately the same value as `ABSENCE_RESET` so the dedup-state reset and the end-event fire on the same tick). The countdown banner is also 60s. Tightening either risks false-positive auto-stops when the user briefly minimizes the meeting window or moves it to another macOS Space.

**Recent-speech guard.** The frontend tracks `lastUtteranceAtRef` from `transcript:utterance` events. Even if the meeting window is gone, the soft-stop is suppressed when an utterance arrived in the last 30s — Deepgram still emitting means the call is genuinely still happening. Without this guard, every brief Zoom-window-flap during a real call would arm the banner.

**4h hard cap as a separate safety net.** `spawn_cap_watchdog` in `commands.rs` runs per-session, independent of the meeting detector. Same banner UX via `session:cap_reached`. Settings-driven; can be disabled.

Defaulted both `auto_stop_on_end` and the 4h cap to **on** at first install. The soft-stop UX makes the worst case "an extra click the user wasn't expecting" rather than "a real call got truncated," so opt-in-by-default is appropriate for a behavior that helps the median session.

### 2026-04-20 — added "Ask a question" feature with multi-provider support

The guidance panel now ships a user-driven Q&A area at the bottom: the founder
types a question, the app feeds the entire finalized transcript plus the
question to a user-selected provider (Anthropic / Google Gemini / OpenAI),
persists the Q&A, and renders the answer with inline `[mm:ss]` timestamp
citations.

**Why multi-provider rather than locking to one:** Ask is the first surface
where the founder cares about the *style* of answer as much as the content
(concise vs. exhaustive, citation-heavy vs. synthesized). Different providers
are genuinely better at different flavors, and keeping the choice at the
per-ask level means we can ship this without picking a winner. The provider +
model is stored in `localStorage` (not settings.json) so the user's choice
follows them across sessions but doesn't pollute the live-coach config.

**Why no prompt caching on this path (vs. the CLAUDE.md "hard requirement"):**
The caching rule exists for the *live-nudge* hot loop where a ~2–4K token
prompt fires every 12s and dominates COGS. Ask is user-driven, maybe a
handful of times per session; caching the system prompt (~300 tokens) would
save near-zero vs. the fresh transcript text that changes every call. Revisit
if usage patterns show heavy repeat asks.

**Why full transcript, not rolling window:** The whole point of Ask is
questions like "what did she say about pricing earlier" — a rolling window
defeats that. Gemini 2.5 Flash's long context handles hour-long transcripts
trivially; Claude Sonnet 4.6 also has headroom. OpenAI on a very long
transcript may truncate, which we accept as a provider-specific caveat.

**Rate limiting:** Not implemented. Marked TODO on the `ask_session` command
and in `coach/ask.rs`. A runaway UI bug or an over-eager founder could otherwise
chew through an API budget fast — we should cap at ~30 asks/hour/session before
broader rollout.

Touched: new `coach/ask.rs` dispatch module; `complete_text` fns added to each
of `coach/providers/{anthropic,google,openai}.rs`; new `session_asks` table
and `SessionAskRow` DTO in `store/mod.rs`; `ask_session` tauri command;
bottom chat pane in `components/GuidancePanel.tsx`.

### 2026-04-20 — wired per-layer model selection + persist settings.json

Live coach, guidance, and audit now each read their model from
`settings.json` (loaded on session start / audit spawn) instead of
hardcoded constants. Three tiers, intentional:

| Layer | Default | Tick / cadence | Why this tier |
|---|---|---|---|
| Live coach (violations) | Haiku 4.5 | 12s | Needs to land before the next utterance. ~1–2s latency is the whole budget. |
| Guidance cards (side panel) | Sonnet 4.6 | 15s | Persistent UI, 2–4s latency is fine. Composition task — needs reasoning to write a usable follow-up question. |
| Methodology Audit (post-call) | Sonnet 4.6 | once at end | Latency doesn't matter. Quality does. Opus is a legitimate choice too. |
| Ask (user-driven Q&A) | anthropic/sonnet (user-pickable) | on demand | Stylistic per question — kept multi-provider per the previous entry. |

**Why not collapse to one "primary" model knob:** these envelopes differ by
an order of magnitude on cost and latency. Haiku on the audit underthinks;
Opus on the live coach would cost ~20× and miss the 12s tick.

**Why locked to Anthropic for live/guidance/audit (UI shows no provider
picker on those rows):** all three rely on Anthropic's ephemeral
`cache_control` on the system block. Wiring Gemini/OpenAI for these
layers means reimplementing the caching behavior per provider, eval-set
baselining, and a follow-up DECISIONS entry per CLAUDE.md's "adding a
new model provider" protocol. Not blocking; just follow-up work.

**Persistence:** `settings.json` lives in the Tauri app data dir. Writes
go through an atomic tmp+rename; reads fall back to defaults on
missing/corrupted files (logged). Schema round-trip validates patches —
unknown fields are dropped rather than silently persisted.

Touched: `store/settings.rs` gained real load/save + `merge_json` +
`guidance_provider/guidance_model`; `get_settings`/`update_settings`
commands became real; `coach_loop::run_coach_loop`,
`guidance::run_guidance_loop`, `audit::generate_audit` all take a model
string; `Settings.tsx` gained a Guidance layer row and hydrates/saves
from `settings.json`.

### 2026-04-20 — local-only export + share; cloud share deferred

Shipped the full Export menu (save + clipboard) from both the Session
review view and the Audit view. Five formats: transcript `.md` /
`.txt`, audit `.md` / `.pdf`, combined `.md`. Clipboard variants use
markdown so they paste cleanly into Slack, Notion, or email drafts.
PDF is save-only (binary). The menu disables audit-dependent entries
until the audit has been generated for the session, with a tooltip
explaining why.

**No cloud share yet.** The Hono backend in `services/backend/` is
still scaffolded (magic-link auth, encrypted artifact storage,
workspace ACLs, fly.toml ready) but not deployed, and the Rust
client at `apps/desktop/src-tauri/src/share/mod.rs` is still stubs.
For the dogfooding phase the product value of sharing lives entirely
in the export primitives: save or copy the artifact and drop it into
whatever channel the user cares about. This matches the pre-PMF posture.

**When we revive cloud share**, the follow-up work is:
1. Add `transcript_only` and `scorecard_only` artifact kinds to the
   backend migration (today's `scorecard | scorecard_with_transcript`
   doesn't cover transcript-only shares).
2. Register a `discovery://` URL scheme via `tauri-plugin-deep-link`.
3. Desktop auth flow: request magic link, email lands in inbox, user
   clicks `discovery://auth/verify?token=...`, app exchanges for a
   session JWT stored in `tauri-plugin-store`.
4. Flesh out the six stub methods in `share/mod.rs` with real HTTP.
5. Deploy backend to Fly with the env vars in `.env.example`.
6. Add settings UI: backend base URL, connected account, disconnect.
7. Replace the local-only Share section of the Export menu with a
   "Create shareable link" option alongside it.

The Hono backend code stays in the repo — throwing it away and
rebuilding it later would cost more than carrying it.

**Why PDF via `printpdf` and not HTML-to-PDF:** `printpdf` is pure
Rust, bundles built-in Helvetica, adds ~2MB to the binary. An
HTML-to-PDF path (via headless Chromium or wkhtmltopdf) would be
prettier but requires bundling a ~50MB binary or running an external
process — neither fits Tauri's "small, signed, quiet" ethos. The
current PDF is plain and portable, which is the right bar for an
email attachment.

**Why no JSON export:** dropped from scope. Users aren't asking for
it and the underlying `utterances` rows are accessible via
`get_session` IPC if someone ever needs programmatic access.

Touched: `coach/ask.rs`-adjacent `commands.rs` factored into
`render_session_export -> Vec<u8>` helper; new `render_transcript_txt`
and `render_audit_pdf`; new `copy_session_export` tauri command; new
`components/ExportMenu.tsx`; Audit and Session review both render
the shared menu; `printpdf` + `tauri-plugin-clipboard-manager` added
to the Tauri Cargo.toml + capabilities.

### 2026-04-20 — removed packages/prompts (dead code cleanup)

The original workspace had a `packages/prompts/` TypeScript package
holding the Mom Test system prompts, Zod output schemas, four labeled
fixtures, and a mock-backed eval runner (`pnpm eval:live` / `pnpm
eval:audit`). Intended flow: prompts imported from the TS package at
build time, edits bumped `version.json`, evals gated merges.

That never landed. The coach, guidance, ask, and audit surfaces all
inline their system prompts directly in the Rust module that owns
them (`coach/loop.rs`, `coach/guidance.rs`, `coach/ask.rs`,
`audit/mod.rs`) — importing a TS package into Rust isn't free, and no
one wired the build-step bridge. The eval runner never got a real
provider wired either, so it was only ever exercising a mock. The net
effect was a ~15-file package that:

1. Shipped prompt text that diverged from what actually ran.
2. Told CI it was running evals when it was running a canned pass.
3. Anchored a rule in `CLAUDE.md` ("never inline prompts, always
   import from `@nugget/prompts`") that every single runtime
   surface ignored.

Cleaned up: deleted the package, dropped the workspace glob, removed
the `eval:live` / `eval:audit` / `prompts:build` scripts, and rewrote
`CLAUDE.md`'s prompt conventions to match what the code actually does
— inline prompts, commit messages explaining meaningful shifts, no
eval harness. Also dropped `docs/PROMPTS.md` (documented the dead
workflow) and updated `docs/TESTING.md` to collapse the former
"transcript replay via fixtures" level into the real "audio file
replay via `file_source.rs`" path.

**If we ever want an eval harness again**, the right shape is
probably a Rust-native test that loads labeled transcript JSON,
feeds it through `coach::coach_loop` + `audit::generate_audit` with
a recording HTTP provider, and asserts on the emitted nudges /
audit shape. One test file in `apps/desktop/src-tauri/src/coach/` is
cheaper than a second workspace.

### 2026-04-20 — Phase 1 meeting auto-detection (Zoom, Teams)

Shipped process-based detection for Zoom and Microsoft Teams in
`apps/desktop/src-tauri/src/meeting_detector/`. When a matching
process is observed continuously for ≥15 seconds (or is already
running at Nugget launch — the cold-start path), the backend
emits a `meeting:detected` event that surfaces a
`MeetingDetectedToast` with "Start session" and "Not now" buttons.

**Design choices worth pinning:**

- **`sysinfo` crate for process enumeration**, not a platform-specific
  API. Single code path across macOS and Windows, no new OS-specific
  bindings. Tradeoff: slightly coarser signal (no PID-level audio
  ownership info), which we accept because the process name alone is
  enough when combined with the stability gate.
- **No mic-active check in this phase.** The 15-second stability gate
  plus a 15-minute per-app dismiss cooldown gives acceptable false-
  positive behavior for v1. Audio-focus comes in Phase 2 (roadmap) if
  Teams false positives prove annoying in practice.
- **Consent-first UX.** The toast never auto-starts a session. A
  deliberate click is required every time. This is the single
  non-negotiable invariant of a stealth-recording product.
- **Google Meet via window-title scan instead of a browser extension.**
  Meet is a browser tab with no dedicated process, so we enumerate
  every on-screen window (`CGWindowListCopyWindowInfo` on macOS,
  `EnumWindows` on Windows) and match windows owned by a known browser
  process whose title contains "Google Meet". Needs zero install
  friction (no per-browser extensions), works across Chrome / Arc /
  Brave / Edge / Safari / Firefox with one implementation. Tradeoff:
  background Meet tabs that aren't in an active call still match.
  Phase 2 (audio-focus) would cut that; a browser extension stays
  parked as a nuclear option if the heuristic proves inadequate.
- **Cooldown in localStorage, not DB.** Per-app dismiss timestamp
  lives in `localStorage` so it survives app restarts without
  touching the encrypted SQLite store. No PII in the key/value.
- **Runs everywhere but the pill window and inside an active
  session.** Gated via `location.pathname` in `App.tsx` — no point
  prompting during an active recording.
- **Settings toggle.** `meeting_detection.enabled` in the Settings
  UI lets the user turn it off entirely; default on. The backend
  poll loop isn't spawned when disabled (checked at app startup),
  so there's zero background cost for opt-out users until next
  relaunch.

**What's left for Phase 2 / 1.5 / 5** (see ROADMAP.md): audio-focus
confirmation, browser extension for Meet, Google Calendar integration.
None are blocking this one.

Touched: `meeting_detector/mod.rs` (new module, ~150 lines);
`sysinfo` added to Cargo.toml; `lib.rs` cold-start + spawn;
`store/settings.rs` gains `MeetingDetectionConfig`;
`components/MeetingDetectedToast.tsx` (new); `App.tsx` mounts the
toast at root; Settings gains a "Meeting detection" section.

**Post-ship fixes (same day):**

- **Screen Recording permission preflight.** macOS 15+ hides
  `kCGWindowName` from `CGWindowListCopyWindowInfo` unless the
  calling process has Screen Recording permission, so Meet
  detection silently no-op'd on fresh installs even though the
  window-scan code ran. `meeting_detector::ensure_os_prerequisites`
  now calls `CGPreflightScreenCaptureAccess` +
  `CGRequestScreenCaptureAccess` at startup; the user must fully
  quit and relaunch after granting. `window_scan_macos::visible_windows`
  emits a loud warn when it sees windows but zero readable titles —
  the tell-tale of a missing grant.
- **In-call window gate for Zoom/Teams.** Both apps run as persistent
  background daemons (dock icon / tray) so "process present" is a
  near-constant state, not a signal of an active call. The detector
  now requires a window whose title contains `"zoom meeting"` (Zoom)
  or `"meeting"` (Teams) before emitting. Without this, Zoom.us
  idling in the dock fired a phantom notification ~9s after a real
  Meet notification and overwrote the Meet event in the frontend
  toast (last-write-wins). See `has_active_meeting_window` in
  `meeting_detector/mod.rs`.

### 2026-04-27 — added DeepSeek-V4 as an audit-tier provider option

DeepSeek-V4 is now selectable for the post-call Methodology Audit
alongside Anthropic. Live and guidance loops remain Anthropic-only —
those surfaces are gated on prompt caching and bespoke response
shapes, and per CLAUDE.md prompt caching is non-negotiable on the
hot live path. The audit isn't on the hot path, so the cost / quality
tradeoff is the only constraint; DeepSeek-V4 is an attractive
flagship-grade option for a once-per-call analysis pass.

**Implementation:**

- New provider module `coach/providers/deepseek.rs` exposing
  `complete_text` (mirrors the existing `ask`-tier signature for
  symmetry) and `complete_audit_text` (carries an explicit
  `max_tokens`, used by `audit::generate_audit`).
- `audit::generate_audit` now takes a `provider: &str` and dispatches
  internally. Anthropic still gets the `cache_control: ephemeral`
  marker on the `SYSTEM_PROMPT`; DeepSeek doesn't need an explicit
  marker because their context caching is automatic at the API layer
  and reports `prompt_cache_hit_tokens` / `prompt_cache_miss_tokens`
  in the `usage` block (logged at debug for visibility).
- `audit::api_key_slot(provider)` mirrors `coach::ask::api_key_slot`
  so the same store entry serves both surfaces when the user picks
  the same provider.
- `commands::spawn_audit_generation` reads `audit_provider` from
  settings, looks up the matching key slot, and falls back to the
  `anthropic` slot when an unknown provider is configured. Existing
  installs upgrade cleanly because `audit_provider` defaults to
  `"anthropic"` in `ModelsConfig::default`.
- API key wiring: `deepseek` joins `VALID_PROVIDERS` and
  `AllApiKeyStatus`, and the React Settings screen exposes a
  matching key-entry row (`https://platform.deepseek.com/`) plus a
  provider dropdown on the Methodology Audit row only. Live and
  guidance rows still pass `lockProvider` (the default).
- DeepSeek auth is OpenAI-style `Authorization: Bearer <key>` against
  `https://api.deepseek.com/v1/chat/completions`, so no special
  header beyond what we already do for OpenAI.

**What we did NOT do (deliberately):**

- DeepSeek is not exposed for the live coach or guidance loops. The
  user only asked for "analysis," and adding it to the live tier would
  require validating its caching behavior under the rapid-fire 12s
  tick pattern — a separate exercise.
- We did not introduce a streaming variant. The audit is a
  single-shot, fire-and-forget pass; the existing non-streaming JSON
  parse path matches the Anthropic call shape exactly.

**If we ever migrate the live tier to DeepSeek**, the prerequisite is
checking the practical cache hit rate on the ~2–4K-token live SYSTEM
prompt cycling at 12-second ticks. Since DeepSeek caching is automatic
on common prefix matches, it should work without code changes — but
it must be measured before relying on it for COGS.

### 2026-04-27 — metrics-only telemetry + admin-managed provider keys

The Hono backend gets two new responsibilities in this PR:

1. **Anonymous metrics-only telemetry.** `POST /telemetry/events` ingests
   a strict allow-list of event types (`app_launched`, `session_started/ended`,
   `audit_generated`, `provider_error`, `settings_changed`, `metrics_opt_out`).
   The desktop `Event` enum has no `String` content fields by construction
   so transcript / audit / nudge content cannot be sent — backend Zod schemas
   are the second line of defense. Aggregations live at `GET /admin/metrics`
   (HTML) / `/admin/metrics.json`, bearer-gated by a new `ADMIN_TOKEN`.
   `share_anonymized_metrics` defaults to `true` behind a one-time
   first-launch disclosure modal so users can flip it before any event is
   sent.

2. **Admin-managed provider API key store.** New `provider_keys` table,
   encrypted at rest with the existing `ARTIFACT_ENCRYPTION_KEY`. Admin
   surfaces (`PUT/DELETE /admin/keys/:provider`, `GET /admin/keys`) handle
   set/rotate/list/forget. There is intentionally no HTTP route that
   returns plaintext — the future model proxy reads keys via
   `ProviderKeyService.reveal()` in-process.

**Why now, even though the proxy isn't built yet:** the proxy is the
gate to public distribution (see ROADMAP "Pre-distribution: managed
model proxy"). Landing the key store + telemetry install_id now means
the proxy work is purely route additions, not schema + auth + storage
all at once. Telemetry is independently useful for dogfooding (the
audio-layout signal validates the Windows headphone fix in the wild).

**Why one master key for both `shared_artifacts` and `provider_keys`:**
operational simplicity for v1. Rotating the master invalidates both,
which is acceptable while neither table is widely populated. Splitting
into two keys is a one-migration job when stakes go up.

**Privacy posture preserved:** TLS everywhere, no raw transcripts on
the backend, telemetry events strictly numeric/enum/short-code. Pino
request logger captures method/path/status/ms only — no bodies. See
`docs/BACKEND.md` for the full data-flow audit.

## Why activation decoupled the email from the code (2026-06-03, dogfooding-phase)

Originally `/v1/activate` required the submitted email to *match* the
email the invite code was issued to (`activation_codes.email`), acting as
a second factor. During dogfooding this caused avoidable friction:
testers mistype the issued address, sign up with a different work email
than the one we invited, or forward a code — all of which bounced with an
opaque `invalid_activation` 401.

**Decision:** the **code alone is the credential.** `redeem()` no longer
checks email equality; it admits any valid `{email, code}` where the code
is known, unredeemed, and unexpired. The email the user types is *still
recorded* — written to both `install_allowlist.email` (the new install
row) and back onto `activation_codes.email` (overwriting the issued
address) — so admin views reflect who actually activated.

**Why it's safe enough for now:** codes are 24 chars of crypto-random
(Crockford alphabet) + one-time (`redeemed_at`) + 14-day TTL. The real
access credential was never the email anyway — it's the 32-byte
`auth_token` (SHA-256 hashed in `install_allowlist`), bound to
`install_id`. The email was only a redeem-time gate.

**Backend-only, no app release:** the desktop already sends `{email,
code}` and stores only `install_id` + `auth_token`; it never re-checks
the email. So this shipped as a pure backend change. The activation
screen still asks for an email (it just no longer has to match) — fully
removing that field would require a desktop release.

**Trade-off accepted:** a leaked code now activates without also knowing
the invited email, and the per-code `attempts` brute-force counter
(previously incremented on wrong-email guesses) is now largely vestigial.
Revisit and re-introduce a binding factor before any broader/public
distribution. See `feedback_distribution_gate` in the roadmap.

### 2026-06-19 — Deepgram: short-lived grant tokens instead of a device-cached key

**Problem (flagged in a regulated-buyer review):** the desktop fetched the
org's single long-lived Deepgram API key from `/v1/deepgram/key` and cached it
in plaintext in `api_keys.json` on every install. One copied app-data folder
leaked an org-wide credential, and rotating it forced a re-fetch on all
desktops. Worse blast radius than the local DB — that's one user's history,
this is an org-wide key with financial-abuse potential.

**Change:** transcription now uses Deepgram **token-based auth**. A new
`/v1/deepgram/token` endpoint mints a short-lived grant token (default 60s, via
Deepgram's `grant` endpoint) from a dedicated server-only `DEEPGRAM_GRANT_KEY`
(must be Member-or-higher — the grant endpoint rejects Default/usage-only keys).
The desktop fetches a fresh token per session and opens the Deepgram WS with
`Authorization: Bearer <token>` instead of the key. The org key never leaves the
backend; a leaked desktop token is useless within ~a minute and only for
*opening* a connection.

**Why token expiry can't truncate a call:** Deepgram validates the token only at
the WS handshake — an open stream stays connected past expiry (verified against
Deepgram's docs + a maintainer). So 60s covers connect with headroom. There's no
mid-call reconnect logic today, so no re-mint path is needed; if reconnect is
ever added it must fetch a fresh token first.

**Coexistence / rollout:** additive — `/v1/deepgram/token` is new and
`/v1/deepgram/key` is untouched (still served from the `provider_keys` 'deepgram'
key). The grant key is a *separate* secret, so old desktops keep receiving the
lower-privilege Default key during rollout while the Member key never reaches a
device. Deploy order: the backend (with `DEEPGRAM_GRANT_KEY` set) must be live
before a desktop release reaches users. Remove `/key` + the Default key in a
later cleanup once all desktops are updated.

**Also removed:** the desktop's bring-your-own-key surface (the save/status
commands + the "Deepgram missing" banner) — vestigial once the key is
backend-managed — and a one-time launch cleanup deletes any stale plaintext
`api_key_deepgram` from existing installs' `api_keys.json`.

## Why we detect (and report) a silent system-audio channel on macOS — 2026-06-25

**Symptom:** a founder's macOS Teams call transcribed only his own voice; the
remote party was entirely missing. Telemetry showed a clean session
(`audio_layout=stereo_mic_system`, `platform_audio_fallback=false`), so nothing
looked wrong from the backend.

**Root cause:** the macOS capture path declared a session healthy stereo the
moment the ScreenCaptureKit helper reported a sample rate — and the helper
emitted `SAMPLE_RATE:` *before* `startCapture()` even ran. "Helper started" is
not "system audio is flowing." When the SCK tap is silently dead (a stale
Screen Recording grant, a routing/Space quirk, the activation-policy hazard the
helper already documents), the system channel (the remote party) is pure
silence for the whole call while `system_ok` stays `true`. Worse, the only
signals that would reveal it (`sys_rms`, `sys_starved`) were `tracing::debug!`
to the local log file, so the condition was invisible to the backend — there
was no way to diagnose it remotely.

**Fix — observability only (this PR); recovery deferred.** This change does
*not* recover the lost audio; it makes the failure visible so it stops being
undiagnosable, handled the same way we surface other errors (logs + telemetry).
Deliberately no UX change.
1. **Runtime detection** (`audio/channel_health.rs` + the stereo forwarder in
   `commands.rs`): tally each channel's RMS per 100 ms frame. If the system
   channel produces no audio for 25 s while the founder's mic clearly does, log
   it once at warn level (`event = "audio.system_channel.silent"`).
2. **Telemetry visibility**: `session_ended` now carries content-free optional
   `sys_channel_silent` / `sys_active_pct`, surfaced on the admin dashboard
   ("Silent system channel"). This is the gap `platform_audio_fallback` can't
   see — capture that *started* but never carried the far end.
3. **Helper diagnostic** (`helpers/audio-capture/Sources/main.swift`): a 5 s
   first-buffer watchdog that logs when the tap delivers nothing. Log-only — it
   does not change readiness signalling or capture behaviour.

**The actual root cause is not yet identified** — "the SCK tap delivered no
audio" is a symptom class (stale Screen-Recording permission needing a relaunch;
an output-device/route change the tap didn't follow; a display-scoped
`SCContentFilter` missing a full-screen meeting app). They're indistinguishable
without the founder's local log or a Mac repro, and the real fix differs per
cause. **The follow-up** is a startup readiness gate: verify the system channel
delivers frames within a few seconds and, if not, fall back to mono+diarization
(never worse than today's silent-stereo call; recovers the prospect on speakers)
rather than record a one-sided call. That gate's no-regression property depends
on SCK delivering buffers promptly even during silence — which this PR's
watchdog logs will confirm in the field before we promote it.

## Startup readiness gate for the macOS system-audio tap + a CI compile gate — 2026-06-25

Follow-up to the silent-system-audio observability work above. Two changes:

**1. Readiness gate (the recovery fix).** `MacOSAudioSource::start_system_audio_into`
no longer declares the system channel live on `SAMPLE_RATE:` alone (which only
proves the ScreenCaptureKit tap *started*). The stdout reader signals on the
first non-empty frame, and the function waits up to 5s for it; if no frame
arrives it kills the helper and returns `Err`, which the existing `start()`
match already turns into mic-only mono + diarization. So a silently-dead tap now
degrades to a recorded (mono) call — on speakers the prospect is recovered via
diarization; on headphones still lost, but never worse than the prior
silent-stereo outcome — and it surfaces as `platform_audio_fallback=true` rather
than a fake-stereo session.

This relies on SCK delivering audio buffers continuously once live (silence
included), so a healthy tap signals within ~100ms and start latency is
unaffected; only the rare dead-tap path waits the full 5s. **Validate on a real
macOS call before moving the version floor** — the merged channel-health
watchdog logs (a healthy call must never log `no system-audio frames within
5s`) are the field confirmation. We log-and-fall-back rather than block the user
with a modal, to keep the false-positive cost (a healthy-but-slow tap downgraded
to mono) bounded and reversible.

The Swift helper also logs first-frame latency and mid-session buffer gaps
(local log only, no content, no UI) so one call's log discriminates the failure
mode: no first-frame line = tap never delivered (permission/spawn); a gap
warning = tap stalled mid-call (route/Space change); first-frame present +
continuous but the forwarder reports ~0 RMS = tap captured the wrong/silent
source (filter/display scoping). The precise root cause of the original report
is still pending one of those logs or a repro.

**2. CI compile gate (`.github/workflows/ci.yml`).** The Release workflow only
runs on `v*` tags, so nothing compiled the Rust crate or the Swift helper on a
PR — a compile error only surfaced at release time. The new workflow runs on PRs
+ pushes to main: a cheap ubuntu job (backend + desktop typecheck/lint/test) and
a macOS job that builds the Swift helper explicitly (build.rs swallows Swift
failures into warnings, so `cargo` alone wouldn't catch them) and compiles +
unit-tests the Rust crate. macOS because the audio path is macOS-specific and
build.rs only compiles the helper on a macOS host.

## Custom-mode seat orientation — `target` + per-mode seat labels (2026-06-23)

**Problem.** Nugget's coach was architected around a single seat: the user is the performer on the mic (`FOUNDER`), and the counterpart's words are evidence, never flagged. The custom-mode compiler advertised evaluator-seat use cases (VC taking pitches, recruiter screening candidates, journalist vetting sources) but had an internal contradiction — its instruction said "FOUNDER is the user running the call" while its own seed-VC worked example keyed every rule to `FOUNDER cites a TAM figure…`. At runtime `FOUNDER → mic`, so those rules watched the wrong person. A real dogfood session (`[redacted]`) confirmed it: 27s of user (VC) speech vs 824s of the actual founder pitching, 62 silent coach ticks, the two nudges that fired landed on the VC's mic. The runtime shared prompt also hard-forbade flagging the counterpart (`OUTPUT_FORMAT`/`TONE_RULES`/`NOT_A_VIOLATION`).

**Decision.** Make seat a first-class, compiler-inferred property, additively:
- **`MethodologyRule.target`** (`user`|`counterpart`|`any`, default `user`) — which channel a rule fires on. Reuses the existing user/counterpart→Founder/Prospect mapping from the lexical path.
- **`user_label`/`counterpart_label`** on the mode — display tokens threaded through every transcript-rendering surface (coach, guidance, Ask, audit, export). Default `None` → historical `FOUNDER`/`PROSPECT`.
- The compiler detects performer vs evaluator seat from the description, sets each rule's `target`, and emits `user_label = "YOU"` + a domain `counterpart_label`. Two worked examples (one per seat) anchor it.
- The runtime coach prompt switches to seat-aware guardrails (permitting counterpart critique) only when a mode has counterpart/any rules or non-default labels.

**Why not rename the `FOUNDER` token globally.** It's woven through hand-tuned built-in prompts (discovery/sales/fundraising/state-extraction) and the Mom Test framing; a global rename forces re-tuning all of them — high regression surface, per CLAUDE.md's "don't remove these in simplification refactors." Per-mode labels with current defaults leave built-ins byte-identical.

**Why `YOU` for the user seat (not a domain role).** Every surface that names the user's seat addresses them directly — Ask ("*you* asked… the *founder* claimed…"), audit ("*you* accepted…"), nudges (second-person imperatives). `YOU` reads better than "the VC" and removes a failure mode (the compiler can't pick a bad/colliding label for a seat it never labels). The counterpart is the only token carrying domain meaning, so it's the only one the compiler must get right.

**Back-compat / rollout.** Everything defaults to today's behavior; built-in and pre-existing custom modes render byte-identical. The compiler change is server-side (no desktop release) but only takes effect once a desktop that honors `target`/labels ships — older clients ignore the fields and behave as today. **Existing custom modes must be regenerated to gain counterpart targeting.** No eval harness exists; validation is unit tests (deterministic prompt assembly + back-compat snapshot), a backend passthrough test, and replay of the new Seed VC mode over the real `[redacted]` transcript via the ReplayPanel.

**Telemetry.** No new event in this change. Custom-mode usage is already captured via `SessionStarted`'s `mode_kind` / `custom_mode_id`, and seat orientation is a mode attribute (derivable from stored modes), not a new user action. A counts-only "counterpart-targeting adoption" metric is a clean fast-follow if the breakdown is wanted.

## Google Calendar integration — backend-mediated token, production-unverified OAuth (2026-07-02)

**Problem.** The local meeting detector only fires once a meeting app is already open — it can't cover the "before the call even starts" case (the Granola-style pre-meeting nudge). Google Calendar closes that gap. ROADMAP Phase 5 had parked it behind the OAuth-verification slog.

**Decision — backend-mediated token, not on-device keychain.** The Google refresh token is stored encrypted at rest on the backend (the `provider_keys` `seal`/`open` pattern) under a **dedicated** `GOOGLE_TOKEN_ENCRYPTION_KEY` (key separation from `ARTIFACT_ENCRYPTION_KEY`). The backend does the OAuth exchange, refreshes access tokens, and proxies calendar reads to the desktop; **no calendar event data is stored** (proxy-through, like transcripts). Only the refresh token is persisted; access tokens are ephemeral.

Chosen over the on-device keychain (which ROADMAP originally suggested) because: (a) it's inside the existing proxy privacy envelope — live transcript content already transits the backend, and the onboarding privacy copy is deliberately scoped to allow that, so calendar titles are strictly less sensitive; (b) it enables the future server-side "classify the meeting → auto-pick a mode" feature without a re-plumb; (c) encryption-at-rest matches how provider keys are already handled; (d) far less desktop plumbing — no deep-link plugin, no loopback server, no on-device refresh. The ROADMAP "keychain, not `tauri-plugin-store`" note was a keychain-vs-plainfile comparison under a no-backend assumption, not keychain-vs-encrypted-backend. **Hardening:** dedicated key, refresh-token-only, zero event-data persistence, per-user disconnect (revokes at Google + deletes), and an admin revoke-all kill switch. Residual accepted risk: a full-RCE backend breach could read all connected calendars (read-only scope, instantly revocable) — unavoidable for any server-stored secret and no worse than the provider keys already centralized there.

**OAuth app: External, published to Production, unverified for beta.** Any Google user can connect with no manual test-user adds (Testing mode also expires external refresh tokens every 7 days — a non-starter for a beta). Testers see the one-time "unverified app" screen; ~100-user cap; full verification submitted in parallel. Scopes: `calendar.events.readonly` (minimal, the sensitive one) plus `openid email` (to display the connected account).

**Flow.** Desktop `google_calendar_start` → backend returns the consent URL (signed `state` JWT binds `install_id`) → desktop opens it (`shell:allow-open` widened to `accounts.google.com`) → Google redirects to the **unauthenticated** backend `/v1/integrations/google/callback` (mounted before the install-auth group) → backend exchanges + stores the token → desktop polls `/status` until connected. A desktop tokio poller (`calendar::run_calendar_poller`, always spawned, gates on the settings flag so enabling mid-session needs no restart) fetches upcoming events every 60s and fires a native reminder + `calendar:meeting_soon` ~lead seconds before start (default 300s = 5 min, configurable 1/2/5 min), reusing the MeetingDetectedToast → ModePicker flow. Events are filtered to timed, non-declined; a "video-call only" filter is a trivial cross-platform follow-up.

**Surfaces.** Connect/disconnect + the reminder lead time live in Settings (`GoogleCalendarSection`), sharing a `useGoogleCalendar` hook. The reminder shows as an in-app toast (`CalendarReminderToast`) → ModePicker (title prefilled) alongside the OS notification. A dismissible top-of-app banner (`GoogleCalendarConnectBanner`, mounted in `AppShell`) nudges disconnected users to connect — its ✕ snoozes ~2 weeks and "Don't show again" is permanent, both persisted in `settings.integrations.google_calendar` — and shows a brief confirmation on connect. An **Upcoming** list (`UpcomingCalls` / `UpcomingCallsList`, hook `useUpcomingEvents`) shows the next 7 days of meetings on the Calls page (grouped Today/Tomorrow/weekday, Show-more from 5; see the 2026-07-06 update below) and as a top-3 preview folded into Home's existing "Upcoming" section; each row has **Start now** (→ ModePicker → record, seeding the event title) and **Join** (opens the Meet/Zoom/Teams link — `shell:allow-open` widened to those hosts). This required widening the backend `/events` window cap from 60 min to 24h, later to 7 days (`MAX_WINDOW_MINUTES`; see 2026-07-06 update); events stay ephemeral (proxied, never stored).

**Telemetry.** `google_calendar_connected` / `_disconnected` (counts), `calendar_reminder_shown` (`lead_seconds` only), `calendar_connect_prompt_dismissed` (`permanent` bool), and `upcoming_call_started` (Start-now from the Upcoming list) on both the Rust `Event` enum and the backend Zod union — never any calendar content.

**Update (2026-07-06) — Upcoming horizon widened 24h → 7 days.** A dogfooder saw fewer meetings than expected in the Upcoming list: the 24h horizon simply doesn't reach a call two or three days out. Widened `MAX_WINDOW_MINUTES` (backend `integrations_google.ts`) and the `WINDOW_MINUTES` request (`useUpcomingEvents.ts`) from `24*60` to `7*24*60`. **Seven days is a deliberate ceiling, not an arbitrary bump:** `dayGroup()` labels days past tomorrow by weekday name, which is unique only within a rolling week — 8+ days would render two "Tuesdays." The existing `INITIAL = 5` + Show-more expander already bounds list length, so no per-day cap was added. The reminder poller's separate short window (`FETCH_WINDOW_MINUTES = 30`) is unchanged — that governs *when a reminder fires*, not what the list shows. Considered but dropped: a "Past" section for un-recorded calls (dedupe against recorded sessions would need a new `calendar_event_id` column, since the event id is currently discarded at session start) — deferred as likely-noisy (most past calendar events are routine meetings nobody intends to record). Note: because the cap lives on the backend, the wider horizon only takes effect once the backend is redeployed; an older backend clamps to 24h regardless of what the desktop requests.

## Launch-at-login so reminders survive a reboot (2026-07-06)

**Problem.** Pre-meeting reminders (and the meeting detector) run off in-process pollers spawned in `lib.rs` setup, so they only fire while Nugget is running. Closing the window is already fine — the app hides-to-tray and keeps polling — but a full quit or a reboot kills the process, so the user gets no reminder for the next call until they manually relaunch. That undercuts the Google Calendar reminder feature's whole point.

**Decision.** Add an **off-by-default** "Start at login" toggle via `tauri-plugin-autostart` (v2). When on, the OS relaunches Nugget at login **hidden, straight to the tray**, so the pollers resume with no window and no stolen focus.

- **Not a scary permission on either platform.** Windows writes a per-user `HKCU\…\Run` key (no admin/UAC); macOS registers a LaunchAgent / login item (a one-time "added as a login item" system notice, toggleable in System Settings → Login Items). Neither is a TCC-style prompt like mic/screen-recording.
- **Boot-hidden mechanism.** The plugin tags login launches with `--minimized`. The main window is now created `visible: false` (`tauri.conf.json`); setup shows it on a normal launch and leaves it hidden when `--minimized` is present. This reuses the already-supported "running in tray, no window" state (hide-to-tray), so we're not inventing background-running — just triggering it at login.
- **Source of truth + reconciliation.** `settings.ui.start_at_login` is authoritative. The `set_launch_at_login` command flips the OS registration and persists the flag together; setup reconciles the OS login-item state to the stored flag on every launch, so a reinstall/update that dropped the registration self-heals.
- **Driven from Rust only.** The toggle calls a custom command that uses `ManagerExt::autolaunch()`; no JS-facing autostart capability is declared.

**Consent stays intact.** Autostart only keeps the background pollers alive — it never starts a recording. Recording still requires an explicit click, per the consent-first stance elsewhere in this log.

**Telemetry.** No new event type. The command emits the existing `settings_changed` with key `ui.start_at_login` (boolean state, no content), so the admin dashboard picks up adoption with zero backend change.

**Scope.** This closes the "reboot / quit" gap only. Reminders when the machine is **asleep or off** need a backend push/email path (the backend already holds the Calendar refresh token) — deliberately deferred; it's an order of magnitude more work (per-platform push entitlements or an email surface) and not needed for the dogfooding goal.

## Session continuity across navigation + resume an ended call (2026-07-08)

**Problem.** Two lifecycle gaps a dogfooder hit. (1) Navigating away from the live-call screen (e.g. to subscribe to a custom mode) *looked* like it stopped the call — the recording is owned by a long-lived Rust task and never actually stopped, but leaving `/session/live?sid=…` unmounted `LiveSession`, tearing down its event listeners and closing the compact pill, so the call ran on blind and a stream hiccup could end it unnoticed. (2) A stopped call (manual, auto-stop, or an accidental close/crash) was unrecoverable — no way to continue it.

**Decision — continuity is a frontend visibility problem, not a recording-engine one.** The recording already lives in the app-global session map, so the fix is to stop letting the *screen* own the session:
- `get_active_session` (Rust) exposes "is a call live, which sid/mode/started_at/paused" from the map; an app-root `ActiveSessionProvider` (React context) mirrors it and survives webview reloads. **Footgun:** there is no backend "session started" event — the provider refreshes on explicit `refresh()` calls at the start/stop/resume sites. *Any new code path that starts or resumes a session MUST call `refresh()` or the bar/provider won't update.*
- An app-wide `SessionBar` (full mode) / the existing pill (compact mode) stays visible on every route for the life of the session. The pill/overlay teardown was decoupled from `LiveSession` unmount and moved to the actual stop path.
- The live view hydrates transcript/nudges/guidance from SQLite on mount, so navigate-away-and-back is seamless. Live and DB-persisted utterances are de-duped by a shared content-based id (`utteranceId(speaker, t_start.toFixed(2))` in `lib/transcript.ts`), so an utterance that arrives both live and via hydration collapses regardless of arrival order (a fixed-`max-height` id namespace mismatch was the first bug caught in review — it double-rendered lines).

**Decision — resume reopens the SAME session and appends** (chosen over "new linked session"). `resume_live_session(session_id, from_orphan)` reverts the row (`status`→`recording`, `ended_at`→NULL), preloads the prior transcript into the coach `TranscriptBuffer` via `seed_prior` as **context only**, and re-attaches audio + loops to the same id. Critically, the "don't re-flag the prior conversation" invariant had to be wired into **all three** consumer loops, each of which carries its own cursor: the nudge loop (`seed_prior` sets `last_coached_len`), the guidance loop, and the sales/fundraising state loop (both took an `initial_cursor` seeded from `prior_utterances.len()`). Missing any one re-analyzes the whole preload — the guidance loop shipping a stale card was the second review catch. `ActiveSession.started_at` is set to the *original* row start so `finish_session`'s duration spans the whole call. Sales/Fundraising `call_state` is reloaded from the persisted `session_state_json` on resume so the coverage panel stays comprehensive across parts (the blob was previously write-only; a `get_session_state_json` getter + `parse_prior_state` were added, with a safe fallback to `Default`). No audit invalidation is needed: audits are append-only per session and readers take the latest by `created_at`, so the next real stop's audit supersedes the prior one.

**Eligibility.** Resume from the report is offered only when the session ended < 15 min ago (`RESUME_WINDOW_SECS` / `canResumeFromReport`); orphaned `status='recording'` rows left by a crash are offered Resume/Close on launch (`list_orphan_sessions` / `OrphanRecoveryPrompt`) regardless of age. `close_orphan_session` finalizes with `end_reason='orphan'`.

**Audit ↔ transcript ordering — two bugs surfaced by resume, both fixed.** Because resume produces multiple audits per session, two ordering hazards appeared: (1) *Stale audit on the report.* `getAudit` returns the latest by `created_at`, but the current audit generates asynchronously (~20s), so immediately after re-stopping a resumed call the "latest" row is the *previous* stop's audit — the report showed a summary missing the resumed segment. The report now treats an audit whose `createdAt` predates the session's `endedAt` as still-generating (`isAuditStale`) and waits for `session:audit_ready`; a fresh call's audit is created after `endedAt`, so it's never stale. (2) *Drain race.* On Stop, Deepgram finalizes the last utterance(s) a beat later on a separate receiver, landing in SQLite tens of ms after the stop signal (observed: audit read 694 of 695 utterances). `spawn_audit_generation` now polls the persisted utterance count until it settles (bounded ~2s) before snapshotting, so the audit sees the whole transcript. This race was pre-existing (affects fresh calls too) — just made visible by scrutinizing resumed-call reports.

**Known limitation (accepted, follow-up).** Auto-stop detection (`meeting:ended` / `session:cap_reached` / `session:stream_lost` countdown banner) still lives only in `LiveSession`. With the always-present SessionBar, a user can navigate away for long stretches, during which nothing auto-finalizes the session and `end_reason` under-counts `auto_stop`/`cap`. No data is corrupted (recording and duration stay correct); the SessionBar's manual Stop and the backend 4h cap watchdog are the backstops. Candidate fix: hoist the auto-stop listeners to an app-level hook or finalize server-side in the watchdog. Deferred rather than bundled — it's a separate truncation-risk surface, and resume now makes a wrong/late stop cheap to recover from.

**Telemetry.** `sessions.end_reason` (`user_stop`/`auto_stop`/`cap`/`orphan`) added to the row and to `SessionEnded`; new `session_resumed` event (`source` report/orphan, elapsed-since-end, prior-duration, carried-utterances). Counts/enums only, per the no-content rule. Note: debug (`pnpm dev`) builds stub telemetry, so these are validated by unit tests + typecheck, not by watching the admin dashboard locally.

**Testing note.** This work introduced the repo's **first frontend test infra** (vitest + jsdom + @testing-library) — `pnpm test` now runs frontend tests alongside the Rust suite, and `*.test.tsx` files live colocated with their components. Pure decision helpers (`mergeTranscript`, `canResumeFromReport`, `isAuditStale`, `parse_prior_state`, `await_count_settled`) were extracted specifically to be unit-testable, since the recording/audit pipelines spawn live network/DB tasks and aren't exercised end-to-end by tests.
## General ("Listening") mode — observation-only built-in, structurally silent (2026-07-07)

New built-in mode `general`: a zero-config coach that reports observable facts about the *shape* of a conversation (talk-ratio, unanswered/hanging questions, no-questions stretch, wind-down, open loops) and never advises on content or judges. It exists because a mistargeted judgment from the wrong methodology burns the one-shot trust of a first-time user, while an accurate observation can't be "wrong" — the mode's restraint is the design. Pass 1 ships only the live layer; call-type detection/hand-off and report-time classification are later passes.

**The silence list is enforced by structural absence, not by prompt instruction.** General never spawns the guidance pipeline (guidance cards are "ask this next" content advice — `guidance_base` is `None` in both session-start paths), has no audit module (see below), and its LLM coach prompt (`coach/prompts/general.rs`) physically contains only the two rules that need semantic judgment (GEN-02 unanswered question to you, GEN-03 self-answered question), with severity pinned to `"info"` and an imperative-free voice contract. The blocklist unit tests (`*_backstop`) are a regression tripwire on top of that structure, never the defense — do not relax the structural absence because the wordlist "has it covered".

**Deterministic observer for deterministic facts.** GEN-01 (both directions), GEN-04, GEN-05 and GEN-06 are computed in Rust (`coach/general.rs`), not by a model: they're timestamp arithmetic over the `TranscriptBuffer`, and a model doing timestamp math per tick is exactly the false-fire risk the mode exists to avoid. The observer runs on *transcript time* (latest `t_end`), so file-replay sessions behave identically to live ones, and emits `Nudge { severity: "info" }` into the same channel as the coach loop (the `coach/lexical.rs` pattern), so gating, persistence, notifications, and telemetry counts apply unchanged. Quietness is enforced at the source — each rule fires once per *episode* with condition-based re-arm (re-stating the same fact isn't a new observation) — while the `SurfaceGate` gets a permissive `general` config (normal interval 20s) as a pure anti-burst backstop; a long gate interval would permanently drop one-shot observations (GEN-05 → GEN-06 legitimately land ~30s apart). The observer defers (keeps eligibility) rather than emitting into a closed gate window.

**Open-loops tracker as a third state-loop arm + a wrap-cue fast path.** `GeneralCallState { open_loops (≤8, deduped, truncated), next_step_agreed (monotonic), winding_down (non-monotonic) }` follows the sales/fundraising extraction-loop pattern (`state.rs`), at a 60s tick. Because calls end 20–40s after "I should let you go", waiting out a base tick would fire GEN-06 into a dead call — so the observer runs a cheap lexical wrap-cue scan every 5s and forces an immediate extraction pass via a `tokio::sync::Notify` when a cue lands while `winding_down` is false (debounced 30s). The lexical scan only *triggers* extraction; the model still decides `winding_down`, so a mid-call false positive costs one early LLM call, never a wrong nudge. Cue-path GEN-06 fires with no extra delay; only the planned-time path waits 30s.

**No coaching report, and both audit paths are guarded.** A General session emits `session:audit_skipped { reason: "general_mode" }` instead of generating an audit — a methodology scorecard for a methodology-less mode is the wrong-rubric failure this mode exists to avoid. Crucially there are TWO dispatch sites that previously fell through to the discovery audit for unknown modes: `spawn_audit_generation` (post-stop) and `regenerate_audit_run` (which `CoachingReport.tsx` auto-invokes when a transcribed session has no stored audit). Both are guarded, plus a frontend gate on the session's mode. Known consequence, accepted for pass 1: no post-call summary either (the summary lives inside the audit artifact) — the always-produced observational summary is the Report pass's job.

**Neutral seats.** `seat_labels()` for General is `("YOU", "THEM")`, not FOUNDER/PROSPECT — the mode doesn't know the call type and must not frame it. Follow-up email drafting got a matching neutral `"general"` framing arm.

Mode switching mid-call remains a DB relabel for every mode (loops are fixed at spawn); General is consistent with that — switching into General mid-call does not stop an already-running guidance pipeline, and switching out does not start one. Backend telemetry Zod enums gained `'general'` (both `mode_kind` sites) — the backend must deploy before/with a desktop release or `session_started` from General sessions 400s. Presented in UI as "General" / "Listening", never "Coach"; selectable in the picker but NOT the default (Discovery stays the fallback until the detection pass makes a General default viable).

## Classification-driven report routing — confidence-graded frames, never suppressed (2026-07-07)

Post-call reports were routed by the LIVE session mode, which made the wrong-rubric failure structural: a mis-moded call got scored against a methodology it never was (a user interview graded on a sales rubric), and General-mode sessions got no report at all. Now ONE authoritative classification pass runs over the complete transcript at report time (`audit/classify.rs`, its own `classify` model surface, Haiku default) and the report's FRAME follows that classification — never the live mode, and confidence degrades the frame's specificity, never the report's existence.

**The routing table (`route_report`, pure + table-tested).** Not a real call → honest "not a real call" flex report. Curated type (discovery/sales/fundraising) at HIGH confidence → that methodology's full audit, even if the live mode differed. Type-confident but no curated fit (vendor eval, 1:1, CS check-in) or curated-at-medium → a **typed flex report** framed as that call type with NO rubric and NO numeric scores — the hard guardrail: medium confidence gets the typed frame, never the scorecard. Can't type it → **structural flex report** (question coverage, talk balance, open loops, next-step set — the same primitives General mode observes live, with the deterministic numbers computed in Rust and injected as ground truth the model interprets but can't override).

**One new stored shape, `mode: "flex"`** (`audit/flex.rs` + `FlexReport.tsx`), covering all three degraded frames via a `frame` field. Flex inputs deliberately exclude live-coach nudges (they carry the live mode's methodology framing) and the structured planCoverage grid (Mom-Test-flavored); the call plan is injected for narrative coverage. The classifier's verdict is stored inside every audit JSON (native on flex, injected as a `classification` key on curated/custom audits — safe because no audit struct uses `deny_unknown_fields`, stored blobs are never round-tripped through typed structs, and the composite-score reader only touches `scorecard`; all three facts are pinned by regression tests against the real read paths).

**Custom modes: classify-and-note, never reroute.** A user-authored rubric is an explicit choice; classification runs for custom sessions but only attaches its verdict, surfacing a high-confidence mismatch note. The correction affordance is universal: **"Generate {X} report instead"** (`regenerate_audit` gained `mode_override`) lets the user assert the call's curated type from any flex or custom report — users forget which mode a session started in. Manual Regenerate without an override re-classifies from scratch (a fresh read is the point).

**A report is never lost.** Classification failure falls back to the old session-mode routing (general-wire falls back to a structural flex); the empty-transcript skip is the only remaining `session:audit_skipped` reason. Pass 1's general-mode skip (and its "no summary" gap) is gone — every session with content now gets a callSummary and a report.

**Telemetry.** The classify call gets its own COGS line (`ModelCallCompleted{surface: classify}` — latency + tokens; ~$0.01/hour-long call on Haiku, +2-4s serial before the audit) and `audit_generated` gained closed-enum attrs (`classified_type`, `confidence`, `frame`, `matched_live_mode`, `mode_overridden`) — `matched_live_mode` is the field-measurable mis-moded-call signal. The classifier's free-text label/reasoning never leave the device. **Deploy order: backend before desktop** (new `classify` surface enum values in the Zod schemas + migration 0010; an older backend drops classify-surface events).

**Dogfood hardening (2026-07-08).** Three fixes from the first live rounds: (1) **Direction is an atomic fact, enforced in Rust** — the classifier judged a vendor pitch perfectly ("THEM is actively selling to YOU") yet slugged it `sales` (genre reading), routing the buyer to the MEDDPICC rubric at high confidence; the model now reports `sellingParty: you|them|neither` and `normalize()` deterministically demotes sales/fundraising + them-selling to `other` (typed flex). (2) **In-flight generation guard** — opening the report tab mid-generation used to double-run the whole pipeline (a pre-existing race the classify logs made visible); a process-wide RAII guard dedupes concurrent runs, and regenerate returns a `generation_in_flight` sentinel the UI maps to the Generating state. (3) The Regenerate button is a menu: Auto (re-classify) or "Treat this call as… Discovery/Sales/Fundraising". Verified live: the same session that misrouted re-classified to `other`/"vendor pitch and close" → typed flex on Regenerate→Auto.

## Live coach auto-selection — flag-gated General→detected hand-off (2026-07-08)

Pass 3 of the report-routing design: a General-mode session can now detect the call type on the LIVE transcript and silently swap in the right coach mid-call. Behind `settings.coach.auto_select_coach`, **default off pending the eval review** — the `nugget-eval` results (accuracy-by-elapsed-time, custom-mis-match rate, generated-vs-curated quality) decide whether this becomes default behavior.

**Detection IS the Pass 2 classifier — no parallel path.** The selector calls `classify_call` on the growing finalized-utterance snapshot (adapter `selector::to_utterance_rows`); the parse was extracted to `classify::parse_classification` (fence-strip + strict parse + `normalize`) so report time, live selection, and the eval harness share exactly one path from raw model text to a verdict. Because `normalize` runs inside it, **the direction invariant holds live by construction**: a them-selling call reaches routing as `other` and can never auto-select the sales coach (regression-tested).

**Live routing delegates, never restates.** `route_live` (classify.rs, next to `route_report`) pattern-matches on `route_report`'s output: `Curated(kind)` → swap to that built-in; `Flex(Typed)` from `other`@HIGH → the uncatalogued-type path; everything else → stay in General. The confidence policy cannot drift between the two surfaces — pinned by an exhaustive delegation-invariant test.

**Selection priority for confident-but-uncatalogued types: the user's own modes beat generation.** A coach the user deliberately built for a call type beats one inferred live from a partial transcript — but a WRONG custom-mode match is worse than generating (it coaches with a real-but-wrong rulebook the user trusts because they wrote it). So the matcher (one small Haiku call on the `classify` surface, prompt in `coach/selector.rs`) is **abstain-biased**: it sees ONLY the classification verdict + measured stats + each mode's metadata (never the transcript — same contamination discipline as the classifier), must answer `fit: strong` with an id copied verbatim from the list, and anything else — weak, none, hallucinated id, parse failure, timeout — falls through to generation. A matched swap sets `sessions.mode = custom:<id>`, so the report runs that mode's own rubric exactly as if the user had picked it at start (the attached classification note + "Generate {X} instead" override are the wrong-match recovery). Generation reuses the server-side compiler via the extracted `compile_mode_via_backend` (~30-45s, General keeps coaching meanwhile); the result is an **ephemeral** `CustomMode` (`generated:<session_id>`) that is never persisted anywhere — DB mode stays `general`, so the report classification-routes to the typed flex frame, which is the correct frame for these calls.

**The swap is a respawn, not a relabel.** Mode determines WHICH tasks exist (General: coach loop + observer + state loop, no guidance; discovery: coach + guidance; …), and every loop captures its prompt at spawn — so the mode-determined task set was extracted into `spawn_coach_layer` (one "coach-layer generation" per swap, used by BOTH `run_live_recording` and `start_file_session`, deduplicating what had been two diverging copies). A generation has its own watch cancel channel; a combiner task forwards session-cancel or the handle's kill signal into it and always sends `true` before exiting (the loops poll `changed()` and would spin on a dropped-but-unsignalled sender). Session-level plumbing (audio, Deepgram, forwarders, watchdogs, buffer, nudge/stats channels) is untouched by a swap. Three shared-state rules the respawn must respect: the **`SurfaceGate` is mutated in place** (`set_config`) because the session-level forwarders hold the same Arc — a second gate would split-brain admission, and preserving `last_surfaced` makes the anti-burst floor span the swap; **seat labels** are re-derived from the target under the buffer lock (General's neutral YOU/THEM become the new coach's tokens); a swapped-in **state loop starts at cursor 0**, folding the pre-swap conversation into the new mode's extracted state. The buffer's `last_coached_len` carries over, so the new coach treats pre-swap transcript as context and doesn't re-flag old moments.

**One-shot, gated, capped.** First selection only — every swap path exits the selector (re-routing/self-verification is Pass 4). Attempt gating is pure policy in `coach/selector.rs`: first classify at ≥90s elapsed AND ≥12 finalized utterances AND the counterpart has spoken; re-attempts need ≥10 new utterances or ≥75s new transcript; hard caps at 12 attempts / 20 minutes (transcript-time growth gates mean a paused call stops burning attempts). All consts, to be re-tuned from the eval's curve, not intuition. **Stereo-only on live sessions**: mono fallback attributes speakers by diarization order (first speaker = founder), so a seat-inverted transcript could swap with high confidence on the wrong premise — deterministic channel attribution is a precondition; file replays (always diarized recordings) keep the selector for testing.

**Swap guards (all selection kinds share one `perform_swap` path so the guard set can't diverge).** Verdicts can land after Stop — the selector's awaits run 30–90s — so before any swap it re-checks the session cancel signal AND liveness (the ActiveSession map; the DB mode alone can't tell, it stays "general" after stop), then that the stored mode is still "general". The mode persist itself is an atomic check-and-set (`set_session_mode_if_current`, only overwrites "general") so an explicit user relabel landing inside the check→write window wins and is never clobbered — the swapped-in coach keeps running in that rare case (no rollback path this pass; loud warn log). The dying generation's state loops re-check cancel after their in-flight extraction returns, so a cancelled General extraction can never overwrite the swapped-in mode's persisted state.

**Accepted gaps (deliberate, revisit in Pass 4+):** swapped-in custom modes' `lexical_match` rules don't fire live (the forwarder's matcher is captured at session start; their audit rubric still covers them post-call); the pre-call context summary was written under General framing and is reused verbatim; one in-flight old-mode nudge can land right after a swap (benign — gated and persisted normally; in the worst interleaving its prompt renders with the new mode's seat labels for one tick); a generated-coach swap kills the General state loop, so its `session_state_json` is CLEARED at swap time — the flex report omits the open-loops section rather than presenting a minute-N snapshot as session-spanning fact (honest absence over stale assertion); each classify attempt re-sends the growing transcript uncached (≤12 attempts ≈ $0.03-0.05/session worst case on Haiku — a cache_control marker on the transcript prefix is a known optimization if the flag goes default).

**UI + telemetry.** The swap is silent by spec — no prompt, no toast; the LiveSession mode chip quietly updates (`coach:auto_selected` local event; generated coaches show their compiled label while the wire mode stays general) and the mode locks. New closed-enum event `coach_auto_selected { from_mode, to_mode, selection: curated|existing_custom|generated, classified_type, confidence, elapsed_sec, classify_attempts, custom_mode_id?, generation_latency_ms? }` (+ backend Zod mirror — **deploy backend before/with desktop**); per-attempt COGS rides the existing `ModelCallCompleted{surface: classify}` lines. Worst-case selector spend is ~12 Haiku calls on a growing transcript (~$0.05 on a long call).

**Eval harness (`nugget-eval`).** First offline eval in the repo: a feature-gated bin (`cargo run -p nugget --features eval-bin --bin nugget-eval`, excluded from all default builds) that reuses the production prompt builders/parser/routing/replay over a read-only copy of the dogfood DB, calling Anthropic directly via `ANTHROPIC_API_KEY` (the one transport divergence, isolated in its model client). Study 1: classify prefixes at elapsed-time cutoffs vs the full-transcript reference → the accuracy-by-elapsed-time curve, premature-wrong-swap rate, custom-match fire/mis-match rates, latency. Study 2: for confidently-curated calls, compile a generated coach from the earliest-swap prefix verdict (realistic selector input) and `drive_replay` the same call through generated vs curated prompts — raw side-by-side nudge tables for human judgment, no auto-conclusion.

**Dogfood amendment (2026-07-08): discovery swaps need two consecutive verdicts.** Both the offline eval and the first live dogfood round showed the same asymmetry: every wrong swap was INTO discovery — sales calls and evaluation-shaped calls (a vendor pitch, a therapist intake) open with discovery-shaped questions, and the early misread carries high confidence and persists for minutes (so raising the first-attempt floor doesn't fix it). `selector::SwapConfirmation` now requires TWO consecutive discovery verdicts before a discovery swap (any other verdict in between — including Stay — resets the streak); sales/fundraising/matched-custom/generated stay single-shot because they showed no such over-prediction. Costs one extra attempt (~75s of added latency) only when discovery is the candidate. The eval's per-prefix Study 1 numbers predate this rule — its single-verdict discovery swap rates overstate what the shipped selector will do.

## Live re-routing (Pass 4) assessed and SKIPPED (2026-07-08)

The spec's Q2 "live re-routing half" (revise the live mode mid-call if the call turns out to be something else) was evaluated before building, per the pass's own demand. **Decision: skip.** Evidence from simulating a revision policy (2 consecutive agreeing verdicts to switch, hysteresis as specced) over the recorded per-cutoff verdict sequences of both eval runs (~64 session-sequences): **2 corrections of a wrong first pick vs 3 harmful switches away from a CORRECT first pick + 1 wrong→different-wrong** — and zero observed instances of the motivating scenario (a call genuinely changing type mid-call). Root cause: late-window classifier verdicts oscillate between ADJACENT frames (discovery ↔ user-research ↔ beta-feedback) where even the full-transcript reference flips between runs; a revision policy consumes the same noisy stream that caused the wrong first picks it would fix. Pass 2 (report-time reclassification) + Pass 3's hardened first pick already cover the residual harm.

**Revisit trigger:** fleet telemetry shows `audit_generated.matched_live_mode = false` on more than ~10% of auto-selected sessions (join against `coach_auto_selected`), or a real mid-call type-shift shows up in dogfood. Any future revision policy must FIRST show a favorable correction:harm ratio in `nugget-eval --study 3` (the revision-policy simulator built in place of the feature — replays recorded verdict sequences through a policy grid at zero API cost) on real-call data.

The selector's one-shot design (every swap path exits) is therefore DELIBERATE, not a pending pass. Related same-day dogfood additions: curated reports now name their frame ("Sales report" + classified-as footer); generated coaches persist their label + compiled rulebook on the session row (`auto_coach_label`/`auto_coach_json`) so review surfaces show what actually coached the call and a post-call **"Save this coach"** button turns the ephemeral rulebook into a real custom mode via the existing save flow; and the classifier extracts transcript-evidenced participant names/roles (`userName`/`counterpartName`/`counterpartRole`, optional, local-only) which feed a "## Participants" block so report prose says "Kenneth pushed back" instead of "THEM pushed back" (transcript seat tokens unchanged — they're line tags; the fundraising single-voice and custom seat-aware guardrails depend on them). The custom-audit path now classifies BEFORE generating so names reach the prose; the follow-up email prefers the ascertained counterpart name over the generic "the prospect".

**Parked for its own pass: report tone + structure overhaul** — research-backed constructive-feedback framing (wins-first, task-focused misses, wise-feedback assurance) and tighter value-first layout, with the CLAUDE.md-protected skepticism/evidence/counter-interpretation sentences preserved verbatim. Design sketch lives in the Pass 4 plan; ROADMAP carries the entry.

**Accepted 2026-07-08 (dogfood round 3): flag flipped default-ON.** After the two-verdict rule, the interview/person-assessment classifier boundary, and the GEN-03 unpunctuated-question anchor fix, all four dogfooded call types behaved (interview → generated screening coach; therapy intake → generated; sales → held early discovery read then swapped to Sales; incoherent roleplay honestly not-a-call). `coach.auto_select_coach` now defaults on (Settings toggle remains; explicit false is respected). Priority decision affirmed: **curated verdicts stay above custom-mode matching** — the matcher consults the user's modes only on `other` verdicts; revisit when Pass 4's re-routing lands (it corrects wrong-cousin swaps anyway).

**Same round: coach generation gets one retry per session (`MAX_COMPILE_ATTEMPTS = 2`).** A dogfooded job-interview call hit transient upstream failures on the compile and the selector retried on every subsequent verdict (~every 60-75s) — four Opus compiles (~13K input tokens each) in three minutes, all failing, most likely re-tripping the same per-minute rate windows they were victims of (each failed retry still SENDS the full compile input). The local compile route itself was verified healthy in isolation. Now: first failure gets one retry; after that the selector skips generation but stays alive for matcher swaps. General holds — the designed degradation.

## Practice Mode Pass 2 — personas, arms, and the pre-committed A/B analysis (2026-07-14)

Pass 2 (branch `feat/practice-pass2`) opens practice to any coach mode + any persona and ships the measurement design. The load-bearing decisions, written down BEFORE the first dogfood datum lands:

**Personas are a separate compiled artifact, not a `CustomMode`.** A persona describes how a counterpart BEHAVES; a mode describes what a coach FLAGS — and anything in `custom_modes.json` becomes a live-selector swap candidate on real calls. `PracticePersona` gets its own backend table (`practice_personas`, migration 0012, opaque payload), CRUD + compile routes (`/v1/personas/*`), a server-side compiler prompt (`persona_compiler_prompt.ts`, Opus, `research_profile?` seam populated by nothing in v1), and a desktop write-through cache (`store/practice_personas.rs`). Built-in archetypes are checked-in compiled JSON fixtures (`practice/personas/*.json`) in exactly the compiler's output shape — each curated mode gets the counterpart its methodology warns about (discovery: a vague-when-led operator and a compliment-trap enthusiast; sales: an information-guarding buyer; fundraising: the Pass-1 seed VC). The meeting itself is NOT persona prose: `conversation_frame` derives the seat block from the practiced mode at session start, which is what keeps any persona coherent under any mode. The Rust safety floor (never-deny-AI, spoken-only) still wraps every persona and the compiler prompt is forbidden from emitting its own version.

**Coached vs uncoached is structural, and assignment is counterbalanced.** The uncoached arm never calls `spawn_coach_layer` — no coach loop, no guidance, no nudge channel; the arms differ by exactly one spawn (the General-mode principle). The setup screen pre-selects an arm from a stable FNV-1a coin flip on `install_id` (`practice_default_arm`); users freely override, and telemetry records `default_arm` + the chosen arm so self-selection is measurable rather than assumed away. The live selector provably never spawns for practice: both live spawn sites route through `live_selector_eligible()`, which hard-refuses `is_practice` (unit-tested) — a mid-session coach swap would corrupt the arms.

**The primary outcome is the deterministic vector; the model composite is secondary.** `practice/prosody.rs` computes, at stop, for BOTH arms, from the persisted transcript + nudges + engine counters: talk ratio, founder words, open/closed question counts (lexical detector incl. imperative-open "tell me / walk me" forms), time-to-first-question, monologue spans, filler rate (lexical fillers only — what the ASR transcribes; consistent across arms, conservative in absolute terms), founder reaction p50, and event-level **nudge compliance** per family — open-question nudges (open question in the next 60s of founder speech), monologue nudges (next floor-holding span shorter than the nudged one), custom lexical avoid-rules (no pattern recurrence in 90s). Family membership is mode-curated (discovery = all rules; fundraising F-05/F-03c; sales minus S-09/S-11/S-12b; general GEN-01*; custom = `lexical_match` rules only); everything else counts as fired with NO invented compliance number, and fired/evaluable/complied are reported separately so unevaluable windows can't bias rates. Arm parity is structural: `compute_metrics` has no coached input anywhere, asserted by a test. The vector persists as `sessions.practice_metrics_json` and rides `practice_session_ended`. Audit composites stay secondary because audits ingest nudge history — they are not blind to condition. **The detectors freeze at `METRICS_VERSION = 1` now that dogfood begins; any semantic change bumps the version and splits the series.**

**Pre-committed analysis (before data exists):** the question is *does practicing WITH live coaching improve subsequent UNCOACHED performance?* Unit of analysis = per-install ordered session series (`install → [session(arm, vector, t)]` via `practice_session_started/ended` + the started/ended join). Primary comparison: within-subject — for installs with ≥1 coached session followed by ≥1 uncoached session, compare the uncoached vector fields (open-question ratio up, talk ratio down toward ~50%, monologue max down, time-to-first-question down) against that install's FIRST-session baseline; between-subject default-arm contrast (default_arm as instrument) is the check on self-selection. Event-level nudge-compliance rates are the best-powered signal at dogfood N (hundreds of events per user vs a handful of sessions) and test the live-nudge hypothesis directly. V1 data is observational; no causal claim beyond direction + consistency until randomized assignment post-dogfood.

**Pre-committed dogfood gate (behavioral, decided before recruiting):** ≥3 of 5 dogfooders start a second practice session unprompted within 7 days (secondary: median session ≥8 min). Below the bar → structured interviews + persona-quality review before further passes; at/above → Pass 3 (latency). Not "did they say it was useful."

Also fixed this pass, small but load-bearing: the daily log files are now named by LOCAL date (`logging.rs`) — tracing-appender's UTC naming put every evening session's logs in "tomorrow's" file, which Pass-1 triage misread as "the file appender writes 0 bytes" (it never did; the companion illusion was Windows reporting stale sizes for open file handles).

**Checkpoint dogfood correction (2026-07-14, five spoken runs): mode-conditioned counterpart + mode-owned personas.** The Pass-2 bet above — a mode-agnostic persona plus a thin `conversation_frame` keeps any persona coherent under any mode — was FALSIFIED by dogfood and revised. The persona prose and the turn policy were both fundraising-shaped ("founder pitches, investor listens/probes/stays silent"), and the frame was too weak to redirect them: a discovery counterpart interviewed the founder back and rescued weak questions (the opposite of what discovery practice needs — a real operator gives vague/false-praise answers under leading questions), and a press-interview counterpart explained the founder's own product. The mode-matched run (seed VC + fundraising) worked precisely because nothing was mismatched. Fix: `TURN_POLICY` split into `TURN_POLICY_CORE` (mode-independent turn mechanics) + a mode-derived `persona::role_contract` appended by the engine and Rust-owned like the safety floor, so it holds over EVERY persona — discovery makes the counterpart the interviewed *subject* (answer, never interview back, reward sharp past-anchored questions with detail, give the flat non-committal non-answer under leading/hypothetical ones, never coach), sales guards information, fundraising keeps the Pass-1 pitch-audience behavior, general/custom follow the seat labels. `conversation_frame` is trimmed to just the meeting setup. The behavior fix was verified against Haiku directly (leading question → "yeah, maybe, could be useful" + deflection; sharp past-anchored question → concrete detail) before spoken re-test. Personas are now **mode-owned** (`persona.modes`, serde-aliased from the old `suggested_modes`): the picker filters strictly for the three curated builtins, treats general/custom as wildcards, and offers a reuse-into-another-call-type duplicate flow — a persona pitched at a VC has no business showing under a discovery call. Two smaller dogfood fixes rode along: the Summary tab now triggers generate-on-view itself (it was purely presentational — only CoachingReport generated on view, so on a practice session the Summary tab spun until you opened the Coaching tab and came back), and markdown emphasis is stripped before TTS (`strip_spoken_markup`) because Aura-2 voiced the asterisks aloud ("you spoke the stars out loud"). Parked, unchanged: report/summary generation ~4 min (Pass 6; interim lever = swap the audit surface to Haiku) and the TTFT outliers (Pass 3).

## Diarization: mono + Speechmatics replaces stereo channel attribution (2026-07-14)

**Problem.** The two-channel layout (L=mic, R=system, channel→speaker) has two structural failures observed on the Jul 8 3-person call: ≥2 remote speakers collapse into one label (attribution is by channel; the diarizer never gets a vote), and laptop-speaker echo re-transcribes remote voices as YOU (all three mitigation layers failed or were bypassed).

**Decision.** Migrate the main path to **mono mixed audio + Speechmatics streaming `diarization: "speaker"`**, YOU pinned by non-biometric mic-energy correlation (we hold mic and system separately pre-mix, so per-window RMS dominance identifies the founder's diarizer label — works headphones or speakers, no voiceprint, no legal track). Deepgram stereo stays as the fallback + rollout A/B via the existing `settings.transcription.provider`. Full design: `docs/superpowers/specs/2026-07-14-diarization-speechmatics-design.md`; provider research + spike evidence: `docs/DIARIZATION_RESEARCH.md`.

**Why Speechmatics** (spike harness `apps/desktop/spike/`, real recordings under dogfood echo conditions): 0 attribution errors vs Deepgram's 3 on a 3-speaker echo clip (Deepgram's included phantom words assigned to the *user* — the error class that poisons talk-ratio); caught a sparse one-line speaker Deepgram erased entirely; user label stable across a 12.5-min silent gap on a 36-min stream; finals latency tunable to ~1.3s (`max_delay=1.0`) with no observed label cost; diarization included in base price (~$0.0067/min list); GDPR-processor/no-default-training posture + self-hosted container option. Deepgram streaming has no newer diarizer (`diarize_model` → 400) and its default produced every observed failure. Key reframe from the spike: on mono+diarize *both* providers held 3 echo-condition speakers apart — the Jul 8 collapse was the channel architecture, not primarily the vendor; the vendor choice is about the error margin.

**First-pass coaching scope.** Coaching logic stays founder-vs-everyone; `Utterance` gains `remote_label: Option<u8>` preserved end-to-end (DB JSON additive, UI "Prospect 2" chips, prompt line tags `PROSPECT 1:`/`PROSPECT 2:` instead of one merged counterpart — no rubric changes). Per-speaker coaching moves (quiet-stakeholder nudge, MEDDPICC role attribution) become pure prompt/rule work later — parked to ROADMAP, unblocked by the data model.

**Approach pivot — channel_and_speaker, not mono+pinning (2026-07-15, same day, after Phase 1 dogfood).** The mono-mix + `diarization:"speaker"` + non-biometric mic-RMS YOU-pinning approach was built and dogfooded through four rounds. It fixed a real capture bug (system-audio reader treated a full channel as a dead receiver — likely the long-standing silent-tap culprit, worth cherry-picking to the Deepgram path) and worked for clean turn-taking, but round 4 exposed a fatal upstream failure: **single-stream diarization of a mono mix merges a short founder interjection into the adjacent remote speaker's label** (both speakers AND headphones), which no seat heuristic can recover. Pivoted to **`channel_and_speaker`**: mic and system sent as separate channels, mic="you" (founder by construction — the exact mechanism the shipped Deepgram stereo path already uses, so it inherits identical Mac/Windows/speakers/headphones correctness and echo handling), system diarized into remotes (the original Jul 8 goal). This is a strict superset of shipped behavior — it fixes echo-inversion, short interjections, AND founder-over-remote overlap at once, and satisfies the hard requirement that it work for every audio configuration with none prioritized. `transcribe/seat.rs` and the seat_pinned/seat_pin_seconds telemetry (never shipped) were deleted. Design doc §5c has the full reasoning.

**macOS OS-level AEC mic — the missing echo defense under channel_and_speaker (2026-07-15).** `channel_and_speaker` makes the mic channel = founder *by construction*, but on laptop speakers the raw cpal mic physically picks up the remote party's voice playing out of the speakers, so the "founder" channel carried the remote's echo and it transcribed as YOU. Every text-level (EchoGuard) and amplitude-level (echo_gate) mitigation is a patch over a mic that was never cleaned at the source. Windows never had this problem because its mic already comes off the `eCommunications` endpoint, which the audio driver runs OS-level AEC on. macOS had no equivalent because we captured the mic with cpal (raw, no processing). Fix: capture the macOS mic through the **Swift helper in `--mic` mode** — `AVAudioEngine` with `setVoiceProcessingEnabled(true)`, Apple's Voice-Processing I/O (AEC referencing the system audio output + noise suppression + AGC). This is the same class of OS-level echo cancellation Windows gets for free, and the same technique Granola/Zoom/Meet use to stay clean on speakers (verified against a Granola-vs-Nugget side-by-side on the user's Mac, no headphones: Granola cleanly separated Me/Them with zero duplication; raw-cpal Nugget leaked the remote into the founder). Falls back to raw cpal mic if the helper is missing or voice processing fails to start, so no session loses founder audio. This satisfies the hard requirement — accurate on **speakers or headphones, Mac or Windows, no configuration prioritized** — because it removes the echo before diarization/attribution ever sees it, rather than trying to untangle it after. An earlier attempt to do AEC in-app with the `sonora-aec3` crate was reverted: it panicked (`slice index starts at 13 but ends at 12`) under live frame sizes. OS-level voice processing is both more robust and zero-maintenance.

Two follow-on fixes on the same mic path (2026-07-15 dogfood): (1) **Ducking** — voice processing ducks other system audio by default (the "music goes quiet on a call" behavior), but here the remote party's audio IS that other audio, so it made the live call quieter for the user; set `duckingLevel=.min` (macOS 14+) since the AEC has demonstrated headroom. (2) **Mid-session audio-route changes** — `AVAudioEngine` tears itself down on a hardware-config change, so plugging/unplugging headphones mid-call killed the mic tap and the founder vanished from the transcript. `MicCapture` now observes `AVAudioEngineConfigurationChange` and rebuilds the tap + restarts the engine on the new device; the mic keeps emitting its native rate (voice processing keeps the input format stable across the switch, so the parent's latched rate stays valid and its native→16 kHz resample still applies). An attempt to instead resample to a fixed 16 kHz *inside* the helper (`AVAudioConverter`) was reverted the same day — it emitted silent frames and the founder channel went dead from t=0. Windows already recovered from route changes (re-acquires the default `eCommunications` endpoint on `DEVICE_INVALIDATED`); macOS was the only gap.

**Rollout.** Phase 0 backend `/v1/speechmatics/token` mint (org key never reaches a device, mirrors the Deepgram grant path); Phase 1 `SpeechmaticsStream` behind the provider setting, all-remote→Prospect, dogfood; Phase 2 labels through DB/UI/prompts; Phase 3 default flip after clean dogfood on both platforms × headphones/speakers; Phase 4 leftovers (`channel_and_speaker` only if pinning underperforms, EchoGuard simplification). Verify-in-Phase-1 item: Speechmatics finals label-stability (documented sentence-boundary corrections; we consume finals only).

## Diarization Phase 3: Speechmatics becomes the default provider (2026-07-16)

**Decision.** `transcription.provider` defaults to `speechmatics`. Deepgram remains: (a) the automatic fallback on Speechmatics token/connect failure (`sm_fallback`), (b) the silent route for mono capture and file replay (`channel_and_speaker` needs both channels), (c) the hand-edit escape hatch for debugging, and (d) practice mode's hard dependency (raw turn events + Aura-2 TTS — see the practice reconciliation note in the beta.9 merge).

**The flip needs a migration, not just a new `Default`.** `settings::save()` materializes every field to disk and `load_or_default` writes the file on first launch (install_id backfill), so every existing install carries `"provider": "deepgram"` in settings.json even though the setting has no UI and was never a user choice. A new `settings_version` marker (`store/settings.rs::migrate`, version 0 → 1) rewrites that stale materialized default exactly once; a hand-edit back to `"deepgram"` after migration is respected because the version is already current. This marker is the reusable mechanism for any future stored-default flip.

**Gate status at flip time.** macOS dogfood clean across headphones/speakers (Phase 1–2, multi-remote confirmed 2026-07-16 in dogfood). Windows × headphones/speakers validation still owed — the flip lands on the feature branch now, but the branch merging to main / shipping in a fleet build remains gated on the full matrix from the 2026-07-14 rollout plan. Sequencing: the branch merge must be accompanied by a backend deploy carrying `/v1/speechmatics/token` + the `SPEECHMATICS_API_KEY` Fly secret; the key is `optional` in config.ts (boot won't catch it missing — the failure mode is every session quietly running `sm_fallback=true` Deepgram, visible in telemetry).

## VPIO shared-state conflict with conferencing apps — AGC disabled, AEC kept (2026-07-16)

**Bug (internal.6, first build carrying the voice-processed mic).** On a real Zoom call, laptop speakers + built-in mic (no headphones), starting a Nugget live session made the founder's outbound voice much quieter to near-inaudible for the remote party; the founder heard the remote fine. Headphones on → fine. No session → fine. Timeline is exact: `32f1612` (voice-processed mic, 2026-07-15) is an ancestor of `v0.2.0-internal.6` and not of internal.5, and no pre-VPIO build ever showed this.

**Root cause class: Apple's Voice-Processing I/O is shared-device state, not per-process DSP.** This is a known, unfixed, undocumented macOS behavior: Apple forums thread 751100 (May 2024) describes the identical scenario — an app enabling voice processing alongside Zoom "seems to cut off the input stream from the other" — with zero Apple response; Safari's own Web-Audio AEC triggers the same conflict. Firefox retreated from VPIO over shared-state breakage (Bugzilla 1869526: VPIO forces mono, churns the HAL unit, breaks the mic indicator); Chrome flagged cross-app interaction as an open risk when it trialed macOS native AEC. Three candidate mechanisms, none authoritatively documented: (1) VPIO reconfigures the input *device* (format changes, hidden input+output aggregate for the AEC reference) and can starve another client's running IOProc; (2) the macOS input-gain slider is GLOBAL, and VPIO's AGC fights the conferencing app's own auto-level (Zoom "automatically adjust microphone volume") over it — cumulative over minutes, only provoked when far-end voice plays on speakers (matches the headphones asymmetry); (3) double-AEC gating in Zoom's DSP. "Much quieter" rather than binary silence pointed at (2).

**Fix: disable only VPIO's AGC (`isVoiceProcessingAGCEnabled = false`, macOS 14+), keep AEC + noise suppression.** The 2026-07-15 attribution win (clean founder channel on speakers) comes entirely from the AEC, which is untouched; AGC only auto-levels our transcription feed, and Deepgram/Speechmatics never needed it. This removes our half of the global-gain fight while preserving the you/them separation — the constraint that ruled out the obvious "fall back to raw mic when a meeting app holds the mic" gate.

**Validation state.** Solo Mac↔phone Zoom test on the fix build: founder audible at the far end with a slight residual quieting when the session starts — expected under this architecture (VPIO still reconfigures the shared device path; NS trims perceived loudness for every other mic client) and accepted for dogfood. The controlled internal.6 A/B (watch the global Input-volume slider walk down over ~1 min of speech vs stay pegged on the fix) and a real colleague call remain the confirmation gates. **Revisit trigger:** any dogfooder's counterpart reports difficulty hearing them → prioritize the durable path below.

**Durable path (roadmap): reference-based software AEC — the Granola/Recall.ai pattern.** Raw cpal mic (zero shared OS state, structurally cannot affect Zoom) + our own echo canceller using the SCK system-audio stream as the far-end reference (both already meet in the forwarder); WebRTC AEC3 via `webrtc-audio-processing` is the serious candidate (drift-tolerant), speexdsp the simple one. Our bar is attribution-grade, not call-grade. De-risk offline first, per this repo's spike pattern: record raw mic + SCK from one real speaker call, run AEC3 over the files, measure echo residue against the VPIO transcript before touching the live path. Note: CATap/process taps and ScreenCaptureKit `captureMicrophone` do NOT solve this — output-only / no built-in AEC respectively — and no cooperative VPIO mode exists.

## Practice Mode — Terms of Service + Privacy Policy update (2026-07-16)

Practice Mode shipped (merged, `0.2.0-beta.9`), so the legal docs in `apps/desktop/src/lib/legal.ts` were updated to cover it and bumped (`CURRENT_TOS_VERSION` → `2026-07-16-v9`, `CURRENT_PP_VERSION` → `2026-07-16-v10`; regenerated `site/terms.html` + `site/privacy.html` via `pnpm legal:generate`). The bump re-prompts every user to re-accept on the next build. **These edits are drafting input pending counsel review — they were staged and merged at the founder's direction, not after a legal review.** What changed and why:

- **New defined terms** (Practice Mode, AI Counterpart, Practice Persona); Practice Personas fold into "User-Created Content" so existing UCC obligations attach.
- **New ToS §3.5 (AI Counterpart disclaimer)** — the load-bearing addition. Framed to preserve the "realistic practice" product claim while disclaiming *outcome prediction and reliance* (a simulation, doesn't predict how a real person/deal goes, rehearsal aid not a forecast), not the rehearsal value itself — deliberately, to avoid a marketing-vs-ToS contradiction.
- **New ToS §5.6 (Practice Personas)** — personas (built-in and user) are **fictional** and don't represent any real person (the defamation/false-light shield); we don't guarantee any persona's outputs; the user is responsible for reviewing/using *any* persona; and for user-authored ones, a representation/warranty against unlawful impersonation + an indemnity (§14.1) — scoped to *unlawful* impersonation so it doesn't self-block the future research feature.
- **Authorship framing corrected** — dropped "authored by you, not by us" from §5.1/§5.6 (both contestable for AI-compiled output and false for built-ins we author) in favor of "created from your inputs / compiled by AI at your direction" + "we don't review/verify/endorse."
- **Voice** — dropped any warranty about the TTS provider's voice-model provenance ("not a recording of anyone"); we only state it's machine-generated and not intended as any specific real person's voice, and that we don't control the provider's models.
- **Safety floor** stated as design-intent ("designed so that … cannot override … provided without warranty"), not an absolute guarantee, to avoid a representation-vs-reality gap if it ever fails.
- **Data-accuracy fixes** — Practice Persona definitions added to every server-storage / De-Identified-Data enumeration (ToS §7.1/§8.1/§8.4, PP §1.1/§2/§3.1/§3.3), TTS added as a Third-Party provider *category* (PP §3.2/§4/§8), synthesized-audio flow described (direct device↔provider, not stored), and practice behavioral metrics disclosed as content-free counts.

**Deferred to counsel-before-build:** the "research a real person → build a persona *inspired by* their public statements" feature (the inert `research_profile` seam in the persona compiler). It implicates right of publicity (varies by state, some post-mortem), defamation/false-light, and privacy (public ≠ free-to-use), and its terms depend on how it's designed — so it gets a dedicated legal workstream *before* it's built, not pre-written now. See ROADMAP.

## Software AEC spike result — NO-GO on current capture; VPIO's reference advantage is the crux (2026-07-17)

**What was tested.** The offline validation spike (`docs/superpowers/specs/2026-07-17-aec-validation-spike-design.md`, `apps/desktop/aec-spike/`) captured a real no-headphones speaker call (raw cpal mic + SCK system, VPIO off, via the `NUGGET_CAPTURE_RAW_MIC` + `NUGGET_AUDIO_DEBUG_DIR` debug path) and ran reference-based AEC (system channel as far-end reference) over it, measuring whether it cleans the founder channel as well as VPIO. 51s, 3 labelled phases (system-only / founder-only / overlap).

**Binding finding (resolves the May question).** `sonora` (pure-Rust AEC3) again panicked on real audio — the exact `slice index starts at 13 but ends at 12` off-by-one — even though it survived synthetic fixed-frame tests. Swapped to `webrtc-audio-processing` 2.1.0 (bundled libwebrtc AEC3; builds via meson/ninja/abseil, dev-only crate so no notarization exposure). libwebrtc runs the full recording with **no panic**. So the "which binding" question is settled: the mature C++ binding is stable; sonora is not usable.

**Result: NO-GO.** libwebrtc AEC3 **perfectly preserves the founder** (±0.0 dB in the founder-only phase) but **barely cancels the echo**: ~1 dB in the founder-silent phase (best 4.8 dB across a 0–200ms stream-delay sweep; target ≥20 dB), with remote leakage remaining in every window.

**Root cause — the system channel is not a usable AEC reference on our capture.** Three independent measurements agree: sample cross-correlation of mic-echo vs system peaks at **0.02** (no linear relationship at any 0–600ms lag); envelope cross-correlation is **0.10** (mic energy barely tracks system energy even ignoring fine timing — so it is *not* merely a fixable fixed-delay/clock-drift offset); grounded per-phase RMS shows only −1.3 dB cleanup where the founder is silent. The mic carries intelligible echo (Speechmatics transcribed the podcast onto the founder channel) but it does not linearly correlate with the reference — a combination of async two-stream capture jitter (cpal mic and the SCK helper run on independent clocks/buffers; the forwarder pairs them per-tick, which is adequate for channel-based transcription but not sample-accurate enough for AEC), a ~17 dB echo-to-mic gap, and nonlinear laptop-speaker distortion. **This is why VPIO succeeds where our software AEC fails:** VPIO cancels inside the OS audio stack with privileged, sample-accurate access to the actual output reference; two independently-captured userspace streams cannot reconstruct that relationship well enough for a linear canceller.

**Consequence for the roadmap.** Software AEC is **not a drop-in replacement** for VPIO. Making it work would require solving capture-side synchronization (a sample-accurate, shared-clock mic+system reference) — a capture-architecture project, not a library swap — and even then the weak envelope correlation on this representative capture means success is not assured. The parked ROADMAP item is updated accordingly. Caveat: this is one recording on one machine/room/volume; echo strength varies with setup, so this is strong evidence, not proof across all conditions. The spike's value was negative-result: it prevented investing days wiring software AEC onto the live path before discovering the reference problem. **Next step is a product decision (keep VPIO + mitigate the Zoom-conflict pragmatically vs. fund the capture-sync project) — deferred to Jean.**

### Update (2026-07-17, same day): the fix path is known — single-clock capture, not an AEC rewrite

Competitor/architecture research (how Granola, Recall.ai, Krisp capture an AEC-grade mic+system pair) reframes the NO-GO from "software AEC doesn't work" to "software AEC needs a single-clock capture, which we don't have." Findings:

- **Confirmed mechanism:** reference AEC (AEC3/Maxine/Speex) only converges when near-end (mic) and far-end (system) share one clock, or two clocks with continuous in-kernel drift correction. Our capture is two independent clocks (cpal mic + a ScreenCaptureKit *helper subprocess*) paired loosely per forwarder tick with timestamps discarded — the exact configuration AEC cannot work in. The 0.02 correlation is drift + pairing jitter, not tuning. **Fix is upstream in capture, not in the canceller.**
- **Nobody ships VPIO.** VPIO is the starvation villain (reformats the global HAL mic to 9ch, ducks other audio to ~-51 dB — dogfood-consistent). Firefox literally tears down VPIO when the device is shared. The industry gets its AEC reference by sharing a clock at capture time instead of voice-processing the shared device. A mic opened in normal *shared* input mode does NOT starve other apps (that's how Zoom + QuickTime already coexist).
- **How the players differ:** **Recall.ai** runs its own AEC on a synchronized mic+system capture and detects the output device to *skip AEC on headphones* (had our exact mic-bleed-into-speaker-detection bug once). **Granola** runs NO own AEC — relies on the meeting app's echo cancellation + headphones + matched default devices (fails on laptop speakers, our case). **Krisp** installs a virtual mic+speaker so it owns the reference clock by construction (heavy; needs meeting-app reconfig).
- **App-agnostic, confirmed:** reference AEC operates on the system-audio mixdown, so one solution covers Zoom (native), Google Meet (Chrome), Teams identically. Must exclude our own PID from the tap (so our TTS/notifications don't pollute the reference) and bypass AEC on headphones.
- **Windows likely needs nothing:** we already capture the mic via the `eCommunications` endpoint, which applies driver-level OS AEC pre-capture. The macOS gap exists only because macOS's equivalent (VPIO) starves the shared device.

**Ranked macOS fix paths (all keep the L=mic/R=system attribution model; they change only how the pair is captured so AEC3 can converge):**
1. **Single ScreenCaptureKit stream captures BOTH mic + system (macOS 15+ `captureMicrophone`).** One SCStream delivers system `.audio` + `.microphone` buffers on the same stream clock → sample-aligned pair for free, not voice-processed (echo present but now *cancellable*). Smallest change that structurally kills the drift; matches Recall's modern path. Effort: rewire the Swift helper to one SCStream, drop VPIO. macOS 15+ only → keep current path as 14.x fallback.
2. **Private aggregate device (mic input + system process tap) with `kAudioSubDeviceDriftCompensationKey`.** One IOProc, mic+system in one buffer list on one clock, kernel drift correction. Most robust, works back to 14.4, more HAL plumbing (can't drive via AVAudioEngine — must use `AudioDeviceCreateIOProcIDWithBlock`).
3. Keep two captures but preserve `mHostTime` timestamps + continuous resample. Smallest diff, but hand-rolls the drift compensator; fragile (cpal weak on input timestamps). Stopgap only.
4. No own AEC — harden the existing channel-separation gating (EchoGuard/RMS-duck) so the remote is never *attributed* to the founder. Cheapest; leaves audible echo; the Granola strategy.

**Revised recommendation:** pursue path #1, but validate first — rebuild capture as a single-clock SCStream, re-run the existing `aec-spike` harness on that capture, and confirm AEC3 converges (≥20 dB) BEFORE touching the live path. The harness is already built for exactly this re-validation. This is well-scoped moderate work with a shipping precedent, not the multi-week uncertainty first quoted. Next-step decision (validate-first spike vs commit to live integration) is Jean's.

### Validated (2026-07-17, same day): single-clock capture flips the NO-GO to a GO

Built the `--synced-capture` spike mode in the Swift helper (one SCStream captures BOTH `.microphone` (macOS 15+) and `.audio` on the same stream clock, PTS-aligned to a 16 kHz mono grid, written L=mic/R=system). Re-recorded the same 3-phase speaker take through it and re-ran the `aec-spike` harness. Result on the single-clock capture vs the earlier two-clock one:

- **Mic↔system correlation jumped** from sample 0.02 / envelope 0.10 (two-clock, unalignable) to **sample 0.257 / envelope 0.865** (single-clock, cleanly alignable, ~40 ms echo delay). The envelope 0.865 confirms the echo now tracks the reference — the missing precondition, supplied purely by sharing a capture clock.
- **Echo cancellation went from ~1 dB to ~15 dB** with zero founder attenuation. Grounded per-phase (founder-silent window): raw mic −38.6 dBFS → cleaned −53.4 dBFS = **−14.8 dB echo removed**; founder-only window ±0.0 dB (voice perfectly preserved); overlap/double-talk −2.4 dB (inherently the hard case). libwebrtc AEC3, default `EchoCanceller::Full`, no tuning.

**Conclusion: the diagnosis and the fix are confirmed.** Reference AEC was never the problem — the two-clock capture was. A single-clock capture (SCK `captureMicrophone`, macOS 15+) supplies the alignable reference and unlocks real cancellation, without VPIO (so no shared-device starvation, no Zoom conflict). The path #1 approach is validated for live integration.

**Caveats / remaining work before shipping:** (1) −14.8 dB is short of the ≥20 dB "broadcast" target — but our bar is attribution-grade (residual echo sits at −53 dBFS, ~18 dB below the founder's own voice); the true test is whether the residual still transcribes as the founder — confirm by transcribing the cleaned mic (the skipped Task 7) before/at live integration. Config tuning (residual echo suppressor) is headroom to close the gap. (2) macOS 15+ only → keep the current path as the 14.x fallback. (3) Live integration is its own spec: move the mic onto the SCK stream, drop VPIO on macOS 15+, feed AEC3 in the forwarder, add output-device detection (bypass AEC on headphones, per Recall). A harness bug found + fixed along the way: `aec::cancel` fail-opened the whole signal on a non-multiple-of-160 length (Ctrl-C captures) — now processes the whole-frame prefix and passes the remainder through.

### Attribution confirmed by transcription (2026-07-17) — the fix works end-to-end

Transcribed the raw mic vs the AEC-cleaned mic (both from the single-clock `synced.wav`) through Speechmatics (reused `nugget-diar-spike`, no new code). The founder-silent "echo-only" phase (00:00–00:17) is the decisive window:

- **Raw mic:** the podcast echo transcribes as founder speech — `[00:03] "They do an EBITDA multiple... a real company"`, `[00:15] "There's like the real answer"` — 169 words, **3 speakers** (podcast voices misattributed onto the founder channel), 6 speaker switches.
- **Cleaned mic:** the entire 00:00–00:17 window is **empty**; the transcript begins only when the founder actually speaks at 00:20 — 63 words, **1 speaker**, 0 switches. ~106 echo words removed; the founder's own speech (including the talk-over-video phase) is fully preserved.

**End-to-end result: the single-clock capture + libwebrtc AEC3 eliminates the echo misattribution** (the actual product harm), not just reduces echo energy. Combined with the −14.8 dB acoustic reduction and ±0.0 dB founder preservation, the approach is fully validated. Cleared to plan live integration (path #1: mic onto the SCK stream, drop VPIO on macOS 15+, AEC3 in the forwarder, bypass-on-headphones, 14.x fallback).

### Shippability CONFIRMED (2026-07-17): libwebrtc notarizes in the signed universal app

The `v0.2.0-internal.7` de-risk build (bundled libwebrtc linked on the Apple-Silicon slice via the `aec3::selftest` probe) built, signed, and **notarized — "status Accepted"** — and produced `Nugget_0.2.0-internal.7_universal.dmg`. So shipping AEC3 in the release app is proven. Three CI-environment fixes were required, surfaced one at a time by the de-risk (all now in `.github/workflows/release.yml`):

1. **meson + ninja** must be installed on the macOS runner — the bundled `webrtc-audio-processing` C++ build needs them (`brew install meson ninja`); the runner shipped neither → "Failed to execute meson".
2. **Runner bumped `macos-14` → `macos-15`** — the Swift helper's single-clock capture uses the macOS 15 `captureMicrophone` API, whose symbols are absent from the macOS 14 SDK. (Deployment target unchanged; the API is `@available`-gated, so older-macOS users are unaffected.)
3. **libwebrtc scoped to `target_arch = "aarch64"`** (from the earlier entry) — it does not cross-compile x86_64 on the arm64 runner; the x86_64 slice omits it and Intel Macs fall back.

Net: AEC3 ships on Apple Silicon (macOS 15+); Intel/older macOS keep the current mic path. The `aec3::selftest` startup probe is temporary scaffolding — the real forwarder integration replaces it. **Green light for the full live-integration spec.**

### Live integration VALIDATED on real hardware (2026-07-17)

The single-clock SCK capture + streaming libwebrtc AEC3 path (macOS 15+/arm64) was integrated into the live call path (spec + plan under `docs/superpowers/specs|plans/2026-07-17-aec-live-integration*`) and validated by a solo real-hardware test on a local dev build (speakers, no headphones, YouTube video as the stand-in remote, QuickTime recording the mic as the stand-in far end):

- **New path engaged, not fallback:** log confirmed `audio layout: stereo (single-clock SCK + AEC3) bypass_aec=false` + `synced capture confirmed flowing` (VPIO not used).
- **Echo cancelled / attribution clean:** the video's speech transcribed onto the Prospect channel only; the founder channel carried only the founder — no echo misattribution (the failure the whole effort targeted).
- **Far-end no longer starved:** the QuickTime mic recording stayed at consistent levels through the session start — the ~35 dB collapse seen on internal.6 (VPIO device starvation) is gone.

So on Apple Silicon / macOS 15+, the founder is now echo-cancelled by our own AEC3 without VPIO, fixing both the attribution *and* the conferencing-app mic-starvation, app-agnostically. Shipped as an aarch64-scoped dependency; Intel/older macOS keep the current path; notarized dist build cut as `v0.2.0-internal.8`.

**Before fleet promotion (fast-follows, not blockers to the validated build):** (1) extract + unit-test the deinterleave (even=mic/odd=sys) — highest-risk code, currently trace-verified only; (2) assess/disable the now-redundant forwarder sonora-AEC on the already-cleaned synced mic; (3) mic-liveness independence from system-tap liveness (founder-survives-dead-tap); (4) capture-path telemetry (backend); (5) a real two-party call as the final production confirmation. See the plan's Task 6 + the SDD progress ledger.

## Nudges v2 Phase 2 Track C — detector calibration from dogfood forensics (2026-07-22)

Phase 1's deterministic detectors (phase masks, secured guard, PACE-01, gate caps) shipped precision-first lexicons that the 2026-07-22 four-call dogfood batch measured against reality (`~/Discovery/nudge-labels/analyze-dogfood-20260722.js` + snapshot DB; validation sweep `phase2-trackc-validate.js`). Six calibrations landed on `feat/nudges-v2-phase2`, each anchored to a measured defect:

1. **Demo cues in announcement/offer context are inert** ("before we START THE DEMO" armed the mask at 0:29 and ate 11 valid S-02s; a demo OFFER masked a labeled session's tail). A real demo narrates its own mechanics ("share my screen"), so arming waits for that. Asymmetry: a false arm silences the coach for 4 min; a missed demo costs nothing structural.
2. **Wind-down gains a weak two-cue tier** — two closing cues from DIFFERENT groups ("circle back" + "we'll sync"/"we'll let you know"/"next steps"…) within 90s arm the phase; same-group repeats never confirm. The strong lexicon detected 0/4 real dogfood closings (all closed in the weak register); corpus-wide the distinct-group rule shows zero mid-call arms across ~40 sessions.
3. **BOOKED adds a day/time-agreement pattern** (narrow scheduling-verb phrases + token-boundary day words in one utterance). "Set up a call maybe next Tuesday at five" — the only real booking in the batch — was invisible to the invite/calendar lexicon; loose verbs ("talk"/"meet") and noun uses ("my schedule on Tuesday") are excluded by measurement, not taste.
4. **PACE-01's origin rides the transcript head through Demo segments** — deferral had turned into deferred misfire (the sales fire anchored in the demo monologue it had just deferred through). A lapsed demo now requires a full window of post-demo speech.
5. **Fundraising gets a long-form pacing timer (240s voiced)** instead of the blanket PACE-01 exclusion. A pitch is a monologue by format, but the dogfood ramble ran ~5 unbroken minutes with no deterministic backstop (F-05 fired once at 0:37; the LLM's pacing nudge died at the 150s gate floor). Same PACE-01 id — one pacing family for debounce/telemetry.
6. **Gate demotion targets the HIGH floor, not Normal** — the old target inverted priority: spent-budget criticals waited 75–150s while the guidance model's self-inflated "high" cards cleared at 13–20s (killed F-03a at the fundraising close). Demotion removes queue-jumping, not standing. A separate commit also renders demoted criticals at ambient severity ("suggestion") so interrupt visuals stay as rare as the interrupt budget — the DB row keeps the upstream severity (post-call audit/counts/review read violation semantics), only the live event + OS notification soften. Signed off by Aylon 2026-07-22, including uniform demotion for deterministic PACE-01 fires (scarcity is cross-source by design).

Replay note (the Phase-1 lesson applied): only item 1 is reachable by the Study-4 replay (one labeled session's tail un-masks; both its gold r1s predate the mask window). Items 2/3 provably change nothing in the labeled corpus (validated lexically before spending tokens); items 4/5/6 live in the timer observer/gate, which the replay never drives. Unit tests + live dogfood gate those, watched via the per-session drop counters.

## Nudges v2 Phase 2 Tracks B/D/A — arbitration, converter, typed vocabulary (2026-07-22)

Aylon-approved design notes (`~/Discovery/nudge-labels/phase2-design-notes-trackABD.md`, approval record at top) implemented in order B → D → A on `feat/nudges-v2-phase2`:

**Track B — one item per anchor moment.** The gate's memory now carries each admitted item's transcript anchor + evidence quote; anything landing within 20s of an admitted item's anchor (or quote-overlapping it) is rejected cross-stream, first arrival wins. Anchors, not text: all 6 dogfood duplicate pairs sat at 0.25–0.71 similarity (under the 0.8 threshold) while sharing an anchor. Approved caveat: one dogfood case showed the SECOND duplicate better-phrased, so every same-anchor drop is logged in full + counted (`anchor_nudge`/`anchor_guidance`) — displacement (a critical nudge retracting a just-shown card) gets built only if that data shows first-wins losing value. Guidance parity: cards now verify quotes against the exact prompt window (accurate anchors instead of snapshot-tail — prerequisite for card-side arbitration), share nudge hygiene, and get a Rust offer-time debounce (`debounce_guidance`) — the model re-emitted "book 30 minutes" 3× despite the prompt's recent-cards block, the same prompt-only-enforcement failure as severity.

**Track D — wind-down commitment converter (`coach/convert.rs`).** The T&R booked-debrief nudge productized: Track C's detectors arm a pure state machine; one phrasing call emits a "Lock it in" critical (rule `CONVERT-01`) on the shared nudge channel. Cap 2/session; second fire only as the wind-down last-call after an ignored mid-call ask (≥120s) or a §8.4 re-arm (new soft commitment after a post-fire booking). Already-secured disarms; model-null consumes the arm without spending a fire; fired-count resets on resume (accepted). Scope: curated conversion modes + custom modes with a CommercialAction rule; never General.

**Track A — typed vocabulary + teleprompter contract.** Type = f(rule identity), computed in Rust (`coach/nudge_type.rs`, carried on PrecheckCfg so live and replay type identically); severity is no longer model-authored anywhere (removed from all coach JSON schemas; derived: builtins interrupt only on pacing+commit — a deliberate contraction; custom keeps Phase 1's family map). Labels: builtins + live-generated coaches (id prefix `generated:`) render the five fixed titles; user-authored custom modes keep the author's rule names (A3 refinement — the jargon-mode case). Body = the literal next sentence (≤20 words), prompted AND Rust-enforced (`shape_rejection`, builtin nudges + cards); the server-side compiler prompt states the same contract with an explicit carve-out for informational modes. "They asked you…" ships later as a deterministic dwell detector, never an LLM mapping. Additive `nudges.nudge_type` column + wire slug; UI unchanged (fixed labels + derived severity ride the existing fields; icon/chip polish is follow-up).

## Nudges v2 Pass 2.1 — directive voice, run-based pacing, wind-down revocation, post-call advice (2026-07-23)

Aylon's second scripted dogfood batch (4 rated calls on the Pass-2 build, nudge-by-nudge in-line ratings) drove five clusters on `feat/nudges-v2-phase2`. The headline: most LLM fires rated Helpful-in-the-moment — the failures were consistency (voice, titles, emoji) and two deterministic detectors that never fired.

**Directive voice supersedes the Track A teleprompter contract.** Bodies are no longer first-person scripts to read aloud — one voice everywhere: tight imperative advice to the user, verb-first, one concrete specific, aim 8 words / hard max 14 ("Ask what chlorine problem they face", "Ask them to circle back Friday"). Evidence: the batch mixed three voices and read-aloud failed live (a counterpart mocked a verbatim-read nudge: "What does what look like? We're talking right now"); Aylon's in-line note on a directive fire — "perhaps that is a better approach after all" — plus his explicit overall instruction. Applies to the coach prompts (shared OUTPUT_FORMAT blocks + discovery), the converter, and the shape enforcement (per-surface caps: nudges 18, cards 24, converter 14 with keep-original-on-reject; attention-grabber fillers strip on punctuation only). Guidance cards deliberately KEEP the question voice — they are literal asks; their failure mode was fillers and length, not voice. Replay-gate note: this rephrases every body again, so paired retention stays confounded (Track A precedent); gold-r1 zero-loss + noise-refire are the gates.

**Vocabulary renamed to action verbs, emoji fixed per family.** "Heads up"→"Pause", "Pin it down"→"Get specific", "Lock it in"→"Confirm next steps" ("Let them talk" unchanged); one emoji per family (⚠️/🔎/📅/👂) stamped in Rust — the model-chosen emoji column rendered ONE family four different ways within a day. Guidance cards join the same four-word vocabulary (`card_family`: conversion→Confirm next steps, anticipate→Pause, rest→Get specific; new `guidance_cards.label` column) — untitled cards were read as "broken nudges" in every rated call. Titles render larger than bodies (glance layer first).

**PACE-01 fires on the floor-holding RUN, not voiced density.** The voiced-in-window condition was unfireable on real speech: a 6.5-minute unbroken ramble (counterpart voiced ZERO seconds) peaked at 168s against the 240s threshold, because hesitant monologue runs ~50% voiced while the window ratio demanded 71% — zero PACE fires across the whole dogfood day. New condition: wall-clock since the counterpart's last substantive turn (≥3s AND ≥3 tokens), a 0.4 voiced-activity floor (dead air isn't a monologue), the existing backchannel tolerance; a substantive counterpart turn RESETS the run. Standard 150s / fundraising long-form 300s; compiled timer thresholds now mean wall-clock run (the author's actual intent). Body claims derive from the same run_start as the trigger, bounded by the snapshot's visible horizon on re-fires (an unbounded fallback claimed "17+ min" about a 7-min run).

**Weak wind-down pairs are revocable; two new closing cues.** A prospect brush-off ("we can sync up and circle back and get back to you" — three distinct weak groups in ONE utterance) confirmed a wind-down a quarter into a 15-min call, masked the coach's best fires, and deferred the pacing origin past the entire ramble that followed. A weak-pair confirmation is now revoked once 45 voiced seconds land after it (real closings end in 20–40s; strong cues stay unrevocable). "appreciate your time" joins as a WEAK group (call-opening pleasantry risk rules out strong) and "be in touch" joins the soft-commit cues — the 10:43 fundraising close carried both and armed nothing while the founder stalled waiting for a conversion ask.

**Damage prevention for discovery + sales (`unforced_error`).** The demo mask silenced everything during exactly the moments that most needed an interruption. New shared rule id in both prompts: badmouthing / confidential-legal disclosure / self-incrimination → critical tier, mask-exempt (same author-says-interrupt arm as fundraising's F-04). Honest answers to direct questions are explicitly not unforced errors.

**Suppressed rows never read as "fired".** The nothing-evaporates persistence now also covers loop-level mask drops (NudgeMsg::Suppressed, deduped per moment), and every consumer that treats session nudges as fired coaching filters `suppressed IS NULL`: audit generation (both dispatch paths), exports, practice metrics (restores the frozen pre-persistence semantic). Review-side, the section is now "Post-call advice": inline dashed cards in the transcript gutter at the anchor line + a click-to-scroll index; only cadence/phase reasons render (duplicate-class drops persist for tuning but never display); reasons are never shown; the preference tap is a star.

**Conversion cooldown (gate).** One conversion ask per closing cluster across streams: a conversion-intent guidance card within 90s of an admitted conversion item drops as Similar (commit-tier nudges never blocked; 90s < the converter's 120s re-fire gap). Kills the observed same-intent-different-anchor repeat that same-anchor arbitration structurally can't see.

## Coaching report format v2 — digest-first, and one pinned ask bar (2026-07-24)

Aylon's Slack feedback on the Pass-2 reports: the analysis is right and the directness is right, but "the wall of text isn't really the best way to deliver." Proposed a bulleted structure with quotes. Design + measurements: `docs/superpowers/specs/2026-07-24-coaching-report-format-design.md`; built on `feat/report-format-v2`.

**The wall of text was redundancy, not any single long field.** Measured against real stored audits before designing: `summary` runs 1,853–2,081 chars (7–9 bullets) and restates what `highlights[].commentary` (47–76 words each) already says — the report tells you everything twice, in two registers. Secondary finding: the same field comes back at wildly different lengths per module (`headline` 36–40 words; highlight headlines 3–8 words in custom but 12–19 in flex; next-steps 34–53 words), so one shared UI read as a different report depending on which coach ran. Third: `headline` was ALREADY the big-picture takeaway the new format wanted, in all five modes — it just needed a cap.

So this is a **presentation change plus prompt caps, not new analysis** — deliberately: the diagnosis was that the content is good. No schema change, which means every audit already on disk renders in the new format with no regeneration. A `betterMove` field (extracting the "say this instead" sentence that already exists buried mid-paragraph in commentary — "The fix is one sentence: …") was specced and NOT built; it remains the obvious next increment if the digest proves out.

**One digest, five adapters.** `toDigest()` maps all five audit shapes into big picture / wins / improvements / ask-next-time; `ReportDigest` renders it; each mode's component becomes a body-only "Deeper report" collapsed beneath, keeping every stat. Invariants: the digest owns `headline`, win/miss items and next-questions, so a mode body re-rendering those double-prints (test-asserted); `ReportDigestModel` carries **no score field**, which is structurally what keeps flex rubric-less while sharing the layout; reclassification + the not-a-call notice stay above the fold, since burying them in a collapsed section hides them exactly when a call was misjudged. Mode-specific tightenings the data forced: custom cards only rules that `arose` (a real audit carded five "didn't come up" against three that fired) and accounts for the rest in one line; flex moves `neutral` observations and open loops below (context, not coaching).

**"What you could improve on" and "key coaching moments" merged.** Proposed as two blocks; they're the same event with different verbs. One block, each item carrying critique + quote (+ the replacement line when `betterMove` lands). The freed slot was NOT spent on a "focus for next call" block — that needed a new field, so the next-steps list is ordered by leverage with item ① weighted instead.

**No field renders as a paragraph, anywhere.** `toBullets()` sentence-splits unmarked prose and has deliberately no prose code path, so a legacy audit or a prompt regression can't reintroduce one; all five prompts carry an identical "Length discipline" block. Applied to the Deeper report too — otherwise the wall of text just relocates.

**One ask surface.** `AskBar` (bottom-pinned, collapsible) replaces both the review right rail and the live slide-in; `Sidebar` and `GuidancePanel` are deleted. Ask history needed no backend work — `session_asks` already stored every ask regardless of origin, so pill-fired mid-call asks already sat alongside post-call ones; they were just buried. "During call" / "After call" is derived from `createdAt` vs `endedAt` rather than persisting `origin` (which the command accepts but has never stored). The live pin board folds into the bar (most recent undismissed high-priority card above the input) because the transcript gutter carries every card but scrolls away mid-call. The overlay toggle stayed put: it already lives unconditionally in LiveSession's header, so the panel's copy was redundant, not primary.

## Install identity: one id, repointed at activation (2026-08-04)

Investigating why testers showed as "—" on the metrics dashboard. The dashboard join is `install_allowlist.email ON install_id`, and prod had **74 distinct telemetry install_ids against 63 allowlist installs, with only 37 allowlist installs ever emitting an event**. So the majority of activated testers were unattributable.

**Two ids exist by construction, and that part is fine.** `/v1/activate` mints a fresh `randomUUID()` server-side rather than adopting whatever id the desktop already has, so the activation id (keychain, carries the auth token, owns every backend row) necessarily differs from the pre-activation `settings.privacy.install_id` (a device UUID backfilled at first settings load). The launch-time reconcile added in `74ce748` (2026-05-28, shipped since v0.1.0-beta.30) pins settings to the keychain identity so there is one canonical id everywhere.

**The gap was lifetime, not correctness.** `TelemetryClient` is constructed once in `setup()` and captured `install_id` immutably; the reconcile only converges on the **next launch**. Nugget is a long-lived tray app (autostart, always-on pollers), so that process routinely survives for days — meaning a tester's entire first session, the highest-signal window pre-PMF, reported under an id the backend had never seen. Evidence: `tester-1@example.com` launched 20:06:41 and activated 20:08:11; every later event, including one the *following day*, still carried the stale id with no intervening `app_launched`. `tester-6@example.com`'s stale id logged five sessions with successful `model_call_completed` across three weeks — proving the keychain token read fine and the proxy worked, so this was never a keychain-ACL failure.

`install_id` now sits behind an `RwLock` and `activate_with_code` repoints the live client after the keychain write; the reconcile still covers subsequent launches. Empty ids are ignored so a failed activation can't blank the id and orphan the rest of the session.

**Diagnosing this needs `client_ts`, not `server_ts`.** Events are queued and drained on a 30s timer with retries, so receipt order routinely misrepresents emit order — an `app_launched` that looks like it came *after* activation may have been emitted before it. An early read of this bug drew the wrong conclusion from `server_ts`.

**Backfill.** Six `install_attribution` rows now cover the diverged ids (one tester from 2026-07-23, plus tester-1@example.com, tester-2@example.com, tester-3@example.com, tester-4@example.com, tester-5@example.com), paired by matching each stale id's first event against an activation with no telemetry of its own — all matched within ±6 minutes and uniquely. That table is dashboard-only and grants no proxy access, which is exactly why it stays separate from `install_allowlist`. Roughly a dozen May–June ids with real sessions remain unattributed and were deliberately left alone: their correlation is looser (`[redacted]`/`tester-6@example.com` launched 40 min post-activation, which this mechanism doesn't explain and may be a second never-activated device), and a wrong email on the dashboard is worse than a blank one.

## Pre-call context everywhere it's needed, and cross-call company memory (2026-08-05)

**What shipped.** Four related context features: (1) quick-start pre-call notes — the mode picker (`ModePickerModal`) grew a collapsed "Add context for this call" section (notes + company), so context no longer requires the `/plan` flow; `start_live_session` accepts `call_context`/`company_domain`/`attendee_emails`/`calendar_event_id` and writes them onto the row before `run_live_recording` reads it, so the notes ride the EXISTING summarization pipeline (`coach/context.rs`) unchanged. (2) Notes on upcoming calls — calendar events are ephemeral by design, so per-event notes live in a new `event_prep` table keyed by event id (30-day prune on write); the Upcoming list has an inline editor, and starting from the event (list, reminder toast, or native banner) picks the notes up via `calendar_event_id`. (3) Cross-call company memory — see below. (4) Onboarding "About you" step writing the SAME `settings.founder.what_youre_working_on` field Settings edits (founder context was already injected into coach prompts; onboarding capture was the missing piece).

**Cross-call memory design.** The company key is `sessions.counterpart_domain`: normalized from a user-typed company field, or derived from calendar attendee emails with the founder's own domain (connected Google account) and freemail providers excluded (`coach/crosscall.rs` — a freemail key would link unrelated people). The carried content is each prior call's audit `callSummary` (headline / keyTakeaways / nextSteps) — deliberately the CONTENT block, not the coaching digest: facts about the counterpart transfer between calls, coaching-about-you doesn't. Extraction is shape-agnostic JSON (`extract_prior_call_summary`) because every audit variant emits `callSummary` under the same key, and it's lazy (no new column, no new LLM pass, works retroactively for existing audits). The last 3 matching calls become a `## Previous calls with this company` block appended by `compose_system_prompt` (now 4 optional blocks) — session-stable, so it rides the cached system prefix like founder/session context. The block is built in `run_live_recording` from the session row's domain, so fresh, planned, resumed, and toast-started sessions all get it uniformly; file/practice sessions pass `None`. The prompt instructions bias toward contradiction-spotting, not-re-asking, and prior-commitment follow-up, with an explicit "today's conversation is the source of truth" guard against stale facts.

**Consciously not done:** no YOU-side history injection into `coach/ask.rs` (still the documented mode-agnostic gap); no transcript-based company inference (unreliable, and unavailable at nudge time); no re-summarization of prior calls (callSummary is already the right grain). Telemetry: `pre_call_notes_saved` (source/chars/has_company), `cross_call_context_injected` (prior_calls), `onboarding_founder_context_saved` (chars) — no content, mirrored in the backend Zod schema.

**Follow-up (2026-08-06): freemail counterparts key by person, not provider.** The original rule ("freemail domains never become a key") correctly stopped `gmail.com` from linking strangers, but it also meant repeat calls with the SAME gmail/outlook person never threaded. The fix is a two-tier key in `derive_counterpart_domain`: a real company domain always wins; when none remains, the counterpart's full freemail ADDRESS becomes a person-level key (`jane@gmail.com`). Self-exclusion is tiered the same way — the founder's exact address is always excluded, but their *domain* is only excluded when it's a company domain, so a founder whose connected account is itself gmail doesn't wipe out every gmail counterpart. `normalize_company_key` mirrors the exception for manual entry: a pasted company email collapses to its domain, a pasted freemail address stays whole. Internal-only meetings (all attendees on the founder's domain) still derive nothing. Freemail detection is two-part (`is_freemail`): an exact list (single-domain providers + major ISP mailboxes — comcast.net, t-online.de, orange.fr, qq.com, …) plus leading-label BRAND matching for the majors (gmail/outlook/hotmail/yahoo/live/icloud/aol/proton/gmx/yandex/…), which covers every country variant (outlook.de, hotmail.fr, yahoo.co.jp, live.co.uk) without enumerating TLDs. The failure mode of a provider we still miss is mild — its domain behaves like a company key, which only mislinks if the founder has calls with two different people on that same niche provider; the fix is adding one list entry.

**Follow-up (same day as the main entry): the practice counterpart gets the founder profile too.** The coached practice arm already fed `settings.founder.what_youre_working_on` into its coach layer, but the roleplay counterpart had no idea what the founder was building — every persona rehearsed against a generic stranger. New `persona::founder_background(mode, ctx)` wraps the profile in MODE-DERIVED what-your-character-knows rules (Rust-owned, like the frame and role contract, so no compiled persona can widen them) and `counterpart::persona_system_block` splices it between the meeting frame and the persona prose, both arms. The mode conditioning is the point: a discovery subject is grounded in the founder's domain (industry, vocabulary — a plausible target customer) but explicitly has NOT seen the product and must never reference it — the hoard-specifics/false-positive dynamics collapse if the "customer" starts discussing the founder's solution unprompted. Sales/fundraising characters know the one-liner a buyer/partner would skim before taking the meeting, nothing more; general/custom get the conservative default. Cross-call context stays out of practice deliberately (roleplay isn't a real company thread).

## A saved plan is reachable from every start path, and context merges instead of competing (2026-08-07)

**The gap.** The `/plan` flow's context was fully wired to the coach — prospect/call notes and attachments through the Haiku summarizer into `## Session context`, the agenda into the per-tick `## Questions the founder wants to cover in THIS call` block, the duration into `## Pacing` — but only on ONE start path. `start_recording_from_plan` reuses the planned row, so everything hangs off the session the coach runs against. Every other way to start a call (`start_live_session`, reached from Home's picker, the meeting-detected toast, the calendar reminder toast, and Upcoming's Start) mints a FRESH row and never looks at planned sessions; `listPlannedSessions` was called from `Home.tsx` alone. So the realistic sequence — plan a call in the morning, then start it when the Meet window pops the toast — recorded a call with none of the prep the founder had written for it. The plan sat in Upcoming looking done.

**Attachment mechanism: pick it in the picker.** Planned sessions carry no scheduled time and no calendar link (their `started_at` is a creation timestamp), so nothing can infer WHICH plan belongs to the call that just started. Rather than add an event link + matching heuristic, `ModePickerModal` — already the one picker shared by all four fresh-start surfaces — lists open plans above the mode cards; choosing one routes to `start_recording_from_plan`. The plan's own row is reused, so no context is copied and nothing can drift out of sync with what `run_live_recording` reads. Plans sit above the modes rather than beside them because a plan brings its own mode; it's not a peer choice. `offerSavedPlans={false}` suppresses the list in `LiveSession`'s mode banner, whose picker swaps the coach on an already-running session — a plan can't be adopted mid-call, since its context belongs to a row that isn't the one recording. All five call sites now go through `lib/startSession.ts`'s `startCallFromPicker`, the one place the two backing commands are chosen between, so they can't drift on which context they forward.

**Notes merge; they don't compete.** The two context sources barely overlap — a plan fills `prospect_context`, attachments, agenda, and duration; an event's prep fills `counterpart_domain`; only `call_context` collides. That collision needs no winner: `coach/context.rs` feeds the summarizer LABELLED sections and gets one `## Session context` block back, so both halves can go in. `set_precall_context` (which COALESCEd on the parameter, i.e. overwrote) became `merge_precall_context`, appending incoming notes under a `LATE_NOTES_LABEL` marker and filling `counterpart_domain` only when the row has none — so a plan's own key outranks a calendar-derived guess. `merge_call_context` checks containment before appending because the Upcoming picker PREFILLS its notes field from the same event prep the Rust side falls back to; without that check, starting a plan from an untouched picker wrote the same paragraph twice. Both commands now resolve context through one `attach_precall_context` helper.

**Side effect worth naming:** `start_recording_from_plan` gaining the `company_domain`/`attendee_emails`/`calendar_event_id` args is the only way a plan-started call ever gets a `counterpart_domain`. The Plan page has no company field, so before this, plan-started calls could never key cross-call memory — prior calls with the same company went unseen precisely on the calls the founder had prepared most for.

**Consciously not done:** no `calendar_event_id` on planned sessions (would let a plan auto-attach to its event, but needs a Plan-page event picker + a schema column, and only helps calendar-started calls — the picker list covers all four surfaces today); no telemetry event for "started from a saved plan", which needs a matching backend Zod entry or the whole batch 400s — flagged as a follow-up rather than shipped half-wired.

## Founder website field, an explicit Settings save, and readable export headers (2026-08-07)

**Website field — added, deliberately NOT scraped.** `settings.founder.website` joins name + what-you're-working-on in both the onboarding About-you step and Settings. Its job is identity, not content: `derive_counterpart_domain` excluded the founder's own domain using `self_email`, which comes from the CONNECTED Google account — so a founder who never linked Calendar had no self-exclusion at all, and an internal team meeting keyed cross-call memory to their own company. The site normalizes through the existing `normalize_company_key` (URL/www/path all collapse to the bare domain), and a freemail entry is ignored rather than excluding every freemail counterpart.

**Why not scrape it.** Three reasons, in order of weight. (1) *It would poison the coach.* A marketing site is positioning copy — the exact register a Mom Test coach exists to flag the founder for using. `compose_system_prompt`'s founder block is scoped to recognizing domain expertise, interpreting jargon, and calibrating nudges; feeding it landing-page claims teaches the coach the pitch rather than the person. The 4000-char cap on the prose field exists for attention reasons against a ~2-4K-token base prompt, and a scrape would spend that budget on the least useful text available. (2) *It would frequently return nothing.* We have `reqwest`, not a headless browser, and modern marketing sites are JS-shells — a plain GET yields an empty div often enough that the feature would fail silently and unevenly. (3) *It would put a third-party network call on the recording-start path*, or need a cache layer to avoid that. If we revisit, the shape to build is a one-time "draft from my site" button that fetches, summarizes to a paragraph, and drops it in the textarea **for the founder to edit** — the human filter is what makes it safe, and the stored artifact stays the same plain string the prompt already uses, so `compose_system_prompt` needs no change. Note for whoever picks this up: attached URLs are ALREADY not fetched — `coach/context.rs` passes the URL *string* to Haiku, so "attach a link" is close to decorative today. Fix that first; it's the same capability and it's already promised in the UI.

**Explicit save in Settings.** The founder section autosaves on a 400ms debounce and always has. The button is a UI-affordance decision, not a mechanism one: a form of text inputs with no Save reads as unsaved work regardless of what it actually does, and the founder profile is the highest-stakes text in the app. It writes all three fields at once (so it lands even inside the debounce window), is deliberately not gated on a dirty check (pressing Save on unchanged fields should still confirm), and pairs with a "Changes save automatically" hint so the button reassures without implying the autosave isn't real.

**Export headers.** `render_transcript_md` / `_coaching_md` / `_txt` rendered `- Duration: 397s` and a raw RFC3339 `started_at` with sub-second precision. Both read as machine output in a document someone pastes into a doc or an email. Now `format_call_length` (`6m 37s`, `1h 22m 15s`) and `format_started_at` (local time — the wall clock the user remembers the call happening on), the latter falling back to the raw string on a parse failure because a header is never worth failing an export over.

## Attached links are fetched and extracted for the coach, with claims kept as claims (2026-08-07)

**The gap.** "Attach a link" in the plan flow was close to decorative: `coach/context.rs` pushed the URL *string* into the summarizer's prompt under `## Attached URL`, and nothing ever fetched the page. The model saw a domain name and either ignored it or inferred a company from it. Custom modes, meanwhile, already had the whole capability — `POST /v1/modes/ingest-url` does an SSRF-safe fetch (`safeFetchUrl` + DNS check), HTML extraction, a 32K-char cap, a Haiku summarization, and two-axis rate limiting. So this was reuse, not new machinery.

**One endpoint, two extractions.** The existing prompt asks for "the page's core methodology / framework / argument" — correct for the reference material a custom mode compiles against, wrong for a counterpart's website before a call. `ingestSchema` grew `purpose: 'mode_reference' | 'call_context'`, defaulting to the historical value so an older desktop keeps its shape. `CALL_CONTEXT_PROMPT` is deliberately an *extraction*, not a summary: prose synthesis launders marketing claims into apparent fact, and flagging unevidenced assertions is the live coach's entire job. So `stated_claims` is a quarantined field rendered under a `THEY CLAIM (assertions from their own site, not verified)` label, `named_entities` is the highest-value output (`compose_system_prompt` tells the coach not to flag named entities as vague — it can only honour that for names it was told), and the inference ban is lifted verbatim in spirit from the sales/fundraising session prompts ("never infer from the domain name, the industry, or company size").

**No `watch_for` field, on purpose.** Extraction runs per-URL at attach time against one page in isolation. The session summarizer decides what to watch for later, once it can see the founder's notes and the mode alongside the page. Letting a landing page write its own watch-fors would let marketing copy set the coaching agenda unmoderated.

**Thin pages are kept and labelled, never suppressed (revised same day, from real-site probing).** The first cut treated a low-yield page as a failure. Probing three real sites killed that: `extractHtml` reduced a static marketing site to ~4,000 usable chars, a client-rendered one to **497 chars from 72 KB of HTML** — nearly all navigation — and a heavy mega-menu site to ~15,000. But the 497 chars still contained a company name, a sector, and a product name in beta. Those fragments are precisely what stops the coach flagging a real product name as vague mid-call, so dropping them is strictly worse than keeping them. The risk was never *thin*, it was *invented* — so the guard targets fabrication, not volume. `content_coverage: 'partial'` (model-assessed, with a deterministic `THIN_PAGE_CHARS = 1500` floor that can only ever ADD the label, never suppress a result) prefixes the block with a `COVERAGE: PARTIAL — most of this page could not be read` caveat, which survives the session summarizer's second pass so a two-line extract can't read as a complete picture. `insufficient_content` narrowed correspondingly: it now means genuinely nothing — nav, cookie banner, and legal links only.

**`insufficient_content` makes a truly empty fetch visible.** The backend fetch is a plain GET, so a JS-shell marketing site yields nav text and nothing else — and the failure is silent, which is worse than empty, because the model fills the gap from the domain name. The prompt now returns `insufficient_content: true` for a nav/cookie-wall/empty page and the route returns an empty summary rather than a guess. This does not *fix* JS shells (only routing the fetch through Anthropic's server-side `web_fetch` tool would — evaluated, deferred as a separate change since it touches the backend fetch path); it converts a wrong answer into a detectable one.

**Ingestion is detached, and the fallback is the old behavior.** `attach_url_to_session` creates the row and spawns the fetch, because attachment flushing happens on "Save & start recording" and a 10–20s fetch there would sit between the click and the recording. The summary lands on a new nullable `session_attachments.summary` column. If it hasn't landed when the session starts, `load_session_context` emits the bare URL — with an explicit "page content unavailable — do not infer anything about it" caveat, which the un-caveated original lacked. `build_text_input` was split out of `generate_live_context_summary` purely to make those two branches testable.

**Consciously not done:** the founder's own `settings.founder.website` is still not fetched into any prompt. A founder's marketing site is positioning copy about *the founder*, and the `## Founder context` block is explicitly scoped to not filling gaps about the prospect — the shape that would be safe there is a human-reviewed "draft from my site" button, not a pipe. Attached links are different: the founder chose that link, and it is usually about the counterpart.

## Upcoming-call context: naming, the "To:" misread, and Ask gets the coach's context (2026-08-07)

**Dogfood feedback on the Upcoming list.** Five UI points and one substantive gap, all from one session watching the surface get used.

**"Notes" → "Add call context".** The button, the placeholder, the save CTA, and the picker's section label all said some variant of "notes", which reads as *your* notes — a scratchpad — rather than what it is: material the coach reads before it starts nudging. Renamed throughout, including `ModePickerModal`'s "Context for the coach" → "Call context" so the two surfaces name the same thing identically.

**The company field was being read as a "To:" line, and it earned that.** For a freemail counterpart the cross-call key is the FULL EMAIL ADDRESS (person-level keying, 2026-08-06), and the editor prefilled that derived address into a bare text input sitting directly under a notes textarea. That is a compose form. Nothing was wrong mechanically — the field is a *matching key*, not a recipient — so the fix is presentational: it now renders as a read-only chip reading `Links past calls with [jane@gmail.com] change`, and only becomes an input when clicked. Same placeholder change in the picker.

**Attendees stay omitted.** `UpcomingEvent` carries `attendee_emails` and no display names, so "list the participants" would mean listing raw addresses — recreating the exact misread above, multiplied. The match chip already answers "who does this link to". Revisit only if the calendar payload grows display names.

**Attention cue is amber, not red.** The request was a red exclamation. It's amber (`signal-warn`) deliberately: a missing pre-call note is an opportunity, not a failure, and a red badge on every un-prepped call trains people to ignore the colour that should mean something is broken. `hasContext()` keys on **notes only**, not the company key — the key is usually auto-derived from the invite, so counting it would mark nearly every call "done" and the cue would never appear on the calls that need it. Set state shows a check and "Call context".

**Ask now carries the coach's standing context — the gap flagged as "consciously not done" on 2026-08-05.** `coach/ask.rs` was composing only the transcript, so asking "what did they say about Atlas RF?" hit a model that had never heard of Atlas RF, and asking about a prior call got nothing. All three blocks were already persisted (`settings.founder`, `sessions.live_context_summary`, and the cross-call query off `counterpart_domain`), so `AskContext` is three row reads and no second summarization pass — and it works retroactively on sessions recorded before this existed. Composition goes through the SAME `compose_system_prompt` the coach and guidance prompts use, so block wording can't drift between what the coach knew live and what Ask knows after. It honours `use_call_context_for_coaching` too: turning context off turns it off everywhere. Test-asserted both ways — the three headers appear when context exists, and a context-free session produces a prompt byte-identical to the old one.

## Counterpart derivation is abstain-biased; the founder has more than one identity (2026-08-07)

**The bug, from dogfood.** A real call stored `counterpart_domain = founder.personal@gmail.com` — the founder's OWN personal address, recorded as the person they were meeting. Google Calendar was connected as `jean@nugget.rocks`, so `derive_counterpart_domain` correctly excluded that address and the `nugget.rocks` domain. But the founder's personal address was on the invite, nothing knew it was also them, and it fell through to the freemail person-level key path (2026-08-06). It was then auto-prefilled into the Upcoming editor's key field and saved along with the notes. Cross-call memory was keyed to the founder: any later call with that address on the invite would inherit this call's facts as "previous calls with this company". It also explains the UI complaint filed the same day — the field that "felt like sending a message to them" was showing the founder their own email labelled as the counterpart.

**Two fixes, and the second is the important one.**

**(1) `settings.founder.other_emails`.** A declared list of addresses that are also the founder — a personal account, an old work address. Excluded exactly like the connected account, and their non-freemail domains are excluded too (a second work address on a domain the connected account doesn't share). Auto-detection was rejected: an address appearing on many of the founder's invites could equally be a co-founder or a frequent customer.

**(2) Derivation now abstains rather than guessing, because a WRONG key is worse than NO key.** That asymmetry is the general lesson from this bug and the reason the fix isn't just a longer exclusion list: a wrong key silently threads unrelated calls together and feeds the coach facts about the wrong people, with nothing on screen to say so, while a missing key merely costs prior-call context. `derive_counterpart_domain` now returns `DerivedCounterpart { key, confidence }` with two tiers, matching the abstain-bias already used by the live selector's custom-mode matcher:

- `KeyConfidence::Company` — an external company domain among the attendees. Strong; a domain that is neither freemail nor the founder's own is a real organization. **Auto-persists.**
- `KeyConfidence::Person` — a lone freemail ADDRESS with no company domain to prefer. Weak; that address could be the counterpart, a colleague, or the founder's own second identity. **Never auto-persisted.**

The write path (`attach_precall_context`) filters on `auto_persistable()`, so a weak derivation never reaches `sessions.counterpart_domain` on its own. The read path (`get_company_call_history`) deliberately still returns weak keys — it only looks up history and hands the key back — but flags them with `needsConfirmation`, and the Upcoming editor renders those as **"Is this who you're meeting? [addr] yes / no, that's me / change"** instead of a saved fact. `handleSavePrep` drops an unconfirmed key rather than writing it.

**Migration:** the affected local rows (one session, one `event_prep`) were cleared by hand after a DB backup; notes were preserved. No automated migration ships — the wrong keys are rare, harmless once cleared, and self-correct as soon as the founder confirms or edits the key.

## Practice takes a scenario; Ask takes the agenda (2026-08-07)

**Practice had no per-session context.** Founder context reached both the coach layer and the counterpart persona, but nothing described the *specific* call being rehearsed — so every session was a generic one against an archetype. `start_practice_session` now takes a `scenario` string from a "What are you rehearsing for?" box on the setup screen, and it lands in two places with deliberately different treatment:

- **The counterpart**, via a new `persona::scenario_background` — Rust-owned and mode-derived like `founder_background` and `role_contract`, so no authored persona can widen it. Kept as a SEPARATE block rather than concatenated onto `founder_background` because the two answer different questions and carry different boundaries: one governs what the character may know about the founder's *work*, the other what *situation* the character is in.
- **The coach**, on the coached arm only, as raw `context_for_prompts`. No Haiku summarization pass: setup-box text is already short, the summarizer's PROSPECT/WATCH-FOR shape is aimed at real-call prep, and a summarization round-trip would add latency to practice start for no gain.

It's persisted to `call_context` so the post-call report and Ask can see what was being rehearsed.

**The discovery carve-out is the load-bearing part.** A scenario naturally describes prior contact — "call three, they saw the demo". For Sales and Fundraising that history is legitimate; those role contracts already assume the counterpart took the meeting knowing roughly what's being sold, so the block says prior contact DID happen. For Discovery it is not: a subject who has seen the product stops hoarding specifics and starts evaluating a solution, collapsing the exact dynamic the mode exists to rehearse (the 2026-07-14 dogfood finding). So in Discovery the scenario sets the character's world and circumstances, and the product-blindness rule still wins over anything the scenario says about the founder's solution. Test-asserted per mode, and the setup screen's helper text says so when Discovery is selected — otherwise a founder writes "they saw the demo", gets a naive counterpart, and reads it as a bug.

**Ask gained the agenda**, and a conflict got fixed on the way. `AskContext` now carries the call plan with per-item coverage flags (narrow `get_call_plan`, not the full session load — utterances are already fetched separately), rendered into the USER prompt rather than the cached prefix because coverage changes as items are ticked mid-call. Without it, "what haven't I covered yet?" — the question the plan exists to support — was unanswerable. The block states that the founder's own marks may lag the transcript and the transcript wins.

The conflict: when Ask gained context blocks earlier the same day, its system prompt still said *"Answer ONLY from the transcript"* — an instruction to ignore every block appended below it. Reworded to name them as background, usable for interpretation and coverage questions but never reportable as something said on the call.

## Correcting the abstain over-correction, and deleting the pre-call key field (2026-08-07, same day)

**The abstain gate went too far.** After the self-key bug, weak (lone-freemail) derivations were blocked from persisting and surfaced for confirmation instead. Dogfood pushback: being invited under your own second identity is a genuine edge case, and refusing a key we *can* derive defeats person-level threading — a shipped feature (2026-08-06) whose entire purpose is linking repeat calls with the same freemail counterpart. Optimizing the default around the rare case was the wrong trade; a lone personal address on an invite is usually the person you're meeting.

So both tiers key again. `KeyConfidence` stays, but only as a logged signal so a mis-key is diagnosable — it no longer gates persistence, and `auto_persistable()` / the `needsConfirmation` wire field are gone. The self-identity fix that actually addresses the bug (`SelfIdentity.other_emails`) is untouched and is the right lever: it excludes the founder's declared addresses rather than declining to answer.

**The pre-call key field is deleted.** Two rewordings ("Links past calls with…", then "Your coach will remember your past calls with…") both failed, which was the signal that the words weren't the problem: the field asked the founder to set a matching key *before* anything used it, so when no prior calls existed, setting it produced nothing observable and there was no way to tell whether the answer was right. Every label describing that reads as either mechanical or vague.

Correction now lives where the key has a consequence, and the editor states the link rather than asking about it. Three states: prior calls exist → `Previously with acme.com · not these? change` plus the calls; a key was derived but has pulled in nothing yet → `Linked to acme.com — no earlier calls yet · change`; nothing derived → an opt-in `+ Link to past calls with a company`. The middle state is the one that earns its place: silence there is what let a wrong key sit unnoticed, and `Linked to founder.personal@gmail.com` reads wrong instantly in a way an empty row never would. That is the visible half of "derive aggressively, and show what was decided" — the aggressive derivation is only safe because the decision is stated. The history panel — which already renders only when prior calls exist — carries `Previously with acme.com · not these? change`. With no history there is no row at all, just an opt-in `+ Link to past calls with a company` for presetting deliberately. The key is still derived and stored in every case; it simply stops asking the founder to reason about a mechanism until it has produced something they can judge. This also retires the `no, that's me` affordance, which put a rare failure in front of every user.

**Also from the same feedback:** "Add call context" was promoted from a ghost link to an `outline-accent` button with a real `AlertTriangle` — it was reading as decoration rather than an action.

## Cross-call memory reaches the report; practice defaults to coached; ReplayPanel deleted (2026-08-07)

**The report now gets cross-call memory.** `AuditContext` grew a `cross_call` field, populated by the same `session_counterpart_domain` → `recent_company_calls` → `build_cross_call_context` query `run_live_recording` runs, so the report cannot know less about prior calls than the coach that produced it did. Rendered in both prompt builders — `build_user_prompt_with_labels` (discovery/sales/fundraising/custom) and `build_flex_user_prompt` — with REPORT-shaped instructions rather than the live block's: flag what today contradicts, name an agreed next step that never came up, and don't propose as a next step something already agreed. Practice sessions never key a counterpart, so this is `None` for them by construction.

**Practice defaults to coached.** `practice_default_arm` was a counterbalanced per-install hash from the Pass-2 A/B design, so half of installs saw "uncoached" pre-selected. Coaching is the product; a coin flip showing half of new users the stripped-down version first was the wrong default. Both cards remain on the setup screen and telemetry still records default-vs-choice, so the uncoached arm stays reachable and measurable — only the pre-selection changed.

**`ReplayPanel` deleted.** Its own comment claimed one import in ReviewSession's Transcript tab; nothing imported it. Dead UI that cost explanation every time the context map was read. `replay_session_nudges` and `coach/replay.rs` stay — `nugget-eval` drives them, and that is where replay's value actually is.

## Automatic counterpart association, founder website context, and Practice's Auto-detect removed (2026-08-10)

Three independent changes from one session; full design in `docs/superpowers/specs/2026-08-10-context-and-practice-mode-design.md`.

**Part A: manual counterpart entry is gone, replaced by an off switch.** Both surfaces that let a founder type the `sessions.counterpart_domain` key by hand are removed: the upcoming-call editor's key field (already gone as of 2026-08-07) and `ModePickerModal`'s own "Links past calls with" field, which had survived that earlier cleanup. Neither was doing useful work where the derivation could already run, but the derivation itself is not universal: it needs attendee emails, and today only two start surfaces carry them, the Upcoming list and the calendar reminder toast. Cross-call keying is therefore now a calendar-derived feature, not a call-wide one. A call started from Home, Plan, or the meeting-detected toast, none of which sits behind a calendar invite, keys nothing. That is a deliberate accepted narrowing rather than an oversight; extending it to a surface with no invite to read would need a different mechanism, not a bigger exclusion list.

What was genuinely missing was the opposite control: `company_domain: null` already means "derive it", so there was no way to say "don't key this call at all." That is why removal needed its own column, `event_prep.counterpart_disabled`, instead of reusing a sentinel on `company_domain`. `resolve_counterpart_key` (`commands.rs`) short-circuits on it before derivation ever runs.

The upcoming-call editor's history panel now offers `remove` in place of the old `not these? change`, and a removed association shows `Not linked to past calls` with `undo`. Undo is required, not a nicety: with manual entry gone from every surface, an un-undoable remove would make a mis-click permanently unlinkable, and there is no other way to get the key back. Removal is per calendar event instance, not per recurring series: a weekly standup whose instances carry distinct event ids needs removing on each instance it recurs on, not once for the series.

**Caveat for whoever touches this next.** `get_company_call_history` takes only a domain and attendee emails, no event id, so it structurally cannot consult the prep row and WILL return history for an event whose association has been removed. The `!draftDisabled` guard in `UpcomingCalls.tsx` is the only thing suppressing that, and it only covers the one place that currently calls the command. A second caller needs its own guard, or a version of the command that takes the event id.

**Part B: the founder's own website can now be fetched, reversing the 2026-08-07 "consciously not done" call.** That entry ("Founder website field, an explicit Settings save, and readable export headers," the "Why not scrape it" note around line 1111 and the "Consciously not done" line at 1131) declined to scrape `settings.founder.website`, for three reasons. Two are now answered; the third stands and is simply accepted.

1. *"It would poison the coach,"* answered by editability. The fetch lands in a separate `website_context` field the founder edits in Settings before it is saved, gated by an `include_website_context` toggle. `coach::founder_prompt_context` composes the typed `what_youre_working_on` text with the toggle-gated website extraction into the one string every prompt call site already reads, labelled inline as a DESCRIPTION, no nudge authority, never a directive, never used to fill gaps about the other party, the same permission tier the typed field already carries. The human edit is the whole safety mechanism, not a nicety layered on top of one.
2. *"It would frequently return nothing,"* answered by surfacing the failure instead of hiding it. A JS-shell or cookie-walled page still yields nothing useful, `reqwest` is not a headless browser, but Settings now shows an explicit "Could not read that page" message rather than an empty textarea that reads as a quiet success.
3. *"It would put a third-party network call on the recording-start path"* is accepted as-is. The objection's premise does not apply to how this shipped: the fetch is a manual `Fetch` button in Settings, nowhere near session start.

**Implementation.** A third `founder_context` purpose on the existing `/v1/modes/ingest-url` endpoint (`services/backend/src/routes/modes.ts`), returning short prose rather than `call_context`'s entity structure, because a human edits this text rather than a coach reading it verbatim. Reusing `call_context`'s prompt was rejected: its "THEY CLAIM, not verified" quarantine is built for a counterpart's site and reads as nonsense pointed at your own. `fetch_founder_website_context` (the desktop command) does not write settings itself; the existing explicit Settings save does that, so a fetch that is never saved changes nothing.

**Staleness is surfaced, never auto-resolved.** Two ways the stored text can drift from the site it describes, and only one of them matters. Age alone is a mild suggestion: a redesigned site still describes the same business, so past six months Settings adds a passive "worth re-fetching" hint. A changed URL is treated as more serious, since it usually means a different business, so the stored text is wrong rather than merely dated, and nothing else would catch that: the fetched-at date still reads as recent. `website_context_source`, the URL the fetch actually ran against, is compared against the current `website` field to catch this and shows an explicit mismatch warning. Neither case auto-clears or auto-refetches. Both would destroy the founder's edits, and those edits are the mechanism keeping marketing copy out of the prompt.

**Accepted risk: the Discovery persona now holds a product description it is told to ignore.** By explicit product decision the same composed `founder_context` string also flows into practice personas via `persona::founder_background` (`commands.rs`). The Discovery branch of that function tells the counterpart character it "has NOT seen their product and knows nothing about the founder or their company" beyond what is said out loud in the conversation, and that instruction now has to hold against a background that can contain a product description scraped straight off the founder's own site. The rule was strengthened with a third bullet naming the case directly ("this holds even when the background above describes the product in detail, including anything taken from their website") and pinned by `discovery_stays_product_blind_with_website_content_present` in `practice/persona.rs` (commit `f77d133`), so a later edit cannot quietly drop it. The mitigation is textual, not structural: the model is being asked to hold a carve-out against evidence that argues the other way, which is a harder ask than when the background was only what the founder typed by hand. Watch for a Discovery rehearsal subject that plays too knowledgeable, referencing the product or company by name in a way a real discovery subject never would. If that shows up in dogfood, this is the first place to look.

**Part C: Practice drops Auto-detect.** `live_selector_eligible` hard-refuses `is_practice`, so the live selector Auto-detect depended on provably never spawns for a practice session. The option was never reachable: it advertised a mechanism the session structurally cannot run, and picking it silently handed the founder General mode's observation-only coach instead of live detection. Dropped from both the setup screen's call-type chips and the persona editor's call-type list (`Practice.tsx`). The setup screen's mode row now ends in a "Build your own" chip to `/modes?new=1`; `Modes.tsx` reads that param, opens its existing create editor directly, and clears the param so a later back-navigation does not reopen it.

## An asserted mode owns its report (2026-08-11)

Supersedes the routing half of "Classification-driven report routing" (2026-07-07). That entry made ONE post-call classification pass the authority on a report's frame for every non-custom session. Dogfood showed the cost: a call recorded in Sales mode came back headed *"Classified as coaching or mentoring session · medium confidence"* and rendered against the wrong methodology. The founder had answered "what kind of call is this" in the picker before the call started, and the report overrode that answer using only the transcript.

**The founder's pre-call choice is evidence the classifier does not have.** A mode is picked while looking at the calendar invite, the prior thread, and the person's name. The classifier sees a transcript, which is exactly the artifact least able to distinguish a sales call that never got to selling from a mentoring conversation. When the two disagree the picker is the better source, and overriding it also makes the mode selector feel decorative, which is the worse failure: it teaches founders that choosing carefully does not matter.

**So an asserted mode routes its own report, and classification runs note-only.** Discovery / Sales / Fundraising now behave exactly as custom modes have since Pass 2, via `asserted_curated_kind` in `commands.rs`: run the classification pass, use its ascertained participant names, inject the verdict into the stored audit, then generate that methodology's audit regardless of what it said. The mismatch notice and the "Generate {X} report instead" override are unchanged and still render above the fold, so a genuinely misfiled call is one click from the right report. Auto-detect (`general`) is the only mode left that routes on the verdict, which is the whole reason it exists. Practice already asserted by construction and is untouched.

**Classification was kept rather than skipped, deliberately.** Skipping it for asserted modes would have saved one model call per report, but it also supplies `ctx.participants` (the names that make report prose read naturally) and the honest "we think this was actually X" notice. Both are worth more than the call. `matched_live_mode` telemetry now records whether the classifier would have agreed, which is the measurement that tells us whether this default is right.

**Accepted regression: an asserted mode no longer gets the not-a-call escape.** Record thirty seconds of nothing in Sales mode and you now get a MEDDPICC report on it, where previously the flex frame would have said plainly that this was not a call. The `no_transcript` skip still catches the empty case, and the injected classification still says what it thought, but the rubric renders anyway. This follows from asserting the mode and was accepted rather than special-cased, since a `real_call: false` override would hand routing authority back to the classifier through the side door. If it becomes a real annoyance in dogfood, the narrow fix is to let `real_call: false` at high confidence fall through to flex, not to revisit the default.

## Open sourced under Apache 2.0, paid version dropped (2026-12-31)

We stopped pursuing a paid version and opened the source. No billing code ever shipped, so there was none to remove.

**Why Apache 2.0.** It is permissive like MIT, and it adds an explicit patent grant and leaves the project's name out of the license. The dependency tree is mostly MIT and Apache 2.0. A copyleft license would protect a hosted business, which we no longer have.

**History was rewritten first.** Tester email addresses, names, install id fragments, transcript logs, and committed build output were removed from every commit, so commit hashes from before this date no longer resolve.

**Nothing depends on `nugget.rocks` by default.** The domain may lapse, and a new owner could receive whatever a build sends there. Builds now default to a local backend, the updater has no endpoint, and the beta signup route is gone. Beta builds already installed still point at the old host.

**Encryption at rest was documented but never merged.** Docs and the website said local transcripts were encrypted. They are plain text in SQLite, and the copy now says so.

## 2026-12-31: Local mode needs no activation

Someone running Nugget for themselves had to sign in to an admin page, store a key, issue themselves an invite, and redeem it. That flow protected a shared server's API credits and does nothing for a backend only one computer can reach.

With `NODE_ENV=development` and no `BIND_HOST`, the backend now binds loopback, admits any install, and checks the `Host` header so a web page cannot reach it through DNS rebinding. Setting `BIND_HOST` or running in production restores activation. `ANTHROPIC_API_KEY` can be set in `.env`, next to the Deepgram key.

"Local" means the app, backend, and saved data. Transcription and coaching still call Deepgram and Anthropic. Replacing them with on-device models is not done.

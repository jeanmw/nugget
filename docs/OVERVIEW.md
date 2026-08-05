# Nugget — Project Overview

*Last updated: 2026-05-28 · v0.1.0-beta.27*

## What it is

Nugget is a desktop AI coaching tool for founders. It records both sides
of a call silently (no bot joins the meeting), transcribes in real time
via Deepgram, delivers live coaching nudges through a floating pill
overlay, and generates post-call reports including content summaries,
follow-up email drafts, and methodology audits.

Three built-in coaching modes — Discovery, Sales, and Fundraising — each
with mode-specific live detectors, state tracking, and post-call audit
rubrics. Users can also create their own custom modes: they describe who
they are and what they're trying to achieve, optionally link to
methodologies/blogs/frameworks for context (URLs are fetched and
summarized server-side), and the system compiles that into a structured
rulebook the live coach + guidance + audit run against. Custom modes can
be shared via link (one-way subscribe, live-syncing updates from author
to subscribers). See `docs/CUSTOM_MODES.md` for the full architecture.

Mac + Windows. Local-first data. Pre-PMF, actively dogfooding.

## Founders

- **Aylon Steinhart** — CEO. 3x exited founder, deep research/strategy lead.
- **Jean Weatherwax** — CTO. Engineering generalist, ex-First Round Capital
  engineering lead.

## Stack

- **Frontend:** React 18 + TypeScript (strict) + Tailwind + Framer Motion
- **Desktop backend:** Tauri 2 (Rust)
- **Storage:** SQLite via rusqlite, local-only, field-level AES-GCM
  encryption (master key in OS keychain / Credential Manager)
- **Transcription:** Deepgram Nova-3 streaming WebSocket, multichannel stereo
- **AI models:**
  - Claude Haiku 4.5 — live coach loop, context summarization, email
    drafting, URL ingestion summaries, state extraction
  - Claude Sonnet 4.6 — guidance cards, audit, post-call summary
  - Claude Opus 4.8 — custom mode compiler (server-side)
  - Multi-provider support: Anthropic, OpenAI, Google, DeepSeek
- **Audio capture:**
  - macOS: cpal mic + ScreenCaptureKit system audio via Swift helper
  - Windows: WASAPI eCommunications mic (driver-level AEC) + WASAPI loopback
- **Backend service:** Hono (TypeScript) on Fly.io — LLM proxy, telemetry,
  activation, admin, custom mode storage + compiler + sharing.
  Live at `https://api.nugget.rocks`
- **Marketing site:** Static, Cloudflare Pages at `https://nugget.rocks`

## Repo layout

```
discovery/
├── apps/desktop/
│   ├── src/                     # React frontend
│   │   ├── routes/              # Home, Plan, Sessions, LiveSession, ReviewSession,
│   │   │                        # Audit, Reports, Modes, Settings, Onboarding,
│   │   │                        # PillWindow, Legal
│   │   ├── components/          # ~60 components (UI, session, reports, mode editor,
│   │   │                        # sharing dialogs, gates)
│   │   ├── state/               # Zustand store (sessionStore.ts)
│   │   └── lib/                 # IPC bindings, types, transcript utils, formatting
│   └── src-tauri/
│       ├── src/
│       │   ├── audio/           # macos.rs, windows.rs, file_source.rs, stub.rs
│       │   ├── transcribe/      # Deepgram streaming (Transcriber trait)
│       │   ├── coach/           # Live nudges, guidance cards, ask Q&A, context,
│       │   │   │                # state extraction, replay, custom mode runtime
│       │   │   ├── prompts/     # discovery (inline in loop.rs), sales.rs,
│       │   │   │                # fundraising.rs, custom.rs, shared.rs
│       │   │   ├── providers/   # anthropic.rs, openai.rs, google.rs, deepseek.rs
│       │   │   ├── loop.rs      # Live nudge loop (Haiku, 12s tick, 90s window)
│       │   │   ├── guidance.rs  # Guidance card loop (Sonnet, 15s tick)
│       │   │   ├── state.rs     # Mode-specific call-state tracking (Sales + Fundraising)
│       │   │   ├── custom_mode.rs # CustomMode data model + serde types
│       │   │   ├── replay.rs    # Re-run coach against a past transcript
│       │   │   ├── ask.rs       # User-driven Q&A during calls
│       │   │   └── context.rs   # Pre-call context summarization
│       │   ├── audit/           # Post-call methodology audit
│       │   │   ├── mod.rs       # Discovery audit + shared pipeline
│       │   │   ├── sales.rs     # Sales audit (SPIN/MEDDPICC)
│       │   │   ├── fundraising.rs # Fundraising audit (investor response)
│       │   │   └── custom.rs    # Custom mode audit (per-rule assessment)
│       │   ├── store/           # SQLite, encryption, settings, auth tokens
│       │   │   └── custom_modes.rs # Local write-through cache for custom modes
│       │   ├── telemetry/       # Anonymous metrics client (no content fields)
│       │   ├── meeting_detector/# Zoom/Teams/Meet auto-detection
│       │   ├── backend/         # Backend client (proxy, auth)
│       │   ├── share/           # Workspace sharing (stubbed)
│       │   └── commands.rs      # Tauri IPC commands (~40+ commands)
│       └── tauri.conf.json
├── services/backend/            # Hono backend (Fly.io)
│   ├── src/
│   │   ├── routes/              # activate, proxy, telemetry, admin, auth,
│   │   │                        # health, modes
│   │   ├── services/            # activation, provider keys, surface models,
│   │   │                        # auth, custom_mode
│   │   ├── lib/                 # custom_mode_compiler_prompt, install_auth
│   │   ├── __tests__/           # modes.test.ts, modes_extended.test.ts
│   │   └── migrations/          # 8 SQLite migrations (0001–0008)
│   └── fly.toml
├── scripts/                     # dev-local.mjs, setup-local.mjs
├── site/                        # Static marketing site
└── docs/
    ├── OVERVIEW.md              # This file
    ├── CUSTOM_MODES.md          # User-authored modes — data model, compiler,
    │                            # sharing, audit, replay
    ├── DECISIONS.md             # Full decision log — read before big changes
    ├── DEVELOPMENT.md           # macOS + Windows local setup, permissions, gotchas
    ├── DISTRIBUTION.md          # Signing, notarization, auto-update, release pipeline
    ├── ROADMAP.md               # Parked ideas / future work
    ├── SALES_MODE_IMPLEMENTATION_PLAN.md  # Sales (MEDDPICC) mode design notes
    └── TESTING.md               # Manual + automated test playbook
```

## Coaching modes

### Mode architecture

`SessionMode` is an open-set enum: `Builtin(Discovery | Sales | Fundraising)`
or `Custom(id)`. Wire format is a flat string (`"discovery"` | `"sales"` |
`"fundraising"` | `"custom:<id>"`). Built-in modes have hand-tuned Rust
prompts; custom modes build their prompt at runtime from a user-compiled
rulebook. The UI (nudges, guidance cards, audit report) is mode-agnostic —
all modes flow through the same coach loop, guidance loop, and audit pipeline.

### Discovery (default)

Grounded in *The Mom Test* methodology. Live detectors flag:
- Pitching / leading questions (4 sub-patterns)
- Hypothetical vs. past-evidence anchoring
- Generic activity claims without specifics
- Reported speech vs. first-person pain signals
- Real vs. soft commitments
- Compliment warm noise

No mode-specific state extraction loop — Discovery relies on the coach
prompt alone.

Post-call audit: specificity score, past-evidence score, founder talk
ratio, leading question rate, hypothetical acceptance rate. Highlights,
missed follow-ups, recommended next questions, plan coverage.

### Sales

SPIN framework (Situation → Problem → Implication → Need-payoff) with
MEDDPICC tracking (8 elements). Live detectors:
- Situation overrun (too long on prelims)
- Premature pitch / feature dump
- Budget surface detection
- State-dependent nudges tracking SPIN progression

State extraction loop (90s tick, Haiku): 6 monotonic boolean flags —
`budget_surfaced`, `commitment_captured`, `problem_question_asked`,
`problem_explored`, `pain_confirmed`, `value_articulated`. Once true,
flags stay true for the rest of the call.

Post-call audit: SPIN flow analysis, MEDDPICC coverage matrix,
commitment secured, next step captured, call quality scorecard
(founder talk ratio, question-to-statement ratio, preliminaries share,
leading question rate).

### Fundraising

Investor pitch coaching with 6 live detectors:
- **F-01** Evasion — founder avoids a direct question
- **F-02** Number burial — asked for a number, leads with narrative
- **F-03a/b** Close management — convert compliments to next steps,
  specify follow-up materials
- **F-04** Self-deprecation — unprompted negative disclosure OR
  gratuitous negative editorial within an answer (vocabulary trigger
  list for high-confidence detection)
- **F-05** Monologue — founder talking too long without checking in
- **F-06** Missing next step — meeting closing without concrete follow-up

State extraction loop (90s tick, Haiku): 4 flags, mix of monotonic and
non-monotonic — `number_asked_pending` (non-monotonic),
`next_step_proposed` (monotonic), `compliment_pending_conversion`
(non-monotonic), `meeting_closing` (non-monotonic with temporal guards:
80% of planned duration, no follow-up question, explicit wrap-up
language).

Priority escalation at meeting close: F-04 (active damage prevention) >
F-03a/F-06 (next step capture) > F-03b (materials). Compound-question
guards with 30-second grace period on F-01/F-02.

Post-call audit: investor engagement trajectory, specific questions
asked, concerns raised, disposition read. Includes compound question
handling, indirect answer recognition (with deflection discriminator),
and live coaching cross-reference to prevent overclaiming about missed
nudges.

### Custom modes (user-created)

Any user can create their own coaching mode for any kind of call
(VC pitch, PM user interview, recruiter screen, support escalation,
etc.). Full documentation in `docs/CUSTOM_MODES.md`.

**Authoring flow:**
1. Navigate to `/modes` → "Create new mode"
2. Describe the mode in free-form text (cap 4000 chars): who you are,
   what moves to flag, what "real signal" vs. "warm noise" means
3. Optionally paste up to 5 reference URLs (blogs, methodology pages) —
   each is fetched + summarized server-side via Haiku (SSRF-hardened:
   HTTPS-only, private IP rejection, 2MB body cap)
4. **Compile** — backend calls Claude Opus 4.8 with the server-side
   compiler prompt. Returns a `CompiledMode` JSON with 5-12 structured
   rules, each with a family (from 6 closed-set values), trigger
   description, nudge action (8-word imperative), and examples
5. Edit individual rule cards (name, family, trigger, nudge, examples,
   emoji). Reorder, add, remove. Inline-edit header fields (label,
   persona, one-liner, emoji, accent color)
6. **Save** — persisted to the backend, appears in the mode picker

**Runtime:** Custom mode prompts are assembled at runtime by
`coach::prompts::custom`. The user's compiled rules go in the middle,
wrapped in non-negotiable safety framing added by Rust code: skeptical
stance + counter-interpretation guard + NOT_A_VIOLATION list +
TONE_RULES + OUTPUT_FORMAT. The compiler cannot disable these — the
runtime wrapper is the load-bearing defense against agreeability bias.

**Sharing:** One-way live sync. Author creates a share link
(`/m/<token>`), recipients subscribe by pasting it. Author edits
propagate automatically. Recipients can detach to fork into an
independent editable copy. Share preview endpoint exposes headline
metadata but not full rule bodies. PII sniffer warns before minting.

**Audit:** Custom modes get a dedicated post-call audit
(`audit/custom.rs`) — generic vitals (founder talk ratio, question
count) plus per-rule pass/miss assessments derived from the mode's own
`coach_rules`, not the discovery scorecard.

**Replay:** `ReplayPanel` (experimental, in session review) re-runs the
live coach over a past transcript and shows what *would* have fired.
Useful for iterating on rules without taking a fresh call.
`coach::replay::drive_replay` steps a synthetic clock in COACH_TICK
increments with the same 90s window, Context/New split, debounce, and
evidence anchoring the live loop uses.

**Data model:** `CustomMode` struct in `coach/custom_mode.rs` —
`coach_rules: Vec<MethodologyRule>`, `guidance_focus: Vec<String>`,
`shared_triggers: Vec<SharedTrigger>` (references to hand-tuned
constants resolved by code), `source: ModeSource` (for re-compilation).
`RuleFamily` enum: StopAndRedirect, TestTheSignal, PinToPast, Proactive,
CommercialAction, ReAnchor.

**Backend:** migration `0008_custom_modes.sql`, service in
`custom_mode.service.ts` (CRUD + sharing + subscriber hydration), routes
in `modes.ts` (authenticated under `/v1/modes/*`, unauthenticated
preview at `/preview/:share_token`). Compiler prompt in
`lib/custom_mode_compiler_prompt.ts` (server-side so it iterates without
desktop releases). Rate limits: compile 5/min, ingest-url 10/min,
subscribe 20/day, preview 30/min per IP.

**Desktop storage:** Write-through cache in `custom_modes.json`
(`store/custom_modes.rs`). Backend is source of truth; cache exists for
the session-start fast path (no network RTT blocking recording). Writes
fail hard if backend unreachable — no offline write queue.

## Core user flows

### Plan flow (`/plan`)

Pre-call preparation with sections:

1. **Title**
2. **Context** (collapsible, default expanded):
   - "About the prospect" — who they are, role, company, prior knowledge
   - "Context for this call" — topic, hypothesis, research notes
   - **Shared attachments** — files (PDF, image, text) and URLs, up to 10
3. **Agenda** with **Auto-suggest** — generates 4-6 methodology-aligned
   questions grounded in prospect/call context
4. **Expected duration** (optional)

### Recording flow

Session transitions from `planned` to `active`. Before the first nudge
tick, `maybe_summarize_and_save` runs a single Haiku call to generate a
structured context summary (PROSPECT / CALL CONTEXT / KEY TERMS / WATCH
FOR). During recording:

- **Audio capture** — platform-specific pipeline (macOS or Windows)
- **Live coach loop** — every 12s with Haiku 4.5: 90s rolling transcript
  window + cached system prompt. One nudge or null per tick. 45-second
  per-rule debounce. Nudges appear on the floating pill (always-on-top,
  excluded from screen capture).
- **Guidance loop** — every 15s with Sonnet 4.6 in the side panel.
  0-2 cards per tick (follow-up, might-be-missing, verify).
- **State extraction loop** — every 90s (Sales and Fundraising modes
  only), maintains mode-specific boolean flags the coach reads to
  adjust behavior. Discovery and custom modes do not spawn this loop.
- **AgendaPanel** — editable inline during the call.

Prompt caching achieves >90% cache hit rate on the static system prompt
and context summary.

### Post-call review

After stopping, the page transitions in-place to review layout:

- **Call Summary** — headline + key takeaways + next steps (Sonnet)
- **Mode-specific coaching report** — Discovery (methodology audit),
  Sales (SPIN/MEDDPICC), Fundraising (investor response analysis),
  Custom (per-rule assessment)
- **Email draft** — pick follow-up type, AI-drafts from transcript
- **Agenda** — plan vs. actual coverage
- **Transcript** — full with speaker attribution
- **Nudge History** — all flagged violations with timestamps
- **Replay Panel** (experimental) — re-run coach with any mode against
  the session's transcript to see what would have fired

"View coaching report" navigates to the full audit with a Regenerate
button for re-running the audit.

### Modes management (`/modes`)

- Lists owned + subscribed custom modes with status badges
- Create new mode (editor with description + URL ingestion + compile)
- Edit existing modes (rule card editor with reorder/add/remove)
- Share modes (mint link, copy, send)
- Subscribe from link (paste URL, preview, subscribe)
- Detach subscribed mode (fork into editable copy)
- Read-only reference section showing built-in modes

### Meeting auto-detection

Watches for Zoom, Teams, and Google Meet via process detection + window
title scanning. 15s stability gate, cold-start scan, 15-min dismiss
cooldown. Consent-first: never auto-starts, always requires a click.
Mode picker integrated into the meeting-detected toast. Optional 60s
auto-stop countdown when the meeting app closes (with human override
and recent-speech suppression).

## Architecture highlights

### Audio pipeline

**macOS:** cpal mic + ScreenCaptureKit system audio via Swift helper.
Interleaved L=mic / R=system → Deepgram `multichannel=true`. Falls
back to mic-only + diarization if Screen Recording permission is missing.

**Windows:** AEC mic via `eCommunications` endpoint (driver-level echo
cancellation) + WASAPI loopback on `eRender/eCommunications`. Interleaved
L/R → Deepgram multichannel. Falls back to mono + diarization.

Both produce 16kHz stereo PCM → deterministic channel-based speaker
attribution. Zero-retention header on every Deepgram stream.

**File replay** for testing: MP3/WAV via symphonia at real-time pace,
same Transcriber trait as live.

### Prompt architecture

```
[CACHED PREFIX — stable per session, reused every tick]
  Static SYSTEM_PROMPT (mode-specific methodology rules + detectors)
    Built-in modes: hand-tuned Rust constants
    Custom modes: runtime-assembled from compiled rules + safety wrapper
  Founder context (if set, background-only)
  Session context (pre-call summary with behavioral directives)
[ROLLING — changes per tick, not cached]
  messages: [{ role: "user", content: "<transcript window + recent nudges>" }]
```

For custom modes, the compiler prompt lives server-side
(`custom_mode_compiler_prompt.ts`) so it iterates without desktop
releases. The runtime expansion prompt lives in Rust
(`coach::prompts::custom`) and is the safety boundary.

### Security posture

- **No secrets in React.** All LLM provider keys on the backend,
  accessed via `/v1/proxy/<provider>` with HMAC envelope signing.
- **Local DB encryption:** AES-GCM on sensitive columns, master key
  in OS keychain / Credential Manager.
- **Per-install activation:** auth token in OS keychain, issued by
  `/v1/activate`, sent on every proxy call. Revoking server-side kills
  access without a rebuild.
- **Raw audio not persisted** past transcription.
- **Floating pill** is a separate Tauri window with screen-capture
  exclusion flags (`NSWindowSharingNone` / `WDA_EXCLUDEFROMCAPTURE`).
- **Telemetry:** enum-only events, no transcript/audit/prompt content.
  Opt-in behind disclosure modal.
- **Custom mode sharing:** preview endpoint omits rule bodies and
  description. Author identity never exposed. SSRF-hardened URL
  ingestion (HTTPS-only, private IP rejection, 2MB cap).

### Backend service

Hono on Fly.io (`api.nugget.rocks`). Key capabilities:

- **LLM proxy** — `/v1/proxy/<provider>` with HMAC verification,
  per-install rate limiting (120 token bucket, +2/sec)
- **Activation** — email + invite code → install auth token
- **Custom modes** — `/v1/modes/*` CRUD, compile (Opus 4.8), URL
  ingestion (Haiku), share/subscribe/detach, preview. Per-install
  auth via `requireInstallAuth`
- **Admin panel** — `/admin/*` for provider key management,
  surface-to-model assignments, install management, version floor,
  telemetry metrics
- **Telemetry** — anonymous event aggregation
- **Surface model routing** — centralized control of which model serves
  each surface (live coach, guidance, audit, transcription)

### Storage

**Desktop SQLite tables:** sessions, utterances, nudges, guidance_cards,
session_asks, audits, call_plans, session_attachments.

**Desktop file cache:** `custom_modes.json` — write-through cache of
custom modes for offline reads and session-start fast path.

**Backend SQLite tables:** installs, install_allowlist, telemetry_events,
provider_keys (encrypted), surface_models, install_gates, invites,
backend_errors, custom_modes (with sharing columns + 3 partial indexes).

## Cost profile

Per typical 30-minute call:

- Deepgram Nova-3: ~$0.48
- Anthropic Haiku (live coach + summarization + email, prompt-cached): ~$0.36
- Anthropic Sonnet (guidance + audit + summary): ~$0.80
- **Total: ~$1.65/call**

Custom mode compilation is a one-time cost per compile (Opus 4.8),
not per-call. URL ingestion summaries use Haiku.

Context summarization once at session start (not every tick) keeps costs
flat regardless of attachment size.

## Development

### Local setup

```bash
pnpm setup:local         # One-time: generate local secrets, .env files
pnpm backend:dev         # Terminal 1: Hono service on :8787
pnpm dev:local           # Terminal 2: Tauri app pointed at localhost backend
```

Two operating modes:
- **Mode A (prod):** `NUGGET_PROXY_SECRET="..." pnpm dev` — hits live backend
- **Mode B (recommended):** local stack, no prod secrets cross the machine

### Testing

- `cargo test -p nugget` — Rust unit tests
- `pnpm typecheck` / `pnpm lint` — frontend checks
- Backend tests: `modes.test.ts`, `modes_extended.test.ts`
- Audio file replay via `file_source.rs` for end-to-end dogfooding
- Replay panel for iterating on mode rules against past transcripts
- No evaluation harness; dogfood-driven iteration

### Releasing

Bump version in 3 places (`package.json`, `tauri.conf.json`, `Cargo.toml`),
tag with `git tag v0.X.Y && git push origin v0.X.Y`. GitHub Actions builds,
signs (Apple + Azure Trusted Signing), notarizes, publishes to Cloudflare R2
+ GitHub Release. Then bump backend `min_version` at `/admin/version-ui`.

## Current version: v0.1.0-beta.27

## Recent work (as of 2026-05-28)

### Custom modes (Jean, merged in PR #6)

Full user-authored coaching mode system:
- Mode editor with free-form description + URL ingestion (up to 5 URLs,
  fetched + summarized server-side) + Claude Opus 4.8 compiler
- Rule card editor (name, family, trigger, nudge action, examples, emoji,
  reorder)
- One-way share/subscribe flow with live sync, detach-to-fork, and
  privacy-first preview endpoint
- Custom mode audit (per-rule assessment instead of fixed scorecard)
- Replay panel for re-running the coach against past transcripts
- Safety floor enforced structurally by Rust runtime wrapper (skeptical
  stance, counter-interpretation, NOT_A_VIOLATION, TONE_RULES,
  OUTPUT_FORMAT) — compiler cannot disable these
- Backend: migration 0008, CRUD + sharing service, compiler prompt
  (server-side for iteration without desktop releases), SSRF-hardened
  URL ingestion, rate limits
- Desktop: write-through cache, 12 new Tauri commands, mode-aware
  session start
- Frontend: Modes route, ModeEditor, RuleCardEditor, EmojiPicker,
  ShareModeDialog, SubscribeFromLinkDialog, UrlIngestionList,
  CustomReport, ReplayPanel, ModeBadge, ModeConfirmBanner,
  ModePickerModal (rebuilt)

### Fundraising mode refinements (Aylon, merged via Fundraising branch)

Improvements based on a test fundraising call:
- F-04 expanded to catch self-deprecation embedded within answers
  (vocabulary trigger list for high-confidence detection)
- Priority escalation at meeting close (F-04 > F-03a/F-06 > F-03b)
- Compound-question guard on F-01/F-02 with 30-second grace period
- `meeting_closing` state flag with temporal guards
- Audit: compound question handling, indirect answer recognition with
  deflection discriminator, live coaching cross-reference

### Other changes in this merge

- Ask Nugget panel lifted above app nav, obviously collapsible
- Regenerate button on coaching reports
- GuidanceCard `t_anchor` default fix
- Welcome gate added to onboarding
- Sales/Fundraising report components (SalesReport, FundraisingReport,
  SpinFlowCard, MeddicGrid, CommitmentCard)
- Governing docs refreshed for custom modes + fundraising
- Version bumped to v0.1.0-beta.27

## Known gaps

- Cloud sync / multi-device — backend scaffolded but deferred
- Cross-call learning — shipped for same-company calls (2026-08-05):
  prior audits' callSummary facts, keyed by `sessions.counterpart_domain`
  (calendar-derived or typed), feed a "Previous calls with this company"
  block in the live coach prompts (`coach/crosscall.rs`). Broader
  cross-company synthesis still open
- Calendar integration — Phase 5 (OAuth verification slog)
- In-place auto-update — shipped (beta.47): background download + restart-to-apply via tauri-plugin-updater, browser-redirect kept as fallback
- `coach::ask` is still mode-agnostic (hardcodes "discovery-call
  analyst") — Phase 2 reads active mode's persona into Ask prompt
- Custom mode audit dimensions not user-configurable yet (fixed vitals
  + per-rule assessment; author-defined scorecard dimensions are Phase 2)
- No curated template gallery for custom modes (Phase 2)
- No clickable share-link handler (`nugget://m/<token>` URL scheme
  is Phase 2)
- CRM integration — non-goal for v1
- Mobile — non-goal

## Working principles

1. **One primary action per screen.**
2. **Decouple planning from recording.** Different jobs, different times.
3. **Action surfaces vs. reflection surfaces are different jobs.**
   Review page = action (summary, email). Audit page = reflection
   (methodology performance).
4. **Collapsible > separate routes.** Related context on the same screen
   behind collapse. Stop-recording transitions in place.
5. **Stay scoped.** Each pass is a coherent unit, verified before the
   next begins.
6. **Verify before fix.** Diagnostic prompts are pure inspection.
7. **UI reflects user mental model, not system implementation.**
8. **Bullets and brevity > prose for action surfaces.**
9. **AI-generated text needs explicit anti-AI rules.** Hard rules against
   specific phrases + length caps. Specify, don't gesture.
10. **Structural removal > output constraints.** If you don't want the
    model to leak input A into output B, remove A from the input.

## How to use this document

When starting a new chat or onboarding work:

1. Read this document for the overall picture.
2. For deeper background: `CLAUDE.md` (conventions and gotchas),
   `CUSTOM_MODES.md` (custom mode architecture), `DECISIONS.md`
   (rationale log), `DEVELOPMENT.md` (setup details).
3. Tell the assistant exactly where you are in the work — what just
   shipped, what just broke, what you're trying to do next.
4. The assistant should: push back on premature feature work, recommend
   diagnostic prompts before fix prompts when uncertainty is high,
   maintain scope discipline, treat dogfooding as the most valuable next
   step, default to brevity in AI-generated text, and recognize that
   structural removal of contaminating inputs is the only reliable fix
   for "model leaks A into B" patterns.

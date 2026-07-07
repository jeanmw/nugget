# Nugget — Claude Code project instructions

## What this project is

Desktop app (Tauri + Rust + React) that coaches founders through customer discovery calls using *The Mom Test* methodology. Mac + Windows. Stealth recording, floating-pill live nudges, post-call Methodology Audit, Granola-style sharing with teammates, opt-in Google Calendar pre-meeting reminders + an Upcoming-calls list.

Discovery is the default mode. There are also built-in **Sales** (MEDDPICC), **Fundraising** (investor pitch), and **General** ("Listening" — observation-only, see below) modes, plus **user-authored custom modes** — anyone who takes a specific kind of call can describe the moves they want flagged and the app compiles that into a rulebook the live coach + guidance + audit run against. Each mode has its own prompts and post-call audit; the UI (nudges, guidance cards, audit report) is mode-agnostic. See [`docs/CUSTOM_MODES.md`](docs/CUSTOM_MODES.md).

**General mode is deliberately different from every other mode:** it reports observable facts about the *shape* of a conversation (talk-ratio, unanswered questions, wind-down, open loops) and never advises on content. Its silence list is enforced by structural absence — no guidance pipeline is spawned, no audit exists (sessions emit `session:audit_skipped { reason: "general_mode" }`; BOTH audit dispatch sites are guarded), and its coach prompt contains only two observation rules. The deterministic rules live in Rust (`coach/general.rs`, transcript-time observer), the open-loops tracker in `coach/state.rs` (`GeneralCallState` + a wrap-cue `Notify` fast path). Don't add methodology/content rules to it, don't "upgrade" its factual nudges into advice, and don't route it to any audit — see `docs/DECISIONS.md` (2026-07-07).

Pre-PMF, pre-commercial. Currently in the dogfooding phase.

## Repo layout

```
discovery/
├── apps/desktop/              # Tauri app
│   ├── src/                   # React frontend (TS + Tailwind + Framer Motion)
│   └── src-tauri/             # Rust backend
│       └── src/
│           ├── audio/         # Cross-platform system audio capture
│           ├── transcribe/    # Transcriber trait + Deepgram impl
│           ├── coach/         # Live nudge loop + ModelProvider trait
│           ├── audit/         # Post-call Methodology Audit pipeline
│           ├── store/         # SQLite + field-level encryption
│           ├── telemetry/     # Anonymous metrics-only client → backend
│           └── share/         # Backend client for sharing artifacts
├── services/backend/          # Hono backend (telemetry + admin metrics + provider keys; deploy via docs/BACKEND.md). Live at https://api.nugget.rocks. Admin dashboard at /admin (login at /admin/login): Metrics, Retention (cohort grid), Custom modes, Errors, Live versions, Installs, etc. Metric definitions (esp. Retention's universe / cohorts / exclusions) are documented both in-page ("Definitions" disclosure) and in docs/BACKEND.md → "Retention metrics" — keep all three in sync when changing a metric.
├── site/                      # Static marketing site (single index.html + assets/). Cloudflare Pages, live at https://nugget.rocks. "Request beta access" modal posts to /v1/beta-request on the Hono backend. Public /privacy + /terms are GENERATED from apps/desktop/src/lib/legal.ts via `pnpm legal:generate` (CI-enforced — never hand-edit site/privacy.html or site/terms.html). See docs/DISTRIBUTION.md → "Marketing site".
└── docs/
    ├── BACKEND.md             # Backend env vars, Fly stand-up, admin endpoints, key rotation
    ├── CUSTOM_MODES.md        # User-authored coaching modes — data model, compiler, sharing, audit, replay
    ├── DECISIONS.md           # Full decision log — read this before big changes
    ├── DEVELOPMENT.md         # macOS + Windows local setup, permissions, gotchas
    ├── DISTRIBUTION.md        # Signing, notarization, auto-update, release pipeline
    ├── ROADMAP.md             # Parked ideas / future work
    ├── SALES_MODE_IMPLEMENTATION_PLAN.md  # Sales (MEDDPICC) mode design notes
    └── TESTING.md             # Manual + automated test playbook
```

## Commands

```bash
pnpm dev                 # run Tauri app in dev mode
pnpm build               # build signed desktop binaries
pnpm test                # unit tests (frontend + Rust)
pnpm typecheck           # TS typecheck across workspaces
pnpm lint                # lint across workspaces
pnpm backend:dev         # run backend locally on :8787 (telemetry + admin)
cargo test -p nugget     # Rust-only tests
```

## Conventions

- **Rust:** `anyhow` for app-level errors, `thiserror` for library errors, `tokio` for async, `tracing` for logs. Never `println!` in library code.
- **TypeScript:** strict mode on. No `any`. Framer Motion for animation. Tailwind for styles. Prefer explicit return types on exported functions.
- **Secrets:** never in the React layer. The only desktop-held key is the Deepgram one (transcription WebSocket), in tauri-plugin-store, accessed only from Rust. **All LLM provider keys live on the Hono backend** in the `provider_keys` table, encrypted with `ARTIFACT_ENCRYPTION_KEY` and accessed via `ProviderKeyService.reveal()` — never returned over HTTP. Every LLM call from the desktop routes through `/v1/proxy/<provider>` with `X-Install-Id`; the proxy injects the upstream key. All model/transcription calls originate in the Rust backend, not the webview.
- **Prompts:** live inline as `SYSTEM_PROMPT` constants in the Rust module that owns the surface — `coach/loop.rs` (live violations), `coach/guidance.rs` (guidance cards), `coach/ask.rs` (user-driven Q&A), `audit/mod.rs` (post-call audit). These are the **discovery** (default-mode) prompts. The other built-in modes own parallel prompt + audit modules: `coach/prompts/sales.rs` + `audit/sales.rs`, `coach/prompts/fundraising.rs` + `audit/fundraising.rs`, each exposing `coach_system_prompt()` / `guidance_system_prompt()`. `coach/prompts/general.rs` exposes ONLY `coach_system_prompt()` and has NO audit module — both absences are deliberate and load-bearing (General is observation-only; see "What this project is"). **Custom modes** build their prompt at runtime from the user's compiled rulebook — the coach/guidance prompt is assembled in `coach/prompts/custom.rs` and the audit in `audit/custom.rs`, but the compiler prompt that turns a description into that rulebook lives server-side in `services/backend/src/lib/custom_mode_compiler_prompt.ts` (so it can iterate without a desktop release). Note meaningful changes in the commit message (what rule shifted, why). There's no eval harness today; see `docs/DECISIONS.md` on why the earlier `packages/prompts/` package was removed.
- **Commit messages:** conventional commits (`feat:`, `fix:`, `chore:`, `docs:`). One logical change per commit.
- **Files:** no new `*.md` files outside `docs/` unless the user explicitly asks. No comments that describe WHAT the code does — only non-obvious WHY.

## Things that will burn you

- **Screen-capture invisibility** is implemented via Tauri's `WebviewWindow::set_content_protected(true)` (Tauri v2 + the `macos-private-api` feature), which maps to `NSWindowSharingNone` on macOS and `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` on Windows. `set_capture_protection()` in `commands.rs` is the helper. The compact coaching overlay is protected whenever shown; the main window is protected for the duration of a call (toggled in `open_coaching_overlay` / `close_coaching_overlay`). If you add a new window that shows coaching content, content-protect it before showing. Test by screen-sharing the window and confirming it doesn't appear.
- **Tauri + SQLCipher = code signing pain.** We use field-level AES-GCM instead. Don't add SQLCipher without reading `docs/DECISIONS.md` first.
- **Deepgram privacy is TWO separate controls, both required on every stream.** (1) **Retention** is a HEADER, not a plan upgrade — `dg-retention: none` governs whether Deepgram *stores* request content. (2) **Model Improvement Program (MIP)** is a URL query param — `mip_opt_out=true` governs whether Deepgram *trains* on request content. Retention=none does NOT by itself opt out of training; they're independent knobs (MIP opt-out is the AU-compliance lever). Both are set in one place, `build_listen_url()` + the header in `DeepgramStream::connect` (`transcribe/deepgram.rs`), with a unit-test guard on the URL param — don't drop either. The enforceable backstop (a no-training clause in the Deepgram DPA) is a separate, still-open action item; see `docs/DECISIONS.md` (2026-07-02).
- **Live nudge prompt is ~2–4K tokens.** Prompt caching is NOT optional — without it, live-layer COGS balloons 4–5×. Any provider we add must support prompt caching.
- **Mom Test prompts rely on explicit skepticism framing + evidence requirement + counter-interpretation requirement** to fight LLM agreeability bias. Don't remove these in "simplification" refactors.
- **Raw audio must not persist** past the transcription session. If you add a debug flag to keep it, gate it behind `privacy.persist_raw_audio: true` in settings and make sure it defaults false.
- **The floating pill / compact coaching overlay** must be a separate Tauri window (label `pill`, route `/pill`, `PillWindow.tsx`), not a component inside the main window — only separate windows can be content-protected cleanly. It's the optional **compact coaching mode**: when `ui.coaching_window_mode == "compact"`, a live call floats this tiny always-on-top nudges-only overlay and tucks the main window away; "full" (default) keeps the normal window. The overlay is a *separate window*, so it can't read the main window's React/Zustand state — it consumes the Rust `coach:nudge` / `coach:guidance` events directly and gets its clock from `coaching:overlay_started`. It's **non-dismissible** mid-call (its `CloseRequested` is intercepted in `lib.rs`); we only `hide()`/`show()` it via the `open_coaching_overlay` / `close_coaching_overlay` / `expand_to_full` / `collapse_to_overlay` commands. `LiveSession.tsx` drives that lifecycle. On macOS the pill's NSWindow is converted to a **non-activating NSPanel** at startup (`pill_panel.rs`, via the `tauri-nspanel` git dep) because plain NSWindows of a regular-activation-policy app are never admitted onto another app's fullscreen Space (Chrome JS fullscreen / Google Slides Present) regardless of window level or collection behavior — don't remove the conversion or "simplify" it back to level/collection-behavior tweaks; those were probed and don't work. One side effect: never call `set_focusable()`/`setFocusable()` on the pill — tao reads a class ivar the swizzled panel class doesn't declare, and the call panics at runtime. (The old Zustand `sessionStore` the pill used to read is dead — never populated; don't revive it for cross-window state, use events.)
- **Windows Node version must be 22 LTS.** `better-sqlite3` ships prebuilt binaries for Node LTS versions only. Node 24 has no prebuilt and falls back to compiling from source, which fails if VS 2026 Insiders is installed (node-gyp reports `unknown version "undefined"`). Use nvm-windows and `nvm install 22 && nvm use 22`.
- **Windows audio echo on stereo mode** is solved via the `eCommunications` WASAPI endpoint (AEC). Do not revert to cpal default input for the mic — it has no AEC and causes the founder's voice to appear on the prospect's channel when using laptop speakers.
- **Telemetry events must never carry transcript / audit / nudge / prompt content.** The Rust `Event` enum in `apps/desktop/src-tauri/src/telemetry/events.rs` has no `String` content fields by construction; the backend Zod schema in `services/backend/src/routes/telemetry.ts` is the second line of defense. If you need a new event, keep attrs to numbers, enums, or short snake_case error codes that *we* choose — never raw upstream error messages or anything user-typed. `share_anonymized_metrics` defaults to `true` behind a one-time `metrics_disclosure_acknowledged` modal; flipping the default to opt-in is allowed but flag it in the PR.
- **Default to instrumenting every new user-facing feature.** Pre-PMF, the metrics dashboard is how we learn what's actually used — an untracked feature is invisible to that. When you ship a new user action (a new command, a new flow, a share/export/import path, a mode, an onboarding step), add a telemetry event for it in the same PR unless there's a reason not to, and note the decision either way. Follow the no-content rule above (counts/enums/bools only). The admin dashboard (`services/backend/src/routes/admin.ts`) renders unknown event types as "no data" until they flow, so wiring the event is the only blocker to it showing up. See **When adding a user-facing feature** below for the checklist.
- **`NUGGET_TELEMETRY_URL` is read at compile time** by the Rust telemetry client (`apps/desktop/src-tauri/src/telemetry/mod.rs`) AND by the model-proxy client (`apps/desktop/src-tauri/src/backend/mod.rs`) — they share the same Fly app. When unset, both local dev and distributable builds default to the deployed Fly backend (`https://api.nugget.rocks`) so dogfooding lands in the same stream as released builds and so the proxy works out of the box. Set it to `http://localhost:8787` to test against `pnpm backend:dev`, or `""` (empty string) to disable telemetry — note: an empty URL also disables the model proxy, which means LLM calls will fail. See `docs/BACKEND.md`. Telemetry is suppressed entirely unless the build is an official release (debug builds AND local `tauri build` runs without `NUGGET_PROXY_SECRET` are stubbed). CI release builds that bake the secret are the only ones that emit. So you don't need to set `NUGGET_TELEMETRY_URL=""` for local dev or for QA-ing your own `tauri build` output.
- **`pnpm dev` against prod fails with a misleading "anthropic 401" — it's a signing trap.** Prod's `/v1/proxy/*` enforces an HMAC signature when `NUGGET_PROXY_SECRET` is set on the backend (it is, in production). CI release builds bake the matching secret in at compile time via the same env var; `pnpm dev` does not by default. So a vanilla debug build hitting prod returns `401 Unauthorized: {"error":"invalid_signature"}` on every proxy call, which the desktop surfaces as `anthropic API error 401`. This is not an Anthropic key issue — it's a signing issue at our own proxy. Two fixes: (a) **Mode A** — bake the secret in for this build (`NUGGET_PROXY_SECRET="<value>" pnpm dev`, then `rm -rf apps/desktop/src-tauri/target` if cargo's incremental cache didn't pick it up); (b) **Mode B (recommended)** — full local stack via `pnpm setup:local` (one time) + `pnpm backend:dev` + `pnpm dev:local`. Mode B is the default for new contributors and anyone using AI coding assistants because no prod secrets cross the contributor's machine — see `docs/DEVELOPMENT.md` → "Running the app" for the full security trade-off table, walkthrough, and debugging recipes.
- **macOS Screen Recording permission gates two features:** (1) ScreenCaptureKit system-audio capture (so sessions without permission record mic only), and (2) `kCGWindowName` readability on macOS 15+, which is what the meeting detector relies on for Google Meet detection. `meeting_detector::ensure_os_prerequisites()` calls `CGRequestScreenCaptureAccess` at startup, but the user must fully quit and relaunch after granting for the permission to apply to the running process.
- **Auto-stop on call end is intentionally a *soft* stop, never a hard one.** `meeting_detector::run_meeting_detector` emits `meeting:ended` after the detected meeting app's window has been continuously absent for `END_THRESHOLD = 60s` (deliberately the same value as `ABSENCE_RESET`). `LiveSession.tsx` arms a 60s countdown banner with a "Keep recording" cancel — the user always has at least one minute to override, and a native notification fires on arm so users who alt-tabbed away still see it. The detector itself is the primary anchor: it only emits `meeting:ended` for apps it previously promoted into the `fired` map (i.e., that survived the 15s `STABILITY_WINDOW` and were reported as a real meeting), so `LiveSession.tsx` accepts any `meeting:ended` it receives without anchoring to the specific app whose `meeting:detected` started the session — that earlier `startedWithRef === payload.app` check missed the "user opened a meeting mid-session" / "user closed the meeting right before starting" cases. The remaining false-positive guard is the recent-speech check: if any transcript utterance arrived in the last 30s, the banner is suppressed — Deepgram still emitting means the call is genuinely still happening even if the window flapped. Don't tighten any of these thresholds without understanding why each exists; a wrong auto-stop truncates a real call mid-flight, which is far worse than a session running too long. The 4h max-session watchdog (`spawn_cap_watchdog` in `commands.rs`) is independent and uses the same banner via `session:cap_reached`.
- **Google Calendar reminders are backend-mediated + always-polled.** The OAuth refresh token lives ONLY on the backend, encrypted under a **dedicated** `GOOGLE_TOKEN_ENCRYPTION_KEY` (not `ARTIFACT_ENCRYPTION_KEY` — key separation); the desktop never holds it. Calendar reads go through `/v1/integrations/google/*` and are **never stored** (proxy-through, like transcripts). The desktop poller `calendar::run_calendar_poller` is **always spawned** in `lib.rs setup()` and gates internally on `settings.integrations.google_calendar.enabled` — don't move the gate to the spawn, or enabling the integration mid-session won't arm it without a restart. The OAuth **callback route is unauthenticated** and must stay mounted *before* the install-auth group (Google hits it with no `X-Install-Id`/bearer). `shell:allow-open` is scoped, so opening the consent URL needs `https://accounts.google.com/**` in `capabilities/default.json` (the Upcoming list's "Join" also needs the Meet/Zoom/Teams hosts there). The Google env vars are **all-or-none** (partial config fails boot); console + `fly secrets` setup is in `docs/BACKEND.md` → "Google Calendar OAuth setup". See `docs/DECISIONS.md` (2026-07-02) for why backend-mediated over keychain. The **Upcoming** surface (`UpcomingCalls`/`useUpcomingEvents`, on Calls + Home) reads the same `/events` route (window cap now 24h, `MAX_WINDOW_MINUTES`); events are ephemeral, never stored.
- **The macOS signing identity must never change between releases, or every user gets a one-time keychain prompt.** Release builds read `auth-token` + `db-encryption-key` from the keychain under `com.nugget.app`; macOS grants silent access by the app's *designated requirement* (Developer ID cert + Team ID `9DXUQ2JYV6` + bundle id), not the exact binary. Two things break that and re-prompt every installed user: (1) rotating to a different Developer ID cert / Team ID, (2) shipping an unsigned or ad-hoc-signed build (missing CI signing secret, or a locally-built `pnpm build` artifact). `tauri-action` already prevents the unsigned case reaching R2 — Apple won't notarize an unsigned/ad-hoc binary and notarization failure fails the build job (publish only runs if both build jobs succeed). Keep `APPLE_SIGNING_IDENTITY` / `APPLE_TEAM_ID` pinned to `9DXUQ2JYV6` so the identity never drifts (a *valid-but-wrong* Team ID is a manual-care item — no automated gate). Don't run a local `pnpm build` (release) alongside the installed DMG on your dogfood Mac — its signature differs and it'll fight over the same keychain items; use `pnpm dev` (debug builds keep both secrets on disk). Full write-up in `docs/DISTRIBUTION.md` → "Signing identity stability".
- **In-place auto-update has two hard rules.** (1) **Never change the updater `pubkey`** in `tauri.conf.json` without re-keying CI (`TAURI_SIGNING_PRIVATE_KEY` + `…_PASSWORD`) — installed clients verify every update's minisign signature against the embedded pubkey, so a mismatch makes *all* updates fail verification with no recovery except a manual reinstall. (2) **`latest.json` must be cache-purged on every release** — it's the one mutable object (overwritten each release at the R2 bucket root); the publish job purges it via `CLOUDFLARE_API_TOKEN`/`CLOUDFLARE_ZONE_ID`, and if that step is removed clients keep seeing the prior version from the CDN edge. The updater is delivery; the backend `min_version` floor is still the *force/kill-switch*. The relaunch is gated on `has_active_session` so it never truncates a live call — don't remove that guard. macOS in-place updates keep the `9DXUQ2JYV6` designated requirement, so they do NOT trigger the keychain re-prompt above. Full design in `docs/DISTRIBUTION.md` → "Auto-update infrastructure".

## Audio capture — two modes

Nugget has two audio input modes, both feeding the same `Transcriber` trait:

1. **Live system audio (production)** — captures both sides of any call without joining as a bot.
   - **macOS:** cpal mic + ScreenCaptureKit system audio via a Swift helper (`helpers/audio-capture/`, binary `nugget-audio-capture`). Interleaved as L=mic / R=system → Deepgram `multichannel=true` for deterministic channel-based speaker attribution. Falls back to mic-only + Deepgram diarization if Screen Recording permission is missing, the helper fails to spawn, or the tap delivers no frames. **"Helper started" ≠ "system audio is flowing":** the helper prints `SAMPLE_RATE:` when the tap *starts*, which doesn't prove it carries audio — a tap can go silent (the remote party vanishes from the transcript while the session looks like healthy stereo). Two safeguards, don't drop either: `start_system_audio_into` waits up to 5s for the first real frame before declaring stereo and otherwise fails into mono (so a dead tap shows as `platform_audio_fallback=true`, not a silent-stereo call); and `audio/channel_health.rs` watches per-channel RMS in the forwarder to log it (warn level) and record `sys_channel_silent` in `session_ended` telemetry. The Swift helper logs first-frame latency + mid-session gaps for root-causing. See `docs/DECISIONS.md` (2026-06-25).
   - **Windows:** AEC mic via `IMMDeviceEnumerator → eCapture/eCommunications` (driver-level acoustic echo cancellation, works on headphones and laptop speakers) + WASAPI loopback on `eRender/eCommunications` (the render endpoint Windows is actually routing call audio to — important for Bluetooth/USB comms headsets whose render endpoint differs from the default multimedia output). Interleaved as L=mic (founder) / R=loopback (prospect) → Deepgram `multichannel=true` for deterministic channel-based speaker attribution. Cpal on the default output is kept as a fallback if the eCommunications render endpoint refuses our format request; falls back to mono + diarization if both loopback sources fail.
   - **Windows AEC detail:** The `eCommunications` WASAPI endpoint has Windows-native AEC applied automatically by the audio driver. This eliminates echo from laptop speakers without any application-layer signal processing. Implemented via the `windows` crate (`Win32_Media_Audio`, `Win32_System_Com`).
   - **Windows WASAPI buffer hazard:** `IAudioCaptureClient::GetBuffer` can return `AUDCLNT_BUFFERFLAGS_SILENT` with a null data pointer (seen on some Bluetooth headset stacks). Always check the flag and the pointer before reading, and always call `ReleaseBuffer` even when skipping, or the WASAPI ring stops draining.

2. **Audio file replay (testing)** — loads an MP3/WAV, decodes via symphonia, streams to Deepgram at real-time pace. Implemented in `audio/file_source.rs`.

Both modes produce PCM audio that goes to the same Deepgram streaming WebSocket. The coach loop, transcript rendering, and nudge display are identical regardless of the audio source.

## Security posture

- **Local DB:** AES-GCM on sensitive columns (transcript bodies, nudges, audit text), key in macOS Keychain / Windows Credential Manager via the `keyring` crate.
- **Raw audio:** not persisted after transcription.
- **Backend** stores ONLY explicitly-shared artifacts, never raw transcripts.
- **TLS everywhere.** No insecure HTTP anywhere in the codebase.
- **API keys (Deepgram cache only)** live in tauri-plugin-store (file-based, app data dir), accessed only from the Rust backend, never serialized to the webview. The **AES-GCM DB master key** is split by build profile (`store/crypto.rs`): **release** builds keep it in the OS keychain (`db-encryption-key`, service `com.nugget.app`); **debug** builds keep it on disk in the app-data `dev-secrets/` dir, because macOS keychain ACLs break across debug recompiles (the binary signature changes each build) and re-prompt in a loop — see `docs/DECISIONS.md`. (`store/auth_token.rs` does the same split for the activation token.) LLM provider keys live on the backend (`provider_keys` table) — the desktop never holds them.
- **Per-user activation token** (`auth-token` keyring entry, service `com.nugget.app`). Issued by `/v1/activate` on first launch, sent on every proxy / deepgram-key call as `Authorization: Bearer <token>` (see `apps/desktop/src-tauri/src/store/auth_token.rs`). Stored in the OS keychain rather than tauri-plugin-store so copying the app data folder doesn't carry access — the binary is unusable to anyone the admin hasn't activated. Revoking server-side (`auth_token_revoked_at` in `install_allowlist`) kills access without rebuilding the desktop.

## First-launch onboarding flow

User-facing path on a fresh install (`apps/desktop/src/App.tsx`):

1. **TOS + Privacy gate** (`TosAcceptanceGate`) — version-pinned via `CURRENT_TOS_VERSION` / `CURRENT_PP_VERSION` in `apps/desktop/src/lib/legal.ts`. Bumps to either constant re-prompt every user.
2. **Activation gate** (`ActivationGate`) — email + invite code → `/v1/activate` → `(install_id, auth_token)` written to OS keychain via `apps/desktop/src-tauri/src/store/auth_token.rs`. Token is sent on every proxy / Deepgram-key call.
3. **Onboarding** at `/onboarding` (`apps/desktop/src/routes/Onboarding.tsx`) — auto-route when the `nugget.onboardingSeen` localStorage flag is unset. The `STEPS` array drives the stepper; steps in order (no Welcome slide — the positioning pitch already lives on the first-launch `WelcomeGate`, so onboarding opens on "How it works"):
   - **How it works** — teaches the *live* coaching model. Renders the real `Pill` component (props-driven, theme-accurate — not a screenshot) with a ticking timer + scripted nudge cycle, plus an expanded card showing the full active nudge. Copy tells users to keep Nugget open beside the meeting window.
   - **Ask** — shows you can question the transcript live or after the fact (mirrors the `coach/ask.rs` surface; static mock).
   - **Coaches** — the three built-in modes (Discovery default, Sales, Fundraising) plus a prominent "build your own" custom-mode callout. Discovery copy uses best-practice methodology framing — we deliberately don't say "Mom Test" by name in onboarding.
   - **After the call** — post-call coaching-report scaffold: score + win/miss cards pairing a quote with its coaching note + an "ask next time" list.
   - **Privacy** — "Your call data stays yours": stored only on device (encrypted), processed live but not retained, shared only when you choose. Copy is scoped to match T&C §8 (`lib/legal.ts`) — does NOT claim data never leaves the device.
   - **Grant system permissions** — clicking the button calls `request_onboarding_permissions` (Tauri command in `commands.rs`). Triggers OS prompts for Microphone (via a one-shot `cpal::build_input_stream` that's immediately dropped — never captures a sample), Screen Recording on macOS (`CGRequestScreenCaptureAccess` via `meeting_detector::window_scan_macos::preflight_screen_recording_permission`), and Notifications (`tauri-plugin-notification`'s `request_permission`). Per-permission status pills update live; each permission has a "why do we need this" `InfoTooltip`. A "Skip for now" link lets users move past if a prompt misfires.
   - **Consent script** — disclosure line to read at the top of every call. Finishing this step writes `nugget.onboardingSeen` so subsequent launches skip the flow.
4. **Main app** at `/`.

The pill window (`/pill`) is bypassed before any gate fire because it's a separate Tauri window that only opens *during* an active session.

**Re-running for QA:** clear `nugget.onboardingSeen` in localStorage and reload to re-run the flow; `tccutil reset Microphone com.nugget.app && tccutil reset ScreenCapture com.nugget.app` to force the OS prompts to fire fresh on macOS.

**When changing this flow:** keep the `ONBOARDING_FLAG_KEY` constant exported from `Onboarding.tsx` so the App-level gate check matches. If you reorder slides or add a new permission, also update `request_onboarding_permissions` in `commands.rs` and the `OnboardingPermissionStatus` shape in `lib/ipc.ts`.

## When adding a new model provider

1. Add the upstream URL + auth-header shape to `services/backend/src/routes/proxy.ts` (`UPSTREAMS` map). Add the provider slug to `ALLOWED_PROVIDERS` in `services/backend/src/services/provider_key.service.ts` if it's a new one.
2. Add a `complete_text` (or streaming) function in `apps/desktop/src-tauri/src/coach/providers/<name>.rs` that calls `backend::proxy_url("<provider>")` — do NOT hit the upstream URL directly from the desktop.
3. Verify prompt-caching behavior before wiring it onto a live surface (`live` / `guidance`) — caching is NOT optional for those (COGS balloons 4–5× without it). The proxy forwards the request body verbatim, so any cache_control / cache_id field the upstream supports passes through.
4. Set the provider's API key with `PUT /admin/keys/<provider>`, then assign it to a surface via `/admin/models-ui` or `PUT /admin/models/:surface`.
5. Document the provider in `docs/DECISIONS.md` with a dated entry explaining why it was added and which surface uses it.

## When changing a Mom Test prompt

1. Edit the relevant `SYSTEM_PROMPT` inline in the Rust module that owns the surface (`coach/loop.rs`, `coach/guidance.rs`, `coach/ask.rs`, `audit/mod.rs`). These are the **discovery** prompts — for the Sales/Fundraising modes edit `coach/prompts/{sales,fundraising}.rs` + `audit/{sales,fundraising}.rs`; for the **custom-mode** runtime wrapper edit `coach/prompts/custom.rs` / `audit/custom.rs`, and for the natural-language → rulebook compiler edit `services/backend/src/lib/custom_mode_compiler_prompt.ts` (server-side — see `docs/CUSTOM_MODES.md`)
2. Run the app and dogfood against a real call or an `audio/file_source.rs` replay — there's no eval harness right now. For custom modes you can also re-run the live coach over a past transcript via the experimental `ReplayPanel` in a session review
3. Commit with a message that names which rule shifted and why. If behavior around a Mom Test flag changes meaningfully, mirror the reasoning in `docs/DECISIONS.md`

## When changing the backend

- Migrations live in `services/backend/migrations/` and are applied on boot in numeric order via `runMigrations()`. Add `NNNN_<name>.sql` and don't edit existing files. Timestamps are unix-epoch ms (`INTEGER`), not ISO strings — match the existing convention.
- New routes go in `services/backend/src/routes/` and wire into `app.ts`. Admin-only routes mount under `/admin` and reuse the bearer middleware in `routes/admin.ts` (gated by `ADMIN_TOKEN`).
- Adding a new env var? Add it to the Zod schema in `src/config.ts` (so the server fails fast on misconfig) and to the table in `docs/BACKEND.md`.
- Don't add a route that returns a `provider_keys.value` plaintext. The proxy reads keys via `ProviderKeyService.reveal()` in-process; HTTP exposure of a key value is a security regression.

## When releasing

Read `docs/DISTRIBUTION.md` first; it has the full checklist. The short version:

1. Bump the version in **THREE** places and commit:
   - `apps/desktop/package.json` (`version`)
   - `apps/desktop/src-tauri/tauri.conf.json` (top-level `version` only — Windows is NSIS now, which accepts pre-release suffixes directly, so the old dot-only `bundle.windows.wix.version` workaround is gone)
   - `Cargo.toml` (`workspace.package.version`) — the Rust binary reads `CARGO_PKG_VERSION` at compile time for the `X-Nugget-Version` header, the UpdateBanner's "current build" text, and telemetry's `app_version`. Forgetting this file silently bakes a stale version into every release; that's how every build through beta.16 self-reported as `0.1.0-beta.1`.
   Tag with `git tag v0.X.Y && git push origin v0.X.Y` — the GitHub Actions workflow at `.github/workflows/release.yml` builds, signs, notarizes, and publishes to R2 + a GitHub Release.
2. After the release artifacts are live in R2 (verify with `curl -sI https://releases.nugget.rocks/v<version>/Nugget_<version>_universal.dmg`), the CI publish job has also composed and uploaded `latest.json` (the in-place updater manifest) to the bucket root and purged the CDN — confirm with `curl -s https://releases.nugget.rocks/latest.json` showing the new version. Before bumping the floor, confirm in-place auto-update actually works end-to-end (an installed prior build picks up the new one) — the first updater attempt shipped silently broken, so this is the gate, not an afterthought. Then bump the backend `min_version` to the new tag at `https://api.nugget.rocks/admin/version-ui`. **Do not bump the floor before the release lands** — older clients will be told to update with nothing to update to.
3. New beta tester? They paste their `install_id` from `Settings → About`; you add it at `/admin/installs-ui`. Revoking flips status to `revoked` without losing the audit row.
4. Cross-compile from a Mac: don't. `windows-2022` runner in CI handles it. Just push the tag.

## When changing repo layout or adding a new convention

Update this file in the same PR. `CLAUDE.md` is treated as first-class — any change to repo structure, commands, conventions, or gotchas must be reflected here immediately. A stale `CLAUDE.md` is worse than no `CLAUDE.md`.

## Non-goals (v1)

- Mobile (iOS, Android)
- Roleplay / practice mode
- Sales closing coaching (MEDDIC, BANT)
- Microsoft / Outlook calendar integration (Google Calendar shipped as an opt-in integration 2026-07-02 — see `docs/DECISIONS.md`; local auto-detect for Zoom / Teams / Meet is the always-on companion)
- Team dashboards, cohort analytics, CRM integrations
- Cloud sync of raw transcripts

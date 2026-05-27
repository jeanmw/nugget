# Nugget

> Stealth AI coaching for founder discovery calls, grounded in *The Mom Test*.

Nugget is a Mac + Windows desktop app that helps founders run better customer discovery calls. It records your calls invisibly (no bot in the meeting), gives you subtle live nudges when you're violating *The Mom Test*, and after the call generates a Methodology Audit and a shareable Validation Scorecard.

Think "Granola, but it enforces discovery methodology."

## Status

Pre-PMF, pre-commercial. Dogfooding phase — the core live-session pipeline works end-to-end (mic → Deepgram → transcript → Haiku coaching → nudge popups). See [What's done](#whats-done) and [What remains](#what-remains) below.

## Who this is for

Founders running customer discovery calls who want to avoid the #1 failure mode: mistaking politeness for signal. Also useful for product managers and user researchers.

## Why this exists

38% of AI startups fail because they build products nobody wants. Discovery calls are where founders are *supposed* to learn the truth about the problem, but cognitive overload during live conversations pushes founders toward asking leading questions, accepting compliments, and celebrating hypotheticals. Existing tools (Gong, Fathom, Otter) are built for sales *closing*, not *discovery*, and they require a visible bot in the call — which kills candor.

Nugget combines Granola-style invisible recording with *The Mom Test* framework enforcement: a live coach that fires subtle nudges on catastrophic omissions, plus a post-call audit that scores your call against the methodology and produces a shareable scorecard.

## How it works

1. **Start a session.** Click **Start** in the menu bar icon (macOS) or system tray (Windows). A tiny floating pill appears in the corner — invisible to your screen share, invisible to the other party. Start it before or during any call on Zoom, Meet, Teams, or anything else. *(Global hotkey `Cmd+Shift+M` / `Ctrl+Shift+M` is planned but not yet wired.)*
2. **Nugget listens.** It captures system audio (both sides of the call) locally on your machine. Nothing joins the call.
3. **You get subtle nudges.** A fast coaching model runs on a rolling transcript window every few seconds. When it detects a catastrophic Mom Test violation — e.g. you just accepted a hypothetical as signal — a single emoji + short nudge appears on the pill. Rare by design. No Clippy.
4. **After the call, you get a Methodology Audit.** A stronger model analyzes the full transcript and produces a scorecard: speaker-time %, compliments accepted without probing, hypotheticals accepted, missed concrete next steps, and a Validation Scorecard quantifying what real signal you gathered.
5. **You share it with your team.** One click pushes the scorecard to a workspace your teammates can view.

## Architecture at a glance

- **Desktop:** Tauri 2 (Rust backend + React/TypeScript frontend)
- **Audio capture (macOS):** cpal mic + ScreenCaptureKit system audio (Swift helper under `helpers/audio-capture/`). Stereo L/R → Deepgram `multichannel=true` for channel-based speaker attribution. Falls back to mic-only + diarization if Screen Recording permission is missing.
- **Audio capture (Windows):** AEC mic via Windows `eCommunications` WASAPI endpoint (driver-level echo cancellation, works on headphones and laptop speakers) + cpal WASAPI loopback. Stereo L/R → Deepgram `multichannel=true` for clean channel-based speaker attribution.
- **Audio capture (testing):** Load an MP3/WAV file and stream it through the same pipeline at real-time pace.
- **Transcription:** Deepgram Nova-3 streaming with speaker diarization (zero-retention)
- **Live coach:** Claude Haiku 4.5 (fast, prompt-cached) — flags Mom Test violations every ~12 seconds
- **Post-call audit:** Claude Sonnet 4.6 (strong reasoning) — full Methodology Audit + Validation Scorecard
- **Storage:** local SQLite, AES-GCM encrypted columns
- **Backend (thin):** Hono service for magic-link auth, workspace invites, shared artifacts
- **Pricing (planned):** BYO keys during dogfooding, managed tier at ~$29/mo when commercial

See [`docs/DECISIONS.md`](docs/DECISIONS.md) for the full rationale behind every architectural choice.

## Repo layout

```
discovery/
├── apps/desktop/       # Tauri app (Rust + React)
├── services/backend/   # Hono backend scaffolding (not deployed; see DECISIONS.md)
└── docs/
    ├── DECISIONS.md    # Decision log with full rationale
    ├── DEVELOPMENT.md  # Local setup for macOS and Windows
    ├── DISTRIBUTION.md # Signing, notarization, auto-update, releases
    └── ROADMAP.md      # Parked ideas / future work
```

## Getting started

> For deeper troubleshooting, editor setup, first-run permission dialogs, and platform-specific gotchas, see [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md). The instructions below are the happy path.

### 1. Install prerequisites

#### macOS (13 Ventura or later)

```bash
# Xcode Command Line Tools (needed by Rust and Tauri for linking)
xcode-select --install

# Rust stable
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Node 20+ and pnpm (via Homebrew; if you prefer nvm/fnm, use that instead)
brew install node@20
corepack enable && corepack prepare pnpm@9 --activate
```

macOS **13 or later is required** — earlier versions don't have ScreenCaptureKit, which Nugget uses for system-audio capture.

#### Windows (10 20H2+ or 11)

1. **Visual Studio 2022 Build Tools** — [download here](https://visualstudio.microsoft.com/visual-cpp-build-tools/). During install, check the **"Desktop development with C++"** workload. Required for Rust + Tauri to link on Windows.
2. **WebView2 Runtime** — pre-installed on Windows 10 21H2+ and Windows 11. If you're on an older build, [install it here](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).
3. **Rust, Node, pnpm** — run these in PowerShell or Windows Terminal (not WSL):

   ```powershell
   # Rust stable — download and run rustup-init.exe from https://rustup.rs/
   # Pick the default `stable-msvc` toolchain when prompted.

   # Node 22 LTS via nvm-windows (recommended — see note below)
   winget install CoreyButler.NVMforWindows
   # Then in a NEW terminal:
   nvm install 22
   nvm use 22

   # pnpm via Corepack (ships with Node)
   corepack enable
   corepack prepare pnpm@9 --activate
   ```

> **Node 22 LTS is required on Windows.** `better-sqlite3` ships prebuilt binaries for Node LTS versions only. Node 24 (the current default winget install) forces a C++ compile that fails with VS 2026 Insiders. Use nvm-windows to pin to Node 22.

**Don't use WSL.** Tauri needs to build a native Windows binary; WSL will build a Linux binary and the result won't run on Windows.

Verify your toolchain:

```bash
node -v        # should print v22.x.x
pnpm -v        # should print 9.x
rustc -V       # should print rustc 1.80.0 or later
```

### 2. Clone the repo

```bash
git clone <repo-url> discovery
cd discovery
```

### 3. Install dependencies

```bash
pnpm install
```

This installs both workspace packages (`apps/desktop`, `services/backend`) in one shot. First install takes a few minutes — pnpm is fetching the Tauri CLI and all the Node dependencies. Rust crates are fetched lazily on the first `pnpm dev` or `cargo build`.

> **Windows `better-sqlite3` build failure?** The MSVC Build Tools from step 1 are what compile native Node modules. If install fails here, the "Desktop development with C++" workload wasn't selected — re-run the VS installer, then restart your terminal and try again.

### 4. Configure environment secrets

Two example files document every key the project uses:

- **`services/backend/.env.example`** — read at runtime; copy and fill in.
- **`apps/desktop/.env.example`** — reference card for desktop API keys (Deepgram, Anthropic). Not read at runtime — the desktop app stores these in your OS keychain — but worth reading for the sign-up URLs and cost estimates.

Create the backend env file and generate the two required secrets:

```bash
cp services/backend/.env.example services/backend/.env
```

Then edit `services/backend/.env` and set:

```bash
# macOS / Linux
SESSION_SECRET=$(openssl rand -base64 48)
ARTIFACT_ENCRYPTION_KEY=$(openssl rand -base64 32)
```

```powershell
# Windows PowerShell — run each line, paste the output into .env
node -e "console.log(require('crypto').randomBytes(48).toString('base64'))"  # SESSION_SECRET
node -e "console.log(require('crypto').randomBytes(32).toString('base64'))"  # ARTIFACT_ENCRYPTION_KEY
```

`RESEND_API_KEY` is **optional in dev** — if you leave it blank, the backend prints magic-link URLs to the terminal instead of emailing them. Plenty for local iteration.

### 5. Get the API keys you'll need

Two cloud services power the real product. The desktop app will prompt you for these on first run (they're stored in your OS keychain, never in a file):

| Service | What it does | Sign up | Cost at typical use |
|---|---|---|---|
| **Deepgram** | Real-time streaming transcription + speaker diarization | [deepgram.com](https://deepgram.com/) — free tier ships $200 credit (~46,000 min) | ~$5/mo |
| **Anthropic** | Live Haiku nudges + post-call Sonnet audit | [console.anthropic.com](https://console.anthropic.com/) — no free tier, pay-as-you-go | ~$5/mo |

You can boot the app without them — it'll show a "keys missing" state and let you add them from Settings later. Full rationale for both picks is in [`docs/DECISIONS.md`](docs/DECISIONS.md).

### 6. Run the app

There are three ways to run Nugget. **Read this table first** and pick the row that matches you — picking the wrong mode is the single biggest source of confusion for first-time contributors.

| Who you are | Use | Why |
|---|---|---|
| **End user** — just want to use the app | Download a signed release from https://releases.nugget.rocks | No build, no setup, signed + notarized. |
| **Contributor who already holds the prod `NUGGET_PROXY_SECRET`** (i.e. infra owner) | **Mode A** — debug build pointed at prod | One terminal, no local backend. Shares prod's Anthropic / Deepgram keys + surface mappings. Iterate fast against real data. |
| **Anyone else** — new contributor, non-technical friend, person using Claude Code, security-conscious dev | **Mode B** — full local stack | No prod secrets cross your machine. You bring your own Anthropic + Deepgram keys; local-only ADMIN_TOKEN is scoped to `localhost:8787` and harmless if it leaks. |

> 🔒 **Why Mode B is the default recommendation.** Mode A requires sharing the prod signing secret with anyone running it. If that secret leaks (transcripts, screenshots, accidental commits, AI coding assistants), anyone can sign requests against prod and burn your Anthropic / Deepgram budget. Mode B contains all secrets to the contributor's own machine + accounts.

#### Mode A — desktop only, pointed at prod

```bash
NUGGET_PROXY_SECRET="<the value from your secret store>" pnpm dev
```

`NUGGET_TELEMETRY_URL` is unset → telemetry + the model proxy default to `https://api.nugget.rocks`. You'll need a prod activation code (generate at `https://api.nugget.rocks/admin/invites-ui`).

⚠️ Without `NUGGET_PROXY_SECRET`, every proxy call to prod returns `401 invalid_signature` (misleadingly surfaces as "anthropic API error 401"). The secret is read at compile time — if you change its value later, `rm -rf apps/desktop/src-tauri/target` to force a fresh build.

#### Mode B — full local stack (recommended for everyone else)

One-time setup (auto-generates local secrets, writes `.env` files):

```bash
pnpm setup:local
```

Then two terminals from the repo root:

```bash
pnpm backend:dev     # terminal 1
pnpm dev:local       # terminal 2
```

`pnpm dev:local` auto-loads `apps/desktop/.env.local` (gitignored) so `NUGGET_TELEMETRY_URL=http://localhost:8787` is in scope at compile time.

Before your first run, you also need to seed the local backend's admin DB once — the `pnpm setup:local` output prints the four URLs to visit (admin login → add Anthropic key → map surfaces → generate invite code). Full walkthrough in [`docs/DEVELOPMENT.md` → Running the app](docs/DEVELOPMENT.md#running-the-app).

First launch is slow either way — Rust compiles ~200 crates. Subsequent launches are seconds.

### 7. First-run experience

On a fresh install the user steps through four gates in order before the main app surfaces:

1. **Terms of Service + Privacy** — version-pinned consent (`CURRENT_TOS_VERSION` / `CURRENT_PP_VERSION` in `apps/desktop/src/lib/legal.ts`). Blocks all routes until accepted.
2. **Activation** — user enters email + invite/activation code; `/v1/activate` on the Hono backend returns `(install_id, auth_token)` which land in the OS keychain. Every subsequent LLM proxy / Deepgram-key call carries `Authorization: Bearer <token>`.
3. **Onboarding** at `/onboarding` (auto-route when `nugget.onboardingSeen` localStorage flag is unset). Four slides:
   1. **Welcome** — intro video served from `https://nug-assets.nugget.rocks/new-nugget-intro-video.mp4` (Cloudflare R2 + custom domain). Continue locks until the video ends; if the video fails to load (`onError`) the lock drops so the user isn't trapped. Falls back to a neutral placeholder if the asset is unreachable.
   2. **How it works** — Two-card overview of Discovery mode (default; best-practice methodology) and Sales mode (optional; one-line MEDDPICC gloss — the full 8-element breakdown lives in the product, not here).
   3. **Grant system permissions** — calls `request_onboarding_permissions` (Tauri command). Triggers the OS prompts for Microphone, Screen Recording (macOS only), and Notifications in one focused step. Per-permission status pills update live (`Requesting…` → `Granted` / `Check the prompt` / `Denied`). A `Skip for now` escape lets users move past if a prompt misfires; they can grant later in System Settings.
   4. **Consent script** — the recording-disclosure line to read at the top of every call. Finishing this step sets the `nugget.onboardingSeen` flag so subsequent launches skip the flow (manual entry via `/onboarding` still works).
4. **Main app** at `/`.

There's nothing for the user to configure manually. LLM provider keys live on the backend (`provider_keys` table, encrypted with `ARTIFACT_ENCRYPTION_KEY`); the desktop never holds them.

**Testing as a brand-new user (full reset, macOS):**

Each gate is backed by different state — knowing which lives where matters for partial vs. full resets:

| Gate | Backed by | Where (debug) | Where (release) |
|---|---|---|---|
| TOS / Privacy | `settings.json` → `legal.*` | `~/Library/Application Support/com.nugget.app/settings.json` | same |
| Activation (invite code) | auth token | `~/Library/Application Support/com.nugget.app/dev-secrets/auth-token` | macOS Keychain (`service = com.nugget.app`, `account = auth-token`) |
| Onboarding slides | `localStorage` | webview storage under `~/Library/WebKit/com.nugget.app/` | same |
| OS permissions (mic, screen recording, notifications) | macOS TCC | system-wide, keyed by bundle ID | same |
| DB encryption (transcripts, nudges, audit) | AES-GCM key | `dev-secrets/db-master-key` | macOS Keychain (`account = db-encryption-key`) |

To simulate a fresh install end-to-end:

```bash
# 1. Quit Nugget completely (Cmd+Q). If you skip this, the webview
#    rewrites localStorage on next quit and undoes step 2.

# 2. Wipe ALL app-companion state — settings.json, dev-secrets, the
#    SQLite DB, and webview localStorage. This is what makes the next
#    launch indistinguishable from a brand-new user's first launch.
rm -rf "$HOME/Library/Application Support/com.nugget.app"
rm -rf "$HOME/Library/Caches/com.nugget.app"
rm -rf "$HOME/Library/WebKit/com.nugget.app"

# 3. Release / signed builds ONLY — also clear Keychain entries.
#    (Debug builds keep auth token + AES master key under dev-secrets/
#    which step 2 already wiped, so this is a no-op there.)
security delete-generic-password -s com.nugget.app -a auth-token       2>/dev/null
security delete-generic-password -s com.nugget.app -a db-encryption-key 2>/dev/null

# 4. Reset macOS permission prompts so they re-fire.
tccutil reset Microphone    com.nugget.app
tccutil reset ScreenCapture com.nugget.app
# Notifications: tccutil refuses on recent macOS. Open
# System Settings → Notifications → Nugget → remove it manually if
# you want that prompt to re-fire too.

# 5. Relaunch (pnpm dev, or open the installed .app). You should land
#    on the TOS modal → Activation gate → 4 onboarding slides, with
#    OS prompts firing on the Permissions slide.
```

**Windows equivalent** (PowerShell, paste line-by-line):

```powershell
# 1. Quit Nugget completely.
# 2. Wipe app-companion state.
Remove-Item -Recurse -Force "$env:APPDATA\com.nugget.app"
Remove-Item -Recurse -Force "$env:LOCALAPPDATA\com.nugget.app"
# 3. Release builds: Credential Manager — repeat per stored target.
cmdkey /delete:com.nugget.app
# 4. Microphone: Settings → Privacy → Microphone, toggle Nugget off then on.
#    There is no tccutil equivalent on Windows.
# 5. Relaunch.
```

**Keep the local DB — debug builds** (re-walk all four gates without losing call history; auth token + AES key live under `dev-secrets/`):

_macOS_ — replace step 2's `rm -rf` of `Application Support/com.nugget.app` with surgical removals that leave `nugget.db*` and `dev-secrets/db-master-key` (the AES-GCM key for encrypted columns) alone. Skip step 3 entirely — debug builds don't use the Keychain.

```bash
rm -f  "$HOME/Library/Application Support/com.nugget.app/settings.json"
rm -f  "$HOME/Library/Application Support/com.nugget.app/dev-secrets/auth-token"
rm -rf "$HOME/Library/Caches/com.nugget.app"
rm -rf "$HOME/Library/WebKit/com.nugget.app"
```

Steps 1, 4, 5 unchanged.

_Windows_ — replace step 2's `Remove-Item` of `%APPDATA%\com.nugget.app` with the same surgical pattern. Leaves `nugget.db*` and `dev-secrets\db-master-key` alone. Skip step 3 — debug builds don't use Credential Manager.

```powershell
Remove-Item -Force        "$env:APPDATA\com.nugget.app\settings.json"                  -ErrorAction SilentlyContinue
Remove-Item -Force        "$env:APPDATA\com.nugget.app\dev-secrets\auth-token"         -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force "$env:LOCALAPPDATA\com.nugget.app"                         -ErrorAction SilentlyContinue
```

Steps 1 (quit), 4 (Mic toggle via Settings → Privacy → Microphone), and 5 (relaunch) unchanged.

**Keep the local DB — installed / distributed (signed release) builds** (no `dev-secrets/` to touch; auth token + AES key live in the OS keychain). The DB stays decryptable because we leave the `db-encryption-key` entry alone.

_macOS_:

```bash
# 1. Quit Nugget completely (Cmd+Q).

# 2. Wipe TOS + install_id mirror.
rm -f "$HOME/Library/Application Support/com.nugget.app/settings.json"

# 3. Wipe webview localStorage (onboarding flag, TOS cache).
rm -rf "$HOME/Library/Caches/com.nugget.app"
rm -rf "$HOME/Library/WebKit/com.nugget.app"

# 4. Clear ONLY the activation token from Keychain.
#    Do NOT delete db-encryption-key — that's the AES key for the DB.
security delete-generic-password -s com.nugget.app -a auth-token 2>/dev/null

# 5. Reset OS permission prompts so they re-fire fresh.
tccutil reset Microphone    com.nugget.app
tccutil reset ScreenCapture com.nugget.app
# Notifications: tccutil refuses on recent macOS. To re-fire that prompt,
# remove Nugget from System Settings → Notifications manually.

# 6. Relaunch the .app. TOS → Activation → 4 onboarding slides; call history intact.
```

_Windows_:

```powershell
# 1. Quit Nugget completely.

# 2. Wipe TOS + install_id mirror.
Remove-Item -Force "$env:APPDATA\com.nugget.app\settings.json" -ErrorAction SilentlyContinue

# 3. Wipe webview (WebView2) localStorage.
Remove-Item -Recurse -Force "$env:LOCALAPPDATA\com.nugget.app" -ErrorAction SilentlyContinue

# 4. Clear ONLY the activation token from Credential Manager.
#    Do NOT delete any db-encryption-key entry.
cmdkey /list | Select-String "nugget"   # find target name
cmdkey /delete:<target-name-from-list>

# 5. Reset microphone permission via Settings → Privacy & Security → Microphone:
#    find Nugget, toggle it off then back on. No tccutil equivalent on Windows.
#    Notifications: Settings → System → Notifications → Nugget, remove the entry
#    if you want that prompt to re-fire.

# 6. Relaunch the app. TOS → Activation → 4 onboarding slides; call history intact.
```

**Quick variants** when you don't need a full wipe:

| Goal | Minimum reset |
|---|---|
| Replay onboarding slides | `localStorage.removeItem("nugget.onboardingSeen")` in DevTools, then reload |
| Re-fire activation gate (keep DB) | Step 1 + delete `dev-secrets/auth-token` (debug) or the Keychain `auth-token` entry (release) |
| Re-fire TOS gate | Step 1 + null `legal.tos_accepted_version` and `legal.pp_accepted_version` in `settings.json` |
| Re-fire OS permission prompts | Step 1 + the `tccutil` lines |

Full details on the permission dance, common gotchas, and what to do when things break are in [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md).

## Distribution

See [`docs/DISTRIBUTION.md`](docs/DISTRIBUTION.md) for the full signing + notarization + auto-update plan for macOS and Windows, release pipeline, and rollout phases. Short version: signed/notarized DMG and MSI hosted on our own CDN, Tauri updater plugin with a minisign-signed manifest, GitHub Actions for CI, phased rollout from dogfood → private beta → public beta → GA.

## What's done

The core loop works end-to-end on both macOS and Windows:

- **Repo scaffold** — Tauri 2 monorepo (Rust + React + TypeScript + Tailwind), thin Hono backend scaffolding (not deployed; sharing is local-only). CLAUDE.md, README.md, full decision log, dev/distribution/testing docs, roadmap.
- **Desktop app runs on macOS and Windows** — `pnpm dev` boots the Tauri app with dark/light theme, settings, API key management (tauri-plugin-store), and custom UI.
- **Stereo audio capture on both platforms** — mic (founder) + system output (prospect) captured simultaneously and interleaved L/R into Deepgram with `multichannel=true` for deterministic per-channel speaker attribution. macOS uses a ScreenCaptureKit Swift helper for system audio + cpal mic; Windows uses WASAPI loopback + cpal mic with the `eCommunications` AEC endpoint. Falls back to mono + diarization if either source fails.
- **Real-time transcription** — Deepgram Nova-3 streaming WebSocket, zero-retention header. Finalized utterances appear in the session view; interim results fade in as live preview. Heuristic echo dedup on Windows stereo drops mic-echo copies of the prospect's voice when speakers are used.
- **Live coaching nudges** — Claude Haiku 4.5 runs every 12s on a 90s rolling transcript, with ephemeral prompt caching on the system block. Flags Mom Test violations (pitching, hypotheticals, leading questions, compliment traps) AND suggests proactive follow-ups. 45-second per-rule debounce. Nudges carry a `t_anchor` that pins the highlight to the right transcript line even when model latency delays arrival.
- **Guidance side-panel** — parallel Sonnet 4.6 pass every 15s produces verbatim "ask this next" question cards (follow-up / might-be-missing / verify). Up to 2 per tick, persisted, dismissable, visible in review mode.
- **Ask a question** — user-driven Q&A chat at the bottom of the guidance panel. Picks provider (Anthropic / Google / OpenAI) per-query, grounded against the full session transcript with [mm:ss] citations. Works during a live call and post-call in review.
- **Post-call Methodology Audit** — Sonnet 4.6 (user-configurable) on the full transcript after a session ends. Headline, narrative summary, 5-dimension scorecard, win/miss highlights, missed follow-ups, recommended next questions.
- **Session persistence (SQLite)** — sessions, utterances, nudges, guidance cards, Q&A, audits in local SQLite (field-level encryption planned). Survive app restarts.
- **Session archive** — Home shows the 5 most recent; dedicated `/sessions` route with full-text title search, seven sort modes, and per-row delete.
- **Session review** — transcript with speaker labels + auto-scroll, merged consecutive-same-speaker bubbles, highlighted nudged lines, click-a-nudge-to-scroll-to-line, editable title, exports, the ask panel.
- **Export** — save to disk (transcript `.md` / `.txt`, audit `.md` / `.pdf`, combined `.md`) or copy to clipboard, from both the Audit page and Session review.
- **Meeting auto-detect** — on app launch + every 3s, watches for Zoom / Microsoft Teams (process match) and Google Meet (browser-tab window title). When one is detected for ≥15s (or immediately on cold start), a toast + native OS notification offers to start a session in one click. Meeting title is captured and becomes the session name ("Q2 Planning · Apr 20, 2026 · 2:32 PM").
- **Per-layer model settings** — live coach / guidance / audit each configurable in Settings; persisted to `settings.json` in the Tauri app-data dir.
- **Mom Test prompts** — live coach, guidance, user Q&A, and post-call audit each carry a tuned system prompt inline in the Rust module that owns them.
- **Docs** — DEVELOPMENT.md (Mac + Windows setup), DISTRIBUTION.md (signing, notarization, auto-update, release pipeline), TESTING.md (three testing levels), ROADMAP.md (parked ideas / future work), DECISIONS.md (full rationale for every architectural choice).

## What remains

### High priority (needed before private beta)

- [ ] **Global hotkey** — `Cmd+Shift+M` / `Ctrl+Shift+M` to start/stop sessions without switching to the app. Plugin is registered, just needs binding. ~30 min.
- [ ] **Floating pill window** — the pill window is defined in `tauri.conf.json` but not shown during sessions. Should display the current nudge in a small always-on-top overlay with screen-capture-exclusion flags (`NSWindowSharingNone` / `WDA_EXCLUDEFROMCAPTURE`).
- [x] **Onboarding flow** — `/onboarding` is wired as a first-run experience: auto-route after activation, four slides (welcome video, methodology overview, OS permission prompts triggered in one step via `request_onboarding_permissions`, consent script), gated by `nugget.onboardingSeen` localStorage flag.

### Medium priority (polish)

- [ ] **Audio-focus confirmation for meeting detection** — check whether the detected meeting app is actually holding the mic (CoreAudio `DeviceIsRunningSomewhere` / WASAPI `IAudioSessionEnumerator`) to cut Teams-is-open-but-chatting false positives. See `docs/ROADMAP.md` Phase 2.
- [ ] **Emoji-only nudge mode** — Settings toggle to show just the emoji (no text) for minimal distraction during calls.

### Lower priority (before commercial launch)

- [ ] **Cloud share** — scaffolding exists in `services/backend/` but isn't wired. See `docs/DECISIONS.md` — deliberately deferred until PMF signal. Requires magic-link auth, deep-link scheme, Fly deploy.
- [ ] **Google Calendar integration** — proactive "you have a call in 1 minute" prompt. Requires OAuth verification (4–8 week slog). See `docs/ROADMAP.md` Phase 5.
- [ ] **Managed API key tier** — backend proxies Deepgram + Anthropic calls with usage metering. Stripe billing integration.
- [ ] **Code signing + notarization** — Apple Developer cert + Windows code-signing cert. See `docs/DISTRIBUTION.md`.
- [ ] **Auto-update** — Tauri updater plugin with minisign-signed manifest on CDN.
- [ ] **CI/CD** — GitHub Actions for typecheck, test, and release builds on both platforms.
- [ ] **Local whisper.cpp mode** — privacy-first offline transcription option. `Transcriber` trait is ready; just needs the impl.

## Contributing

- Conventional Commits (`feat:`, `fix:`, `chore:`, `docs:`)
- `pnpm lint && pnpm typecheck && pnpm test && cargo test -p discovery` must pass
- Prompts live inline in the Rust module that owns each surface — note meaningful behavior shifts in the commit message (see `CLAUDE.md`)
- Any change to repo layout, commands, or conventions must update `CLAUDE.md`

## License

UNLICENSED — private project. If we open-source, we'll add a proper license (likely MIT or Apache 2.0).

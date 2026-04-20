# Discovery

> Stealth AI coaching for founder discovery calls, grounded in *The Mom Test*.

Discovery is a Mac + Windows desktop app that helps founders run better customer discovery calls. It records your calls invisibly (no bot in the meeting), gives you subtle live nudges when you're violating *The Mom Test*, and after the call generates a Methodology Audit and a shareable Validation Scorecard.

Think "Granola, but it enforces discovery methodology."

## Status

Pre-PMF, pre-commercial. Dogfooding phase — the core live-session pipeline works end-to-end (mic → Deepgram → transcript → Haiku coaching → nudge popups). See [What's done](#whats-done) and [What remains](#what-remains) below.

## Who this is for

Founders running customer discovery calls who want to avoid the #1 failure mode: mistaking politeness for signal. Also useful for product managers and user researchers.

## Why this exists

38% of AI startups fail because they build products nobody wants. Discovery calls are where founders are *supposed* to learn the truth about the problem, but cognitive overload during live conversations pushes founders toward asking leading questions, accepting compliments, and celebrating hypotheticals. Existing tools (Gong, Fathom, Otter) are built for sales *closing*, not *discovery*, and they require a visible bot in the call — which kills candor.

Discovery combines Granola-style invisible recording with *The Mom Test* framework enforcement: a live coach that fires subtle nudges on catastrophic omissions, plus a post-call audit that scores your call against the methodology and produces a shareable scorecard.

## How it works

1. **Start a session.** Click **Start** in the menu bar icon (macOS) or system tray (Windows). A tiny floating pill appears in the corner — invisible to your screen share, invisible to the other party. Start it before or during any call on Zoom, Meet, Teams, or anything else. *(Global hotkey `Cmd+Shift+M` / `Ctrl+Shift+M` is planned but not yet wired.)*
2. **Discovery listens.** It captures system audio (both sides of the call) locally on your machine. Nothing joins the call.
3. **You get subtle nudges.** A fast coaching model runs on a rolling transcript window every few seconds. When it detects a catastrophic Mom Test violation — e.g. you just accepted a hypothetical as signal — a single emoji + short nudge appears on the pill. Rare by design. No Clippy.
4. **After the call, you get a Methodology Audit.** A stronger model analyzes the full transcript and produces a scorecard: speaker-time %, compliments accepted without probing, hypotheticals accepted, missed concrete next steps, and a Validation Scorecard quantifying what real signal you gathered.
5. **You share it with your team.** One click pushes the scorecard to a workspace your teammates can view.

## Architecture at a glance

- **Desktop:** Tauri 2 (Rust backend + React/TypeScript frontend)
- **Audio capture (macOS):** cpal mic capture + Deepgram diarization. ScreenCaptureKit for system audio not yet wired.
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
├── services/backend/   # Hono backend (auth, invites, sharing)
├── packages/prompts/   # Mom Test prompts + eval fixtures
└── docs/
    ├── DECISIONS.md    # Decision log with full rationale
    ├── DEVELOPMENT.md  # Local setup for macOS and Windows
    ├── DISTRIBUTION.md # Signing, notarization, auto-update, releases
    └── PROMPTS.md      # Prompt-editing workflow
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

macOS **13 or later is required** — earlier versions don't have ScreenCaptureKit, which Discovery uses for system-audio capture.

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

This installs all three workspace packages (`apps/desktop`, `services/backend`, `packages/prompts`) in one shot. First install takes a few minutes — pnpm is fetching the Tauri CLI and all the Node dependencies. Rust crates are fetched lazily on the first `pnpm dev` or `cargo build`.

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

Open **two terminals** in the repo root.

**Terminal 1 — backend** (only needed if you want to test the share flow):

```bash
pnpm backend:dev
```

You should see `Discovery backend listening on http://localhost:8787`.

**Terminal 2 — desktop app:**

```bash
pnpm dev
```

First launch is slow — Rust has to compile ~200 crates. Subsequent launches are seconds.

### 7. First-run permissions

- **macOS:** the first time you start a session, grant **Screen Recording** and **Microphone** permissions in System Settings → Privacy & Security, then restart the app. Screen Recording is required because ScreenCaptureKit (the modern system-audio API) is gated behind it — we never capture video.
- **Windows:** approve the one-time microphone prompt. System audio (WASAPI loopback) doesn't need a permission dialog.

Full details on the permission dance, common gotchas, and what to do when things break are in [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md).

## Distribution

See [`docs/DISTRIBUTION.md`](docs/DISTRIBUTION.md) for the full signing + notarization + auto-update plan for macOS and Windows, release pipeline, and rollout phases. Short version: signed/notarized DMG and MSI hosted on our own CDN, Tauri updater plugin with a minisign-signed manifest, GitHub Actions for CI, phased rollout from dogfood → private beta → public beta → GA.

## Running evals

The Mom Test prompt layer has an eval set under `packages/prompts/fixtures/`. Run it any time you change a prompt:

```bash
pnpm eval:live    # eval the live nudge prompt against labeled fixtures
pnpm eval:audit   # eval the post-call audit prompt against labeled fixtures
```

> **TODO:** Evals currently run against a `MockProvider` that returns canned responses from each fixture's `mock_response` field. This validates the pipeline (load → prompt → parse → score) but does **not** test real model quality. To run real evals against Anthropic/OpenAI/Google, a `RealProvider` implementation needs to be wired into `packages/prompts/src/eval/run-live.ts` and `run-audit.ts`. The `Provider` interface and a reference skeleton are documented in `packages/prompts/src/eval/runner.ts`. This is a ~20-line edit per provider.

Prompts that regress precision/recall don't ship. See [`docs/PROMPTS.md`](docs/PROMPTS.md) for the full editing workflow.

## What's done

The core loop works end-to-end on both macOS and Windows:

- **Repo scaffold** — Tauri 2 monorepo (Rust + React + TypeScript + Tailwind), thin Hono backend, Mom Test prompts package. CLAUDE.md, README.md, full decision log, dev/distribution/testing/prompts docs.
- **Desktop app runs on macOS and Windows** — `pnpm dev` boots the Tauri app with dark/light theme, settings, API key management (tauri-plugin-store), and custom dark-themed UI components.
- **Windows audio capture (live)** — AEC mic via `eCommunications` WASAPI endpoint (driver-level echo cancellation, works on headphones and laptop speakers) + cpal WASAPI loopback. Stereo L/R → Deepgram `multichannel=true` for deterministic speaker attribution. Falls back to mono + diarization if either source fails.
- **macOS audio capture** — cpal mic capture with Deepgram diarization for speaker attribution.
- **Real-time transcription** — Deepgram Nova-3 streaming WebSocket with speaker diarization and zero-retention. Finalized utterances appear in the session view; interim results show as faded live preview.
- **Live coaching nudges** — Claude Haiku 4.5 runs every 12 seconds on a 90-second rolling transcript window. Flags Mom Test violations (pitching, hypotheticals, leading questions, compliment traps) AND proactively suggests follow-ups. 45-second debounce per rule prevents repeat warnings.
- **Session persistence (SQLite)** — sessions, utterances, and nudges written to local encrypted SQLite. Survive app restarts.
- **Session history** — Home screen lists past sessions (date, duration, nudge count). Click to review transcript + nudges in read-only mode.
- **Post-call Methodology Audit** — Claude Sonnet 4.6 runs on the full transcript after a session ends. Produces per-rule scores, flagged quotes, missed questions, and a Validation Scorecard. Viewable and shareable from the Audit screen.
- **Session UI** — live transcript with speaker labels, auto-scroll, flagged lines highlighted in amber, nudge popups with evidence quotes, 10-second persistence.
- **Backend scaffold** — Hono service with magic-link auth, workspace invites, shared-artifact storage (AES-GCM encrypted), SQLite, Resend mailer with ConsoleMailer dev fallback. Fully typed, Zod-validated.
- **Prompts package** — production-quality Mom Test system prompts for live nudge and post-call audit layers, Zod output schemas, eval runner with scorer, 4 labeled fixtures.
- **Docs** — DEVELOPMENT.md (Mac + Windows setup), DISTRIBUTION.md (signing, notarization, auto-update, release pipeline), TESTING.md (four testing levels), PROMPTS.md (prompt editing workflow), DECISIONS.md (full rationale for every architectural choice).

## What remains

### High priority (needed before private beta)

- [ ] **ScreenCaptureKit system audio capture (macOS)** — Replace cpal mic-only with ScreenCaptureKit for proper system audio. Captures both sides of Zoom/Meet/Teams calls without needing speakers, and enables stereo L/R attribution on Mac (same as Windows). The `screencapturekit` Rust crate had output-handler issues; revisit with `objc2-screen-capture-kit` or direct ObjC bridging. ~2-3 hours.
- [ ] **Global hotkey** — `Cmd+Shift+M` / `Ctrl+Shift+M` to start/stop sessions without switching to the app. Plugin is registered, just needs binding. ~30 min.
- [ ] **Delete sessions** — Home screen session history is read-only; delete button not yet wired.

### Medium priority (needed before private beta)

- [ ] **Prompt caching on the coaching loop** — The system prompt is ~2-4K tokens sent every 12 seconds. Anthropic prompt caching (`cache_control: ephemeral`) should be enabled to reduce COGS 4-5×. Currently not set.
- [ ] **Move live prompt out of inline Rust** — The Mom Test system prompt is inlined in `coach/loop.rs`. Should import from `@discovery/prompts` package with version tracking per CLAUDE.md conventions.
- [ ] **Real eval provider** — Wire Anthropic/OpenAI/Google into the eval runner so `pnpm eval:live` tests real model quality, not just the mock pipeline.
- [ ] **Floating pill window** — The pill window is defined in `tauri.conf.json` but not shown during sessions. Should display the current nudge in a small always-on-top overlay with screen-capture-exclusion flags (`NSWindowSharingNone`).
- [ ] **Onboarding flow** — The `/onboarding` route exists but isn't wired as a first-run experience. Should walk users through permissions + API keys before the first session.
- [ ] **Back navigation everywhere** — Settings and Audit have back buttons. Session view needs a "back to home" after stopping. Home needs session history.
- [ ] **Export transcripts** — Markdown/JSON export of session transcripts + nudges. `ArtifactExporter` trait exists, needs impl.
- [ ] **Settings persistence** — Model choices, theme, nudge style are in React state only. Should persist to tauri-plugin-store.

### Lower priority (before commercial launch)

- [ ] **Team sharing** — Share scorecards with workspace teammates via the thin backend. Auth, invites, and artifact APIs are built; desktop client stubs need wiring.
- [ ] **Managed API key tier** — Backend proxies Deepgram + Anthropic calls with usage metering. Stripe billing integration.
- [ ] **Code signing + notarization** — Apple Developer cert + Windows code-signing cert. See `docs/DISTRIBUTION.md`.
- [ ] **Auto-update** — Tauri updater plugin with minisign-signed manifest on CDN.
- [ ] **CI/CD** — GitHub Actions for typecheck, test, eval, and release builds on both platforms.
- [ ] **Emoji-only nudge mode** — Settings toggle to show just the emoji (no text) for minimal distraction.
- [ ] **Local whisper.cpp mode** — Privacy-first offline transcription option. `Transcriber` trait is ready; just needs the impl.

## Contributing

- Conventional Commits (`feat:`, `fix:`, `chore:`, `docs:`)
- `pnpm lint && pnpm typecheck && pnpm test` must pass
- Any prompt change must include a version bump and an eval pass
- Any change to repo layout, commands, or conventions must update `CLAUDE.md`

## License

UNLICENSED — private project. If we open-source, we'll add a proper license (likely MIT or Apache 2.0).

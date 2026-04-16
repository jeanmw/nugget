# Discovery

> Stealth AI coaching for founder discovery calls, grounded in *The Mom Test*.

Discovery is a Mac + Windows desktop app that helps founders run better customer discovery calls. It records your calls invisibly (no bot in the meeting), gives you subtle live nudges when you're violating *The Mom Test*, and after the call generates a Methodology Audit and a shareable Validation Scorecard.

Think "Granola, but it enforces discovery methodology."

## Status

Pre-PMF, pre-commercial. Currently in the dogfooding phase. Not yet distributed.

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
- **Audio capture (production):** ScreenCaptureKit (macOS) / WASAPI loopback (Windows) for system audio + mic — captures both sides of any Zoom/Meet/Teams call without joining as a bot, exactly like Granola. *(Stubbed, not yet wired.)*
- **Audio capture (testing):** Load an MP3/WAV file and stream it through the same pipeline at real-time pace. *(Implemented.)*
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

   # Node 20+ via winget
   winget install OpenJS.NodeJS.LTS

   # pnpm via Corepack (ships with Node)
   corepack enable
   corepack prepare pnpm@9 --activate
   ```

**Don't use WSL.** Tauri needs to build a native Windows binary; WSL will build a Linux binary and the result won't run on Windows.

Verify your toolchain:

```bash
node -v        # should print v20.11.0 or later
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

## Contributing

- Conventional Commits (`feat:`, `fix:`, `chore:`, `docs:`)
- `pnpm lint && pnpm typecheck && pnpm test` must pass
- Any prompt change must include a version bump and an eval pass
- Any change to repo layout, commands, or conventions must update `CLAUDE.md`

## License

UNLICENSED — private project. If we open-source, we'll add a proper license (likely MIT or Apache 2.0).

# Development setup

How to run Nugget locally on macOS and Windows. If you're new to the repo, start here. Once you're set up, read [`CLAUDE.md`](../CLAUDE.md) for project conventions and [`DECISIONS.md`](DECISIONS.md) for the "why" behind everything.

## What you'll run

Nugget has two pieces in development:

1. **Desktop app** (`apps/desktop`) — Tauri 2 app, Rust backend + React frontend. This is the thing you actually use.
2. **Thin backend** (`services/backend`) — Hono service on port 8787 handling anonymous metrics-only telemetry, an admin metrics dashboard, and an admin-managed provider API key store. Originally scaffolded for magic-link auth + shared-artifact storage; that path is still stubbed pending PMF on cloud-share. Run with `pnpm backend:dev`. To stand it up on Fly so dev and distributable builds talk to a live URL, see [`BACKEND.md`](BACKEND.md).

The Mom Test prompts live inline in the Rust modules that own each surface (`coach/loop.rs`, `coach/guidance.rs`, `coach/ask.rs`, `audit/mod.rs`) — no separate prompts package or build step.

---

## Prerequisites

### macOS

| Requirement | Version | How to install |
|---|---|---|
| macOS | 13 Ventura or later | Required for ScreenCaptureKit system-audio capture. Earlier versions won't have it. |
| Xcode Command Line Tools | Latest | `xcode-select --install` |
| Rust | stable (1.80+) | `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh` |
| Node.js | 20.11+ | `brew install node@20` or use [fnm](https://github.com/Schniz/fnm) / [nvm](https://github.com/nvm-sh/nvm) |
| pnpm | 9+ | `corepack enable && corepack prepare pnpm@9 --activate` (or `brew install pnpm`) |
| Git | any recent | `brew install git` if not already present |

**Tauri prerequisites:** Xcode Command Line Tools is the only extra thing you need on Mac. The [official Tauri 2 macOS prereqs](https://v2.tauri.app/start/prerequisites/#macos) confirm this.

### Windows

| Requirement | Version | How to install |
|---|---|---|
| Windows | 10 (20H2+) or 11 | WASAPI loopback works on both. 11 is recommended for the best audio path. |
| Visual Studio 2022 Build Tools | Latest | [Download](https://visualstudio.microsoft.com/visual-cpp-build-tools/) — during install, check the **"Desktop development with C++"** workload. This gives you MSVC, the Windows SDK, and everything Rust needs to link. |
| WebView2 Runtime | Evergreen | Pre-installed on Windows 10 21H2+ and Windows 11. If missing, [download here](https://developer.microsoft.com/en-us/microsoft-edge/webview2/). Tauri uses this to render the UI. |
| Rust | stable (1.80+) | Download [rustup-init.exe](https://www.rust-lang.org/tools/install) and run it. Pick the default `stable-msvc` toolchain. |
| Node.js | 20.11+ | `winget install OpenJS.NodeJS.LTS` or use [fnm](https://github.com/Schniz/fnm) |
| pnpm | 9+ | `corepack enable && corepack prepare pnpm@9 --activate` |
| Git | any recent | `winget install Git.Git` |

**Tauri prerequisites:** the MSVC build tools + WebView2 is the full list. See the [official Tauri 2 Windows prereqs](https://v2.tauri.app/start/prerequisites/#windows) if you hit linker errors — the usual fix is making sure the "Desktop development with C++" workload was checked during Build Tools install.

> **Tip for Windows users:** don't use WSL for this. Tauri builds the native Windows binary, and WSL will build a Linux binary instead. Use a regular PowerShell or Windows Terminal prompt.

---

## Clone and install

```bash
git clone <repo-url> discovery
cd discovery
pnpm install
```

This installs all three workspace packages. First install takes a few minutes — pnpm is fetching the Tauri CLI, Rust dependencies come later on first `cargo build`.

If `pnpm install` fails on Windows with a native-module error, confirm `better-sqlite3` is building — it needs MSVC Build Tools. Re-run install in a fresh terminal after the Build Tools install completes (restart the terminal to pick up the new PATH).

---

## Environment setup

Two example files document every key the project uses:

- **`services/backend/.env.example`** — backend secrets (session signing, artifact encryption, Resend API key, URLs). This one IS read at runtime — copy it to `services/backend/.env` and fill it in.
- **`apps/desktop/.env.example`** — reference card for the desktop API keys (Deepgram, Anthropic). This one is **NOT read at runtime** — the desktop app stores keys in your OS keychain, not in an env file. The example is a checklist of which keys you'll need and where to sign up for each.

### 1. Backend `.env`

```bash
cp services/backend/.env.example services/backend/.env
```

Open `services/backend/.env.example` first and read the commented instructions — every variable has a "where to get it" section. Then open your new `.env` and fill in the two required secrets:

```bash
# macOS / Linux
openssl rand -base64 32   # paste as SESSION_SECRET
openssl rand -base64 32   # paste as ARTIFACT_ENCRYPTION_KEY
```

```powershell
# Windows PowerShell
[Convert]::ToBase64String((1..32 | ForEach-Object { Get-Random -Maximum 256 } | ForEach-Object { [byte]$_ }))
# run twice — once for SESSION_SECRET, once for ARTIFACT_ENCRYPTION_KEY
```

`RESEND_API_KEY` is **optional in dev**. If you leave it unset, the backend falls back to `ConsoleMailer` and prints magic-link URLs to the terminal — fine for local testing, don't ship it.

### 2. Desktop API keys

The desktop app will prompt you for two API keys on first run (stored in your OS keychain, never in a file — see `apps/desktop/.env.example` for the full reference card with costs and rationale):

| Key | What it's for | Where to get it | Est. cost at typical use |
|---|---|---|---|
| **Deepgram** | Real-time streaming transcription + diarization | [deepgram.com](https://deepgram.com/) — free tier includes $200 credit (~46,000 min) | ~$5/mo |
| **Anthropic** | Live Haiku nudges + post-call Sonnet audit (+ optional Opus power mode) | [console.anthropic.com](https://console.anthropic.com/) — no free tier, pay-as-you-go | ~$5/mo |

Skip the onboarding prompt and the app will still boot — it'll just show a "keys missing" state until you add them in Settings.

---

## Running the app

Open **two terminals** in the repo root.

**Terminal 1 — backend (optional, only needed for sharing):**

```bash
pnpm backend:dev
```

You should see `Nugget backend listening on http://localhost:8787` and a pino log stream. The backend uses a SQLite file at `services/backend/data/discovery.db` — it's created automatically on first run.

**Terminal 2 — desktop app:**

```bash
pnpm dev
```

This runs `tauri dev` under the hood. First run is slow — Rust has to compile ~200 crates. Subsequent runs are fast incremental rebuilds. When the window appears, you're good.

---

## First-run permissions

### macOS

The first time you start a session, macOS will prompt for two permissions:

1. **Screen Recording** — required for ScreenCaptureKit system-audio capture. Go to **System Settings → Privacy & Security → Screen Recording** and enable "Nugget." You'll need to restart the app after granting.
2. **Microphone** — required for your voice. Same place, under **Microphone**.

> **Why Screen Recording for audio?** ScreenCaptureKit, the modern and privacy-respecting way to tap system audio on macOS 13+, is gated behind the Screen Recording permission even if you only want audio. This is Apple's policy, not ours. We never capture video; you can audit the Rust code in `apps/desktop/src-tauri/src/audio/macos.rs` to confirm.

If you don't see Nugget in the Screen Recording list, click the `+` button and navigate to the app binary. During `pnpm dev`, the binary lives at `apps/desktop/src-tauri/target/debug/discovery`.

### Windows

Windows is friendlier on permissions:

1. **Microphone** — Windows will show a one-time prompt the first time the app asks for mic access. If you missed it, go to **Settings → Privacy & security → Microphone** and enable Nugget.
2. **System audio (WASAPI loopback)** — no permission prompt. It just works.

SmartScreen may warn you the first time you run an unsigned dev build. Click "More info" → "Run anyway." This goes away once we have a code-signing cert ([`DISTRIBUTION.md`](DISTRIBUTION.md)).

---

## Common gotchas

### macOS

- **"Developer cannot be verified" on first launch of a dev build.** Right-click the binary → Open → Open. Only needed once. Signed release builds won't do this (see `DISTRIBUTION.md`).
- **ScreenCaptureKit crashes in Rosetta.** If you're on Apple Silicon, make sure your Rust toolchain and Node are native arm64, not x86_64 under Rosetta. `rustup show` and `node -p process.arch` should both report `aarch64` / `arm64`.
- **Keychain prompts on every `pnpm dev`.** The `keyring` crate asks for Keychain access each time a debug binary tries to read the stored API keys. Click "Always Allow" when prompted. Release builds are signed with a stable identity and only prompt once.
- **Audio shows up as zero bytes.** Make sure you granted Screen Recording permission, then **fully quit** the app (Cmd+Q from the menu bar icon, not just close the window) and restart. macOS only rechecks permissions on process launch.

### Windows

- **`pnpm install` fails building `better-sqlite3`.** Almost always missing MSVC Build Tools. Re-install with the "Desktop development with C++" workload, restart the terminal, retry.
- **`tauri dev` errors with "MSBuild not found."** Same fix — MSVC Build Tools.
- **WebView2 runtime missing.** Rare on modern Windows, but if you see a WebView2 error on launch, download the [Evergreen Standalone Installer](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).
- **Windows Defender flags the dev binary.** Unsigned dev binaries occasionally trip Defender. Exclude the `apps/desktop/src-tauri/target/` directory from real-time scanning for faster builds and fewer false positives.
- **Keychain-equivalent is Windows Credential Manager.** The `keyring` crate handles this transparently — you'll see Nugget credentials under **Control Panel → User Accounts → Credential Manager → Windows Credentials** after first run.

### Both platforms

- **`cargo check` passes but `pnpm dev` fails at startup** — usually means the Tauri capability file (`apps/desktop/src-tauri/capabilities/default.json`) is missing a permission the Rust code uses. Check the Tauri console output for the missing permission identifier.
- **Rust rebuilds take forever.** That's Rust. First build is 3–5 minutes, subsequent builds are seconds. `cargo clean` should be a last resort.
- **Auto-stop on call end is on by default.** A 60-second countdown banner with a "Keep recording" button appears when the meeting window closes (or after 4 hours of recording). To disable in dev: Settings → Recording → toggle either / both off. To force-trigger for testing: open Zoom while a session is recording, then close Zoom and wait ~60 seconds without speaking. The banner re-arms cleanly across cycles, so you can repeatedly close-and-reopen the meeting app to exercise the path.

---

## Editor setup

- **VS Code:** install `rust-analyzer`, `Tailwind CSS IntelliSense`, `ESLint`, `Prettier`. The repo ships with settings that work out of the box.
- **Zed:** `rust-analyzer` is built-in. Tailwind IntelliSense is available via the language-server extension.
- **JetBrains:** RustRover works. Make sure the Rust workspace root (`apps/desktop/src-tauri`) is indexed.

---

## Running tests

```bash
pnpm test              # all workspaces
pnpm --filter @nugget/backend test
cargo test -p discovery
```

Frontend tests use Vitest. Rust tests use the built-in `cargo test`. The backend uses in-memory SQLite (`:memory:`) so tests don't touch the dev database.

---

## When things break

1. Re-run `pnpm install` at the repo root.
2. `cd apps/desktop/src-tauri && cargo clean && cd -` if Rust is confused.
3. Delete `node_modules` and the pnpm store cache, then `pnpm install` again.
4. If the app boots but can't talk to the backend, check `services/backend/data/discovery.db` exists and the backend terminal isn't showing errors. (Telemetry posts are fire-and-forget and won't block the app — look for `telemetry: post failed` warnings in the desktop log to confirm the URL.)
5. If nothing else helps, open an issue with your OS version, Node version (`node -v`), Rust version (`rustc -V`), and the error output.

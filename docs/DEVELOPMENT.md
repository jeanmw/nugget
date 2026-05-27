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

There are two ways to run from source. **Pick deliberately — this is the #1 source of first-time confusion.** The security profile of each is meaningfully different.

| Mode | When to use | Secrets you handle |
|---|---|---|
| **Mode A** — debug build → prod backend | You hold the prod `NUGGET_PROXY_SECRET` and want to iterate fast against real Anthropic / Deepgram keys + real surface mappings. Typical for the infra owner. | The prod signing secret. **If it leaks, anyone can sign requests against prod** — rotating is painful (rebuild + redeploy + every shipped release breaks until updated). |
| **Mode B** — full local stack (recommended) | Default for everyone else: new contributors, non-technical collaborators, anyone using AI coding assistants (Claude Code etc.), security-conscious devs. | Only secrets that live on your machine: a local-only `ADMIN_TOKEN` scoped to `localhost:8787` (worthless if it leaks — unreachable from outside your machine), plus your own Anthropic + Deepgram keys (your accounts, your problem to rotate). **Nothing of prod's is at risk.** |

> 🔒 **If you're not sure, use Mode B.** The cost of Mode B is 5 extra minutes of setup. The cost of leaking the Mode A secret is "rotate every prod secret and rebuild every released binary." Don't optimize for the wrong axis.

### Mode A — desktop only, pointed at the prod backend

Use this when you're working on the desktop UI / Rust and don't need to touch backend behavior. No local backend to boot, no admin seeding, uses prod's provider keys + surface mappings.

`NUGGET_TELEMETRY_URL` is read at compile time; when unset it defaults to `https://api.nugget.rocks` for both telemetry **and** the model proxy. So a bare `pnpm dev` hits prod by default — but you'll get a `401 invalid_signature` on the first proxy call (see below). Read both subsections before running anything.

#### The "anthropic 401" trap

Prod's `/v1/proxy/*` enforces an HMAC signature when `NUGGET_PROXY_SECRET` is set on the backend (it is). Release builds bake the matching secret in at compile time via CI; **`pnpm dev` does not by default**. Every proxy call from a vanilla debug build to prod therefore returns `401 invalid_signature`, which the desktop surfaces as:

```
anthropic API error 401 Unauthorized: {"error":"invalid_signature"}
```

This is **not** an Anthropic key problem — it's a signing problem at our proxy. Two ways out:

1. Bake the secret into your local debug build (see below — recommended for most cases).
2. Run the backend locally with the secret unset → no signing requirement. This is Mode B.

#### How to run a debug build against prod (with signing)

**Step 1 — get the signing secret.** It's stored as a Fly secret on the prod backend. Confirm it's set (Fly hides the value but lists the name):

```bash
fly secrets list -a <your-fly-app>     # look for NUGGET_PROXY_SECRET
```

Then look up the actual value wherever your team stores infra secrets (1Password, Bitwarden, etc.). If nobody has the raw value any more, rotate it: `fly secrets set NUGGET_PROXY_SECRET="$(openssl rand -base64 32)" -a <app>` — save the new value somewhere durable, redeploy, and CI release builds will pick it up on the next tag.

**Step 2 — force a clean Rust build.** The secret is read at compile time, so cargo needs to recompile any crate that calls `env!("NUGGET_PROXY_SECRET")`. Cargo's incremental cache picks env-var changes up most of the time but not always reliably — when in doubt, nuke the target dir:

```bash
rm -rf apps/desktop/src-tauri/target
```

**Step 3 — run with the secret in the environment.** Same shell, single line:

```bash
NUGGET_PROXY_SECRET="<value>" pnpm dev
```

**Step 4 — activate against prod.** Use a prod activation code (ask whoever runs `/admin/invites-ui` on `api.nugget.rocks`). The keychain / `dev-secrets/auth-token` will hold a prod-issued token from then on. Subsequent proxy calls sign correctly and prod accepts them.

**Verify it worked.** First few log lines from `pnpm dev` should include a successful proxy round-trip (no `invalid_signature`, no 401 toast in the UI). The Rust terminal is your source of truth — a successful proxy call doesn't log anything noisy; an unsuccessful one does.

#### When NOT to use Mode A

- You're changing backend code, migrations, or admin UI. Use Mode B.
- You don't have access to `NUGGET_PROXY_SECRET` and rotating it isn't an option. Use Mode B.
- You need to test a new surface or provider that isn't configured on prod yet. Use Mode B (or wire it up in prod admin first if appropriate).

### Mode B — full stack local (backend + desktop)

Recommended default. End-to-end on your machine, your own provider keys, no prod secrets cross your hands.

#### One-time setup

Bootstrap script — generates required secrets, writes `services/backend/.env` and `apps/desktop/.env.local` (both gitignored), and prints the local-only `ADMIN_TOKEN` you'll paste once into the admin UI:

```bash
pnpm setup:local
```

The script is idempotent: re-running with both files in place just re-prints the next-steps section. To re-generate from scratch, delete the files first.

**Bring your own provider keys.** Sign up for what you'll exercise:
- Anthropic — https://console.anthropic.com (free $5 signup credit covers a few hundred dev calls)
- Deepgram — https://console.deepgram.com (only needed for live transcription; $200 free credit)

#### Run it (every time)

Two terminals from the repo root:

```bash
# terminal 1 — backend on http://localhost:8787
pnpm backend:dev

# terminal 2 — desktop, auto-loads apps/desktop/.env.local
pnpm dev:local
```

You should see `nugget backend listening port: 8787` in terminal 1. The SQLite db lives at `services/backend/data/discovery.db` — created on first boot.

#### Seed the local backend's admin state (one time per fresh DB)

A fresh local DB has no provider keys, no surface→model mappings, and no allowlisted installs. The desktop will get 403s on `/v1/proxy/*` until you do the four steps below. Use the `ADMIN_TOKEN` `pnpm setup:local` printed.

1. http://localhost:8787/admin/login → paste `ADMIN_TOKEN`. A cookie is set for 7 days.
2. http://localhost:8787/admin/keys-ui → add provider keys:
   - provider = `anthropic`, value = your `sk-ant-...` key from [console.anthropic.com](https://console.anthropic.com/)
   - Add a Deepgram key too if you're testing live transcription (provider = `deepgram`).
3. http://localhost:8787/admin/models-ui → for every surface listed (`live`, `guidance`, `ask`, `audit`), assign provider = `anthropic` + a current model id (e.g. `claude-sonnet-4-6`).
4. http://localhost:8787/admin/invites-ui → generate a new activation code. Copy it.

#### Activate in the app

Walk through TOS → Activation (paste the local code from step 4) → onboarding → start a call. Calls now route through `localhost:8787` and use your own Anthropic key. End-to-end, no prod dependency.

**If you already activated against prod earlier in this checkout**, your debug auth token is stale for the local backend (it was issued by prod's allowlist, which the local DB knows nothing about). You'll see `403` on `/v1/proxy/*` and `/v1/deepgram/key` in the local backend terminal. Wipe it and re-activate locally:

```bash
# macOS
rm -f "$HOME/Library/Application Support/com.nugget.app/dev-secrets/auth-token"

# Windows (PowerShell)
Remove-Item -Force "$env:APPDATA\com.nugget.app\dev-secrets\auth-token"
```

Then restart `pnpm dev` — the activation gate fires again. Paste a code from `http://localhost:8787/admin/invites-ui`. You should see `POST /v1/activate` land in the backend terminal, then the subsequent `/v1/proxy/*` and `/v1/deepgram/key` calls return `200`.

> ⚠️ The auth-token lives in your OS's app-data folder, **not** in `apps/desktop/src-tauri/dev-secrets/`. That latter path doesn't exist in dev — wiping it is a no-op.

(Release builds store the token in the OS keychain instead; see [First-run experience](../README.md#7-first-run-experience) in the README for the keychain wipe commands.)

### Switching modes

`NUGGET_TELEMETRY_URL` and `NUGGET_PROXY_SECRET` are baked in at **compile time**. Cargo's incremental compilation usually picks up env-var changes, but not always reliably. If you switch modes and the app appears to ignore the new env var (e.g. still hitting prod after you set local, or vice versa), force a full rebuild:

```bash
rm -rf apps/desktop/src-tauri/target
```

Then `pnpm dev` from a clean slate. Slow but unambiguous.

### Debugging the local stack

The desktop surfaces backend errors as generic-looking strings (often "anthropic API error 4xx"), which makes triage misleading. Always read the **backend terminal logs** (Mode B) or the **Rust terminal** (Mode A) — they print the actual upstream response.

| Symptom | What it really means | Fix |
|---|---|---|
| `anthropic API error 401 Unauthorized: {"error":"invalid_signature"}` in the Rust terminal | You're in Mode A and your debug build hit prod's `/v1/proxy/*`, which requires a signed envelope. Not an Anthropic problem. | Either switch to Mode B (recommended) or bake `NUGGET_PROXY_SECRET=...` into the build and `rm -rf apps/desktop/src-tauri/target` to force a fresh compile. |
| Backend logs `403` on `/v1/proxy/*` and/or `/v1/deepgram/key` | Your desktop's `auth-token` was issued by a *different* backend (usually prod), so the local backend's install allowlist doesn't recognize it. | `rm -f apps/desktop/src-tauri/dev-secrets/auth-token` and re-activate with a code from `http://localhost:8787/admin/invites-ui`. |
| Backend boot fails with `Error: listen EADDRINUSE: address already in use :::8787` | A previous `pnpm backend:dev` (or another `pnpm dev` in `/services/backend` — they're the same script) is still running. The app and backend do **not** share a port — 1420 is Tauri, 8787 is backend. | `pkill -f "tsx watch src/server.ts"`, then re-run. |
| `lsof -i :8787` returns nothing but the port is still in use | macOS quirk for IPv6-only sockets owned by another user / context. | `sudo lsof -nP -iTCP:8787 -sTCP:LISTEN`, or use `ps aux \| grep -E "tsx watch\|server\.ts" \| grep -v grep` to find the PID. |
| Desktop appears to ignore `NUGGET_TELEMETRY_URL` after you change it | Compile-time env var; cargo's incremental cache didn't invalidate. | `rm -rf apps/desktop/src-tauri/target` and re-run `pnpm dev`. Confirm by watching which URL the first request lands on in the backend terminal. |
| Backend logs `200` on `/v1/models/config` but `403` on `/v1/proxy/anthropic` from the same desktop | Allowlist problem (see auth-token row), not a key/model problem — `/v1/models/config` doesn't require auth, the proxy does. | Same fix as the 403 row above. |
| `RESEND_API_KEY not set — falling back to ConsoleMailer` warning at backend boot | Expected in dev — magic-link URLs print to the terminal instead of being emailed. | Not a bug. Only set `RESEND_API_KEY` if you're testing the actual email-send path. |
| Activation succeeds but the app immediately shows a "key missing" or proxy error | Surface→model mapping isn't set on the backend you're activated against. The proxy doesn't know which provider/model to dispatch to. | `http://localhost:8787/admin/models-ui` (Mode B) or `https://api.nugget.rocks/admin/models-ui` (Mode A) — assign a provider+model to every surface (`live`, `guidance`, `ask`, `audit`). |

**Default diagnostic order when something proxy-related fails:**

1. Check the Rust terminal for the *upstream* error string — copy the exact message.
2. Check the backend terminal for the matching request: which path, which status code?
3. If status is **401 with `invalid_signature`** → Mode A signing trap (table row 1).
4. If status is **403** → allowlist mismatch (table row 2).
5. If status is **5xx** or "no model" → missing provider key or surface mapping (table row 7).
6. If the *backend never sees the request* → the desktop is pointed somewhere else than you think. Force-rebuild (table row 5).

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

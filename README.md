# Nugget

> Live AI coaching for customer discovery, sales, and fundraising calls.

Nugget is a Mac and Windows desktop app that listens to your calls without joining them as a bot, shows short live nudges while you talk, and writes a coaching report afterwards. Discovery mode is grounded in the ideas in *The Mom Test*.

## Status

[Jean Weatherwax](https://github.com/jeanmw) and [Aylon Steinhart](https://github.com/asteingit) built Nugget between April and August 2026. It was a private beta product and is now open source. There is no paid version. The code is provided as is, and you run it with your own API keys.

Nugget is an independent project. It is not affiliated with or endorsed by the author or publisher of *The Mom Test*.

![The Nugget overlay during a call, telling the user to hand the floor back](site/assets/screens/pill-talk.png)

## What it does

- **Live coaching.** Nudges when you lead the witness, pitch too early, or accept a compliment as evidence.
- **Modes.** Discovery, Sales (MEDDPICC), Fundraising, observation-only General, and custom modes you describe in plain language.
- **Practice.** Spoken roleplay against an AI counterpart, with the same coaching and report.
- **Reports.** A summary, what went well, what to improve, and what to ask next time.
- **Ask.** Question the transcript during or after a call.

## Privacy: read this before recording anyone

- **Get consent.** Many places require everyone on a call to agree to being recorded. Nugget shows no bot in the meeting, and its overlay is hidden from screen shares, so telling people is your job.
- **Audio and transcripts leave your machine for processing.** Audio streams to Deepgram or Speechmatics. Transcript text goes through the backend you run to your configured model provider.
- **Raw audio is not saved** after transcription.
- **The local database is not encrypted.** Transcripts, nudges, and reports are stored as plain text in SQLite on your device. Use full-disk encryption.

## How it is built

- **Desktop** (`apps/desktop`): Tauri 2, with a Rust backend and a React + TypeScript frontend. Uses ScreenCaptureKit on macOS and WASAPI on Windows.
- **Backend** (`services/backend`): Hono + SQLite. Holds provider API keys, proxies model calls, and compiles custom modes.
- **Site** (`site`): the static website.

The desktop app always needs a backend. For local use, that is a second terminal on your own machine.

## Install

There is no ready-made download. The old beta installers depended on a hosted service that is being retired, so build your own copy instead. Do not use an old installer: it sends call data to an address the project may no longer own. You need a Mac (macOS 13 or later) or a Windows 10/11 PC, an Anthropic API key, and a Deepgram API key.

### 1. Install prerequisites

#### macOS (13 Ventura or later)

Install **Xcode** from the App Store and open it once. The Command Line Tools alone are not enough, because the audio helper is built for both Intel and Apple silicon. Then:

```bash
sudo xcode-select -s /Applications/Xcode.app

# Rust stable
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Node 22 and pnpm (via Homebrew; if you prefer nvm/fnm, use that instead)
brew install node@22 && brew link --overwrite --force node@22
corepack enable && corepack prepare pnpm@9 --activate
```

macOS **13 or later is required**. Earlier versions don't have ScreenCaptureKit, which Nugget uses for system-audio capture.

#### Windows (10 20H2+ or 11)

1. **Visual Studio 2022 Build Tools**: [download here](https://visualstudio.microsoft.com/visual-cpp-build-tools/). During install, check the **"Desktop development with C++"** workload. Required for Rust + Tauri to link on Windows.
2. **WebView2 Runtime**: pre-installed on Windows 10 21H2+ and Windows 11. If you're on an older build, [install it here](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).
3. **Rust, Node, pnpm**: run these in PowerShell or Windows Terminal (not WSL):

   ```powershell
   # Rust stable: download and run rustup-init.exe from https://rustup.rs/
   # Pick the default `stable-msvc` toolchain when prompted.

   # Node 22 LTS via nvm-windows (recommended, see note below)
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

### 2. Get the code

```bash
git clone https://github.com/jeanmw/nugget.git
cd nugget
pnpm install
pnpm setup:local
```

### 3. Add your API keys

`setup:local` created `services/backend/.env`. Open it and fill in the two lines at the top:

```bash
ANTHROPIC_API_KEY=your-anthropic-key
DEEPGRAM_GRANT_KEY=your-deepgram-key
```

- **Anthropic** powers the coaching and reports. Create a key in the [Anthropic console](https://console.anthropic.com/).
- **Deepgram** does the transcription. In the [Deepgram console](https://console.deepgram.com/), create a key with the **Member** role or higher. A default key will not work.

You pay both directly for what you use. There is no Nugget account or activation code.

Speechmatics is optional and helps tell several remote speakers apart. To use it, also set `SPEECHMATICS_API_KEY`. Without it, the app uses Deepgram.

### 4. Start the backend

```bash
pnpm backend:dev
```

Leave this running. Nugget needs it whenever you use the app. It accepts connections only from your own computer.

### 5. Build and install the app

In a second terminal:

```bash
pnpm build:local
```

The first build compiles everything and is slow. The result is in the repo's `target/release/bundle/` folder:

- **macOS:** drag `macos/Nugget.app` into Applications.
- **Windows:** run the installer in `nsis/`. It is unsigned, so SmartScreen may warn you.

If you still have the old beta installed, remove it first. Both use the same app data and saved credentials.

### 6. First launch

1. Accept the terms and go through the short introduction.
2. Allow microphone access. On macOS, also allow Screen Recording, which is how Nugget hears the other side of the call. Quit and reopen the app afterwards.
3. Start a session before or during a call.

To update later, run `git pull`, `pnpm install`, and `pnpm build:local`, then replace the app. macOS may ask for permissions again after each build.

## Develop

Follow steps 1 to 4 above, then run the app with live reload instead of building it:

```bash
pnpm dev:local
```

[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) covers permissions and troubleshooting.

## Documentation

- [Development setup](docs/DEVELOPMENT.md)
- [Testing](docs/TESTING.md)
- [Backend and self-hosting](docs/BACKEND.md)
- [Custom modes](docs/CUSTOM_MODES.md)
- [Signing and releases](docs/DISTRIBUTION.md)
- [Decision log](docs/DECISIONS.md)
- [Contributing](docs/CONTRIBUTING.md) and [security reports](docs/SECURITY.md)

The decision log, roadmap, and design specs were written while Nugget was a private product. They are kept as history, so some describe plans that never shipped.

## Credits

Nugget was created by [Jean Weatherwax](https://github.com/jeanmw) and [Aylon Steinhart](https://github.com/asteingit). It was open sourced on December 31, 2026.

It was written with [Claude Code](https://claude.com/claude-code), using Claude Opus 4.6, 4.7, 4.8, 5, and 5.6, Claude Sonnet 4.6, and Claude Fable 5. Most commits name the model that helped write them.

## License

[Apache License 2.0](LICENSE). The bundled Playfair Display font is under the [SIL Open Font License](apps/desktop/src/fonts/OFL.txt).

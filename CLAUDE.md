# Discovery — Claude Code project instructions

## What this project is

Desktop app (Tauri + Rust + React) that coaches founders through customer discovery calls using *The Mom Test* methodology. Mac + Windows. Stealth recording, floating-pill live nudges, post-call Methodology Audit, Granola-style sharing with teammates.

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
│           └── share/         # Backend client for sharing artifacts
├── services/backend/          # Hono backend (auth, invites, shared artifacts)
├── packages/prompts/          # Mom Test prompts + eval fixtures
└── docs/
    ├── DECISIONS.md           # Full decision log — read this before big changes
    ├── DEVELOPMENT.md         # macOS + Windows local setup, permissions, gotchas
    ├── DISTRIBUTION.md        # Signing, notarization, auto-update, release pipeline
    └── PROMPTS.md             # Prompt-editing workflow
```

## Commands

```bash
pnpm dev                 # run Tauri app in dev mode
pnpm build               # build signed desktop binaries
pnpm test                # unit tests (frontend + Rust)
pnpm typecheck           # TS typecheck across workspaces
pnpm lint                # lint across workspaces
pnpm eval:live           # run live-nudge eval set
pnpm eval:audit          # run post-call audit eval set
pnpm backend:dev         # run thin backend locally
cargo test -p discovery  # Rust-only tests
```

## Conventions

- **Rust:** `anyhow` for app-level errors, `thiserror` for library errors, `tokio` for async, `tracing` for logs. Never `println!` in library code.
- **TypeScript:** strict mode on. No `any`. Framer Motion for animation. Tailwind for styles. Prefer explicit return types on exported functions.
- **Secrets:** never in the React layer. API keys live in tauri-plugin-store (file-based, app data dir), accessed only from Rust. All model/transcription calls originate in the Rust backend, not the webview.
- **Prompts:** never inline in code. Always import from `@discovery/prompts`. Any edit bumps `version.json` and runs the eval set before merging.
- **Commit messages:** conventional commits (`feat:`, `fix:`, `chore:`, `docs:`). One logical change per commit.
- **Files:** no new `*.md` files outside `docs/` unless the user explicitly asks. No comments that describe WHAT the code does — only non-obvious WHY.

## Things that will burn you

- **Screen-capture invisibility** requires platform-specific window flags.
  - macOS: `NSWindowSharingNone`
  - Windows: `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`
  - If you create a new window, set these before showing it. Test by screen-sharing the window and confirming it doesn't appear.
- **Tauri + SQLCipher = code signing pain.** We use field-level AES-GCM instead. Don't add SQLCipher without reading `docs/DECISIONS.md` first.
- **Deepgram zero-retention is a HEADER**, not a plan upgrade. Make sure `dg-retention: none` is set on every stream.
- **Live nudge prompt is ~2–4K tokens.** Prompt caching is NOT optional — without it, live-layer COGS balloons 4–5×. Any provider we add must support prompt caching.
- **Mom Test prompts rely on explicit skepticism framing + evidence requirement + counter-interpretation requirement** to fight LLM agreeability bias. Don't remove these in "simplification" refactors.
- **Every prompt change** needs a version bump in `packages/prompts/<layer>/version.json` AND a pass on the eval set before merging.
- **Raw audio must not persist** past the transcription session. If you add a debug flag to keep it, gate it behind `privacy.persist_raw_audio: true` in settings and make sure it defaults false.
- **The floating pill** must be a separate Tauri window, not a component inside the main window. Only separate windows can have the screen-capture-exclusion flags applied cleanly.
- **Windows Node version must be 22 LTS.** `better-sqlite3` ships prebuilt binaries for Node LTS versions only. Node 24 has no prebuilt and falls back to compiling from source, which fails if VS 2026 Insiders is installed (node-gyp reports `unknown version "undefined"`). Use nvm-windows and `nvm install 22 && nvm use 22`.
- **Windows audio echo on stereo mode** is solved via the `eCommunications` WASAPI endpoint (AEC). Do not revert to cpal default input for the mic — it has no AEC and causes the founder's voice to appear on the prospect's channel when using laptop speakers.

## Audio capture — two modes

Discovery has two audio input modes, both feeding the same `Transcriber` trait:

1. **Live system audio (production)** — captures both sides of any call without joining as a bot.
   - **macOS:** cpal mic only (ScreenCaptureKit for system audio is not yet wired). Uses Deepgram diarization for speaker attribution.
   - **Windows:** AEC mic via `IMMDeviceEnumerator → eCapture/eCommunications` (driver-level acoustic echo cancellation, works on headphones and laptop speakers) + cpal WASAPI loopback on the default render device. Interleaved as L=mic (founder) / R=loopback (prospect) → Deepgram `multichannel=true` for deterministic channel-based speaker attribution. Falls back to mono + diarization if either source fails.
   - **Windows AEC detail:** The `eCommunications` WASAPI endpoint has Windows-native AEC applied automatically by the audio driver. This eliminates echo from laptop speakers without any application-layer signal processing. Implemented via the `windows` crate (`Win32_Media_Audio`, `Win32_System_Com`).

2. **Audio file replay (testing)** — loads an MP3/WAV, decodes via symphonia, streams to Deepgram at real-time pace. Implemented in `audio/file_source.rs`.

Both modes produce PCM audio that goes to the same Deepgram streaming WebSocket. The coach loop, transcript rendering, and nudge display are identical regardless of the audio source.

## Security posture

- **Local DB:** AES-GCM on sensitive columns (transcript bodies, nudges, audit text), key in macOS Keychain / Windows Credential Manager via the `keyring` crate.
- **Raw audio:** not persisted after transcription.
- **Backend** stores ONLY explicitly-shared artifacts, never raw transcripts.
- **TLS everywhere.** No insecure HTTP anywhere in the codebase.
- **API keys** live in tauri-plugin-store (file-based, app data dir), accessed only from the Rust backend, never serialized to the webview. We switched from OS keychain because macOS keychain ACLs break across debug recompiles (see `docs/DECISIONS.md`). Can optionally upgrade to keychain for signed release builds.

## When adding a new model provider

1. Implement `trait ModelProvider` in `apps/desktop/src-tauri/src/coach/providers/`
2. Add settings schema entry for the provider in `apps/desktop/src-tauri/src/store/settings.rs`
3. Verify prompt caching behavior on the provider (this is a hard requirement, not optional)
4. Run eval set (`pnpm eval:live` / `pnpm eval:audit`) to baseline quality
5. Document the provider in `docs/DECISIONS.md` with a dated entry explaining why it was added

## When changing the Mom Test prompt

1. Edit `packages/prompts/<layer>/system.md.ts`
2. Bump `packages/prompts/<layer>/version.json`
3. Run `pnpm eval:live` or `pnpm eval:audit`
4. Check precision/recall didn't regress against the labeled fixtures
5. Commit the prompt change + version bump + any eval-result update in the same commit

## When changing repo layout or adding a new convention

Update this file in the same PR. `CLAUDE.md` is treated as first-class — any change to repo structure, commands, conventions, or gotchas must be reflected here immediately. A stale `CLAUDE.md` is worse than no `CLAUDE.md`.

## Non-goals (v1)

- Mobile (iOS, Android)
- Roleplay / practice mode
- Sales closing coaching (MEDDIC, BANT)
- Calendar integration / auto-detecting meetings
- Team dashboards, cohort analytics, CRM integrations
- Cloud sync of raw transcripts

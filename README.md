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

1. **Start a call.** You open Zoom, Meet, Teams, or whatever. You press one hotkey (`Cmd+Shift+M`). A tiny floating pill appears in the corner — invisible to your screen share, invisible to the other party.
2. **Discovery listens.** It captures system audio (both sides of the call) locally on your machine. Nothing joins the call.
3. **You get subtle nudges.** A fast coaching model runs on a rolling transcript window every few seconds. When it detects a catastrophic Mom Test violation — e.g. you just accepted a hypothetical as signal — a single emoji + short nudge appears on the pill. Rare by design. No Clippy.
4. **After the call, you get a Methodology Audit.** A stronger model analyzes the full transcript and produces a scorecard: speaker-time %, compliments accepted without probing, hypotheticals accepted, missed concrete next steps, and a Validation Scorecard quantifying what real signal you gathered.
5. **You share it with your team.** One click pushes the scorecard to a workspace your teammates can view.

## Architecture at a glance

- **Desktop:** Tauri 2 (Rust backend + React/TypeScript frontend)
- **Transcription:** Deepgram Nova-3 streaming (zero-retention)
- **Live coach:** Claude Haiku 4.5 (fast, prompt-cached)
- **Post-call audit:** Claude Sonnet 4.6 (strong reasoning)
- **Storage:** local SQLite, AES-GCM encrypted columns, key in OS keychain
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

## Quick start (dev)

**Full setup with platform-specific prerequisites, first-run permissions, and troubleshooting is in [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md).** Read that doc end-to-end before your first run — especially the macOS Screen Recording permission and the Windows MSVC Build Tools requirement.

The short version:

```bash
pnpm install
cp services/backend/.env.example services/backend/.env
# edit .env: set SESSION_SECRET and ARTIFACT_ENCRYPTION_KEY (both base64 32-byte)
pnpm backend:dev   # terminal 1
pnpm dev           # terminal 2
```

On first run, the app walks you through granting screen-recording + microphone permissions and pasting your API keys (stored in OS keychain, never touches the webview).

## Distribution

See [`docs/DISTRIBUTION.md`](docs/DISTRIBUTION.md) for the full signing + notarization + auto-update plan for macOS and Windows, release pipeline, and rollout phases. Short version: signed/notarized DMG and MSI hosted on our own CDN, Tauri updater plugin with a minisign-signed manifest, GitHub Actions for CI, phased rollout from dogfood → private beta → public beta → GA.

## Running evals

The Mom Test prompt layer has an eval set under `packages/prompts/fixtures/`. Run it any time you change a prompt:

```bash
pnpm eval:live    # eval the live nudge prompt against labeled fixtures
pnpm eval:audit   # eval the post-call audit prompt against labeled fixtures
```

Prompts that regress precision/recall don't ship. See [`docs/PROMPTS.md`](docs/PROMPTS.md) for the full editing workflow.

## Contributing

- Conventional Commits (`feat:`, `fix:`, `chore:`, `docs:`)
- `pnpm lint && pnpm typecheck && pnpm test` must pass
- Any prompt change must include a version bump and an eval pass
- Any change to repo layout, commands, or conventions must update `CLAUDE.md`

## License

UNLICENSED — private project.

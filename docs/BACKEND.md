# Backend

To host this yourself, replace `your-backend.example` below with your own address. The project does not run a public backend.

The Hono service in `services/backend/` handles six things today:

1. **Magic-link auth + workspace invites + shared-artifact storage** (originally for the cloud-share path; gated by login, currently unused by the desktop client — `share/mod.rs` stubs are still `unimplemented!()`).
2. **Anonymous metrics-only telemetry** ingested at `POST /telemetry/events` with strict allow-listed event types. Aggregations are exposed at `GET /admin/metrics` (HTML) / `GET /admin/metrics.json` for the admin/owner.
3. **Admin-managed provider API key store** at `PUT/DELETE /admin/keys/:provider`, encrypted at rest with the existing master key. Read in-process by the model proxy (see #4); there is intentionally no HTTP route that returns a key's plaintext.
4. **Managed model proxy + per-surface model assignments.** The desktop fetches `/v1/models/config` at session start to learn which (provider, model) pair to use for each surface (`live`, `guidance`, `audit`, `ask`), and routes every LLM call through `/v1/proxy/<provider>`. The proxy reveals the upstream key from `provider_keys` and forwards the request body verbatim. Admins edit assignments via `/admin/models-ui` (HTML form) or `PUT /admin/models/:surface` (JSON).
5. **Custom-mode storage, compilation, and sharing** under `/v1/modes/*` (install-auth-scoped) plus the unauthenticated `GET /v1/modes/preview/:share_token`. CRUD for user-authored coaching modes, the natural-language→rulebook **compiler** (`POST /v1/modes/compile`, Claude Opus 4.8), SSRF-hardened URL **ingestion** (`POST /v1/modes/ingest-url`, Haiku summarizer), and one-way subscribe-share (`/share`, `/subscribe/:token`, `/detach`). Compile + ingest reuse the same `ProviderKeyService` + proxy plumbing as #4 — no new key infra. Full detail in [CUSTOM_MODES.md](./CUSTOM_MODES.md); migration is `migrations/0008_custom_modes.sql`.
6. **Public downloads page** at `GET /downloads` (unauthenticated HTML). Renders version-pinned install links (GitHub Releases) for the macOS universal `.dmg` and Windows x64 `-setup.exe` (NSIS), derived from the current `min_version` — which the release checklist bumps to each new tag, so the page tracks the latest blessed build. `routes/downloads.ts`.

All admin routes are bearer-gated by `ADMIN_TOKEN`. Telemetry ingest and the proxy have no bearer auth — both are scoped by `install_id` (UUID) and rate-limited per install. The `/v1/modes/*` routes (except the public preview) sit behind the per-install auth middleware in `lib/install_auth.ts`.

---

## Local development

```bash
pnpm backend:dev
```

Runs `tsx watch src/server.ts` on port 8787. SQLite lives at `services/backend/data/discovery.db`. Migrations run on every boot.

The desktop app talks to `http://localhost:8787` unless `NUGGET_TELEMETRY_URL` is set when it compiles.

To exercise a local `pnpm backend:dev` instead of the deployed backend:

```bash
NUGGET_TELEMETRY_URL="http://localhost:8787" pnpm dev
```

Setting `NUGGET_TELEMETRY_URL=""` (empty string) disables the telemetry client entirely.

For release builds, the same compile-time env var works — typically pinned in CI when a CI pipeline lands.

---

## Required environment variables

Validated by `services/backend/src/config.ts` (Zod). The server fails to boot if any required var is missing or wrong-length.

| Var | Required | What it's for |
|---|---|---|
| `SESSION_SECRET` | yes | JWT signing for desktop sessions. ≥ 32 chars. |
| `ARTIFACT_ENCRYPTION_KEY` | yes | AES-256 master key (base64, 32 bytes). Encrypts `shared_artifacts` ciphertext **and** `provider_keys` ciphertext. Rotating this invalidates both — acceptable for v1; revisit when stakes are higher. |
| `ADMIN_TOKEN` | yes | Bearer for `/admin/*`. ≥ 24 chars. |
| `DATABASE_URL` | no, defaults to `./data/discovery.db` | SQLite file path. On Fly we override to `/data/discovery.db` (mounted volume). |
| `RESEND_API_KEY` | yes in production | Outbound email. Required for magic-link delivery. Local dev leaves it unset and falls back to `ConsoleMailer` (logs payloads instead of sending). The production Fly app has this set and the `nugget.rocks` domain is verified in Resend. Beta-invite *activation codes* are still emailed manually from `/admin/invites-ui` — that flow could be automated against this same mailer when desired. |
| `NUGGET_PROXY_SECRET` | no | HMAC envelope shared secret. When set, every `/v1/proxy/*` call must carry a matching `X-Nugget-Sig` + `X-Nugget-Ts`. Same value is baked into release-build desktops at compile time. Leave unset for dogfood. ≥ 32 chars. |
| `ANTHROPIC_API_KEY` | no | Stored as the `anthropic` provider key at every boot, overriding one set through the admin UI. |
| `BIND_HOST` | no | Network interface to listen on. Unset with `NODE_ENV=development` means local mode: loopback only, no activation. Any value turns activation on. Production ignores local mode. |
| `DEEPGRAM_GRANT_KEY` | for transcription | Dedicated Deepgram key used solely to mint short-lived grant tokens at `/v1/deepgram/token` (Deepgram token-based auth). Must be **Member-or-higher** — the grant endpoint rejects Default/usage-only keys. Kept separate from the `provider_keys` `deepgram` key (set via `/admin/keys/deepgram`) that the legacy `/deepgram/key` endpoint serves, so this higher-privilege key never reaches a desktop. When unset, `/v1/deepgram/token` returns `503`; the legacy key path is unaffected. |
| `SPEECHMATICS_API_KEY` | no | Speechmatics org API key used solely to mint short-lived RT JWTs at `/v1/speechmatics/token` (diarization migration — `docs/superpowers/specs/2026-07-14-diarization-speechmatics-design.md`). Never returned to clients. When unset, the endpoint returns `503` and desktops stay on / fall back to Deepgram. Self-service accounts mint EU-region tokens only. |
| `APP_BASE_URL`, `WEB_BASE_URL` | no, dev defaults provided | CORS allowlist + magic-link URL composition. |
| `GOOGLE_OAUTH_CLIENT_ID` | no (**all-or-none**) | Google OAuth **Web** client id for the Calendar integration. Must be set together with the secret **and** token key, or the server refuses to boot (no half-configured state). Unset → `/v1/integrations/google/*` are not mounted and the feature is off. |
| `GOOGLE_OAUTH_CLIENT_SECRET` | no (**all-or-none**) | Matching OAuth client secret. |
| `GOOGLE_OAUTH_REDIRECT_URL` | no, defaults to the local callback | Authorized redirect URI registered on the OAuth client. Defaults to `http://localhost:8787/v1/integrations/google/callback`; override when deployed. |
| `GOOGLE_TOKEN_ENCRYPTION_KEY` | no (**all-or-none**) | Dedicated base64 32-byte key encrypting stored Google refresh tokens, **separate** from `ARTIFACT_ENCRYPTION_KEY` (key separation — an artifact-key compromise must not also expose calendar access). |
| `MAGIC_LINK_TTL_MINUTES`, `INVITE_TOKEN_TTL_HOURS`, `FROM_EMAIL`, `NODE_ENV`, `PORT` | no | Sensible defaults. |

Generators:

```bash
node -e "console.log(require('crypto').randomBytes(48).toString('base64'))"      # SESSION_SECRET
node -e "console.log(require('crypto').randomBytes(32).toString('base64'))"      # ARTIFACT_ENCRYPTION_KEY
node -e "console.log(require('crypto').randomBytes(32).toString('base64url'))"   # ADMIN_TOKEN
```

---

## Deploying to Fly.io

The repo ships a working `fly.toml` (`app = "discovery-backend"`, region `iad`, 256MB shared-CPU VM, persistent volume `discovery_data` mounted at `/data`, auto-stop, health check on `GET /health`). First-time stand-up:

```bash
brew install flyctl
fly auth signup           # or: fly auth login

cd services/backend
fly apps create discovery-backend
fly volumes create discovery_data --region iad --size 1

fly secrets set \
  SESSION_SECRET="$(node -e "console.log(require('crypto').randomBytes(48).toString('base64'))")" \
  ARTIFACT_ENCRYPTION_KEY="$(node -e "console.log(require('crypto').randomBytes(32).toString('base64'))")" \
  ADMIN_TOKEN="$(node -e "console.log(require('crypto').randomBytes(32).toString('base64url'))")" \
  RESEND_API_KEY="re_xxxxxxxxxxxxxxx" \
  APP_BASE_URL="https://your-backend.example" \
  WEB_BASE_URL="https://your-backend.example"

fly deploy
```

Save the generated `ADMIN_TOKEN` — you'll need it to read metrics or rotate keys.

**Wiring Resend.** Before setting `RESEND_API_KEY`, verify the sending domain in Resend (dashboard → Domains → Add your domain). It returns 3 DNS records (SPF + DKIM + DMARC) to add on the Cloudflare zone — keep them **DNS-only** (gray cloud), since proxied records break mail auth. Then create an API key scoped to the verified domain (dashboard → API Keys → `Sending access`) and paste it into the secret above. Without this the backend boots fine but logs `RESEND_API_KEY not set — falling back to ConsoleMailer (dev only)` and the marketing-site request-access form returns 200 without ever sending mail.

## Google Calendar OAuth setup

Powers the opt-in pre-meeting reminders (`/v1/integrations/google/*`). Token stored backend-side, encrypted with a dedicated key; calendar reads are proxied, never stored. See `docs/DECISIONS.md` (2026-07-02) for the design rationale. One-time console setup (on the `jean@nugget.rocks` Workspace):

1. Google Cloud Console → create/choose a project → **enable the Google Calendar API**.
2. **OAuth consent screen** → User type **External** (not Internal — testers are external Google accounts). App name + support email; app homepage `https://your-site.example`; **privacy policy URL** (required for the sensitive scope); authorized domain `nugget.rocks` (verify ownership); add scope `.../auth/calendar.events.readonly`. **Publish → Production** and accept the unverified state (any user can then connect with a one-time warning, ~100-user cap, no 7-day token expiry). Submit for verification in parallel to drop the warning + cap.
3. **Credentials → Create OAuth client ID → Web application.** Authorized redirect URI = `https://your-backend.example/v1/integrations/google/callback` (must equal `GOOGLE_OAUTH_REDIRECT_URL`). Copy the client id + secret.
4. Generate the dedicated token key and set all three secrets:
   ```bash
   openssl rand -base64 32   # → GOOGLE_TOKEN_ENCRYPTION_KEY
   fly secrets set -a discovery-backend \
     GOOGLE_OAUTH_CLIENT_ID="…" GOOGLE_OAUTH_CLIENT_SECRET="…" GOOGLE_TOKEN_ENCRYPTION_KEY="…"
   ```
   Setting only some of the three fails boot on purpose. Kill switch: per-user `POST /v1/integrations/google/disconnect` revokes at Google + deletes the row; an admin revoke-all is a follow-up.

Smoke test:

```bash
curl https://your-backend.example/health
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://your-backend.example/admin/metrics.json
```

Subsequent deploys are just `fly deploy` from `services/backend/`. Migrations apply automatically on boot via `runMigrations(db)` in `server.ts`.

Cost at dogfooding scale: ~$0–5/month (auto-stop VM, 1 GB volume). Fly requires a credit card on file even for free-tier.

---

## Admin operations

All examples below assume `ADMIN_TOKEN` is exported in your shell.

### View metrics

**Browser (recommended for non-technical viewers):**

1. Visit `https://your-backend.example/admin/login`.
2. Paste the `ADMIN_TOKEN` once. A signed `HttpOnly` cookie is set with a 7-day TTL — bookmark `https://your-backend.example/admin/metrics` and just click it from then on.
3. The dashboard renders DAU/WAU/MAU, sessions/day, audio-layout breakdown by OS (the validation signal for the Windows `eCommunications` loopback fix), audit success + p50/p95 timing by model, top provider error codes, and the last 200 raw events. A "Sign out" link in the header clears the cookie.

To grant a viewer access (e.g. a non-technical cofounder), share the `ADMIN_TOKEN` over a secure channel (1Password, Signal). They paste it into the login form once. **Note:** today's token grants full admin (read metrics + rotate provider keys + delete keys). If they shouldn't have key-rotation power, rotate the token if their access goes bad: `fly secrets set ADMIN_TOKEN=...`.

**Curl / scripts:** the existing bearer-header flow still works unchanged.

```bash
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://your-backend.example/admin/metrics.json
```

The dashboard also has a **Custom modes** page (`/admin/custom-modes`, `.json`) — authored modes + imported subscriptions with owner email, rule count, and share links — and a **Retention** page (below).

### Retention metrics

`/admin/retention` (HTML) / `/admin/retention.json` is a cohort-retention view derived **entirely from existing telemetry** — no new event types. Definitions (also shown in the page's "Definitions" disclosure):

- **Universe** — who's counted: installs that **redeemed an invite** (which is what mints an `install_id`) **and launched an official release build** with metrics on. Never-redeemed invitees emit no telemetry (no install_id) so they're absent; dev/local builds don't emit; installs whose only event is `metrics_opt_out` are excluded (they'd otherwise read as permanent non-retainers). Cohorts are anchored on the first `app_launched` / `session_started` per install.
- **Cohort** — installs whose first launch fell in the same week, anchored to that week's Monday (UTC).
- **Wn (week offset)** — weeks since the cohort's *own* first launch (W0 = days 0–7, W1 = 7–14, …), not calendar weeks.
- **Retention cell** — % of the cohort that ran ≥1 `session_started` (a live call or file replay — actual use, not just opening the app) in that week offset. `·` = the window hasn't elapsed yet for that cohort.
- **Headline W1 / W2 / W4** — aggregate retention at that week across all cohorts old enough to be eligible (a cohort must be ≥ N weeks old to count toward WN); the "eligible" count is the denominator.
- **Stickiness (DAU/MAU)** — distinct installs active (any event) in the last 24h ÷ last 30 days.
- **Excluded internal accounts** — founder/team emails, hardcoded in `INTERNAL_EMAILS` in `services/backend/src/routes/admin.ts`, resolved to install_ids via `install_allowlist` and filtered from **every** number on the page. The page banner lists exactly which emails are excluded and how many installs matched. To change the list, edit that constant (or promote it to an admin-managed list when it grows).
- **Small-N caveat** — at dogfooding scale one install swings a cohort by double digits; always read the `size` column. Cohort sizes are shown for this reason.

**How the grid scales over time (design decisions):**

- **Columns auto-grow, never pre-allocated.** The grid only renders week-offset columns that some cohort has actually aged into (min 4), so it stays compact early and widens as cohorts mature — capped at the `weeks` window.
- **Offsets are relative, not calendar dates — on purpose.** `Wn` is "weeks since *that* cohort's first launch", which is what makes cohorts comparable; a single column can't be one absolute date. The absolute window is available per cell on hover (`title`).
- **Horizontal scroll with pinned columns.** The week columns scroll inside an `overflow-x` container while the cohort + size columns stay stuck to the left, so the grid never blows out the page width.
- **Query-param window, no redeploy.** `?weeks=N` widens the column window (default `12`, max `52`); `?cohorts=N` caps rows newest-first (default `26`, max `200`). Defaults/caps are the `RETENTION_*` constants in `admin.ts`. A "show all" link appears when cohorts are truncated.
- **Future, if it gets long:** roll older weekly cohorts up into monthly buckets (`?period=month`). Not built yet — weekly is fine until there are many months of cohorts.

### Set or rotate a provider key

```bash
curl -X PUT https://your-backend.example/admin/keys/anthropic \
  -H "Authorization: Bearer $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"value":"sk-ant-..."}'
```

Allowed providers: `anthropic`, `openai`, `deepgram`, `deepseek`, `google`. The same `PUT` works for both initial set and rotation — `rotated_at` gets stamped on every overwrite.

### List keys (metadata only — never plaintext)

```bash
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://your-backend.example/admin/keys
```

### Forget a key

```bash
curl -X DELETE -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://your-backend.example/admin/keys/anthropic
```

### Configure which model is used for each surface

**Browser:** sign in at `/admin/login`, then visit `/admin/models-ui`. One row per surface (`live`, `guidance`, `audit`, `ask`); pick the upstream provider from the dropdown and type the exact model id. Save. Edits take effect on the next session start in any running desktop client (the desktop refreshes the config with a 60s in-process TTL).

**Curl:**

```bash
# read current assignments + the allowed surface/provider lists
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://your-backend.example/admin/models

# point the live coach at Haiku 4.6 instead
curl -X PUT https://your-backend.example/admin/models/live \
  -H "Authorization: Bearer $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"provider":"anthropic","model":"claude-haiku-4-6"}'
```

Surfaces:
- `live` — 12s coach loop (Haiku-class). Plan suggestions and email drafts piggyback on this.
- `guidance` — 15s side-panel cards (Sonnet-class).
- `audit` — post-call methodology audit. Anthropic or DeepSeek.
- `ask` — user-driven session Q&A.

Allowed providers: `anthropic`, `openai`, `deepseek`, `google`. The corresponding key must be set under `/admin/keys/<provider>` first; otherwise the proxy returns `503 provider_key_missing`.

### Issue an invite

Only needed when the backend is shared with other people. Local mode skips activation.

Each beta tester gets a one-time activation code bound to an email. They paste the code on first launch; the desktop calls `/v1/activate` and stores the resulting auth token in the OS keychain. Sharing the binary doesn't share access — the recipient has no code, and the redeemed token doesn't follow a copied app data folder.

**Browser:** sign in at `/admin/login`, then visit `/admin/invites-ui`. Type the tester's email + an optional note, hit "Create invite". The activation code appears in the table; copy it and email it to the tester. Codes expire after 14 days. Five wrong attempts on a single code locks it.

**Curl:**

```bash
# create an invite
curl -X POST https://your-backend.example/admin/invites \
  -H "Authorization: Bearer $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"email":"tester@example.com","note":"early YC F25 tester"}'

# list invites + redemption status
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://your-backend.example/admin/invites
```

**Revoking a tester's access** is one click on the existing `/admin/installs-ui` row — flip status to `revoked` and the next proxy call from their desktop returns 401 (token revoked) → activation gate reappears.

**Resend integration is deferred.** Today the admin emails the activation code manually from the `/admin/invites-ui` page. Wiring `/admin/invites` to send via Resend is a future refactor; doesn't block beta.

### Inspect raw telemetry rows

```bash
fly ssh console -C "sqlite3 /data/discovery.db 'SELECT event_type, COUNT(*) FROM telemetry_events GROUP BY event_type'"
```

The bearer-token routes give better day-to-day visibility; SSH is the escape hatch.

### Wipe the metrics dashboard

There is intentionally no HTTP route that deletes telemetry — the dashboard at `/admin/metrics` is a render over the `telemetry_events` table, so clearing rows on the Fly volume empties the dashboard on the next refresh. Useful before a public launch to drop accumulated dogfooding noise without touching `provider_keys` or the auth scaffold.

```bash
# nuke everything
fly ssh console -C "sqlite3 /data/discovery.db 'DELETE FROM telemetry_events; VACUUM;'"

# wipe only events older than a cutoff (unix-epoch ms — match the schema)
fly ssh console -C "sqlite3 /data/discovery.db \"DELETE FROM telemetry_events WHERE server_ts < 1735689600000\""

# drop a single install (e.g. your own dev UUID, copied from the recent-events table on the dashboard)
fly ssh console -C "sqlite3 /data/discovery.db \"DELETE FROM telemetry_events WHERE install_id = '<uuid>'\""
```

Don't `DROP TABLE` — the schema is recreated on boot by `runMigrations()`, but a dropped index won't come back unless the migration re-runs. Plain `DELETE` is safe.

For a full reset (telemetry **and** provider keys, e.g. spinning up a clean staging env), destroy and recreate the Fly volume instead — `fly volumes destroy <id> && fly volumes create discovery_data --region iad --size 1 && fly deploy`. Migrations rebuild empty tables on the next boot; you'll need to re-`PUT` provider keys after.

---

## Privacy posture

The backend stores **only** what's listed below. Anything outside this list is a bug.

- `shared_artifacts.ciphertext` — explicitly-shared scorecards (and optionally transcripts) that the user clicked "share" on. Encrypted with the master key. Empty in practice today (the desktop share client is stubbed).
- `telemetry_events.attrs_json` — numeric counters, enums, and short snake_case error codes. The desktop `Event` enum has no `String` content fields by construction (see `apps/desktop/src-tauri/src/telemetry/events.rs`); the Zod schema in `routes/telemetry.ts` is the second line of defense.
- `provider_keys.ciphertext` — server-held provider API keys, encrypted with the master key. Set only via `PUT /admin/keys/:provider`.
- `users` / `sessions` / `workspaces` / `magic_links` / `invites` — the existing auth + sharing scaffold. Email and a JWT session, nothing else.

The backend never stores raw transcripts, audit text, nudge content, prompts, or model output. TLS is enforced everywhere by `fly.toml`'s `force_https = true`.

---

## Model proxy — how it works

`POST /v1/proxy/:provider` forwards the desktop's request body verbatim to the upstream provider. The desktop sends:

- `X-Install-Id: <uuid>` — anonymous install identifier; used for rate limiting (120 req/min refilled at 2/sec).
- `X-Nugget-Model: <model>` — Gemini only, since Gemini's REST shape puts the model in the URL path.
- The same JSON body the desktop would have sent direct (Anthropic `/v1/messages`, OpenAI / DeepSeek `/v1/chat/completions`, Gemini `:generateContent`).

The proxy injects the upstream auth header from `ProviderKeyService.reveal()` and streams the response back unchanged. Anthropic `cache_control` blocks pass through verbatim, so prompt caching is preserved — and because every install hits with the same backend-held key, the cache hit rate should improve vs. the old per-install BYO-key model.

`GET /v1/models/config` returns the current per-surface (provider, model) assignments. Public — no auth — because the assignments themselves aren't sensitive; only the upstream keys are, and those never leave the server.

### Trust model

The proxy is **not** bearer-authenticated today. Trust is install-id + rate limit, matching the telemetry channel. Anyone with a Nugget binary can hit it; the rate limit caps blast radius. If a runaway client appears, kill it via:

```bash
# evict a single install from the in-memory rate-limit bucket — restart the
# Fly machine to clear all buckets:
fly apps restart discovery-backend
```

A future hardening step is per-install signed envelopes (HMAC over a baked shared secret + timestamp). Tracked alongside the public-distribution gate in `docs/ROADMAP.md`.

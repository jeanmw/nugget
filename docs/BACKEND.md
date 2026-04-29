# Backend

The Hono service in `services/backend/` handles four things today:

1. **Magic-link auth + workspace invites + shared-artifact storage** (originally for the cloud-share path; gated by login, currently unused by the desktop client — `share/mod.rs` stubs are still `unimplemented!()`).
2. **Anonymous metrics-only telemetry** ingested at `POST /telemetry/events` with strict allow-listed event types. Aggregations are exposed at `GET /admin/metrics` (HTML) / `GET /admin/metrics.json` for the admin/owner.
3. **Admin-managed provider API key store** at `PUT/DELETE /admin/keys/:provider`, encrypted at rest with the existing master key. Read in-process by the model proxy (see #4); there is intentionally no HTTP route that returns a key's plaintext.
4. **Managed model proxy + per-surface model assignments.** The desktop fetches `/v1/models/config` at session start to learn which (provider, model) pair to use for each surface (`live`, `guidance`, `audit`, `ask`), and routes every LLM call through `/v1/proxy/<provider>`. The proxy reveals the upstream key from `provider_keys` and forwards the request body verbatim. Admins edit assignments via `/admin/models-ui` (HTML form) or `PUT /admin/models/:surface` (JSON).

All admin routes are bearer-gated by `ADMIN_TOKEN`. Telemetry ingest and the proxy have no bearer auth — both are scoped by `install_id` (UUID) and rate-limited per install.

---

## Local development

```bash
pnpm backend:dev
```

Runs `tsx watch src/server.ts` on port 8787. SQLite lives at `services/backend/data/discovery.db`. Migrations run on every boot.

The desktop app's telemetry client falls back to **the live Fly URL** (`https://discovery-backend.fly.dev`) when `DISCOVERY_TELEMETRY_URL` isn't set at compile time, so dogfooding sessions land in the same telemetry stream as distributable builds without any per-shell config.

To exercise a local `pnpm backend:dev` instead of the deployed backend:

```bash
DISCOVERY_TELEMETRY_URL="http://localhost:8787" pnpm dev
```

Setting `DISCOVERY_TELEMETRY_URL=""` (empty string) disables the telemetry client entirely.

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
| `RESEND_API_KEY` | no | Magic-link email delivery. Leave unset to fall back to the console mailer. Not needed for telemetry or admin-keys flows. |
| `APP_BASE_URL`, `WEB_BASE_URL` | no, dev defaults provided | CORS allowlist + magic-link URL composition. |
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
  APP_BASE_URL="https://discovery-backend.fly.dev" \
  WEB_BASE_URL="https://discovery-backend.fly.dev"

fly deploy
```

Save the generated `ADMIN_TOKEN` — you'll need it to read metrics or rotate keys.

Smoke test:

```bash
curl https://discovery-backend.fly.dev/health
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://discovery-backend.fly.dev/admin/metrics.json
```

Subsequent deploys are just `fly deploy` from `services/backend/`. Migrations apply automatically on boot via `runMigrations(db)` in `server.ts`.

Cost at dogfooding scale: ~$0–5/month (auto-stop VM, 1 GB volume). Fly requires a credit card on file even for free-tier.

---

## Admin operations

All examples below assume `ADMIN_TOKEN` is exported in your shell.

### View metrics

**Browser (recommended for non-technical viewers):**

1. Visit `https://discovery-backend.fly.dev/admin/login`.
2. Paste the `ADMIN_TOKEN` once. A signed `HttpOnly` cookie is set with a 7-day TTL — bookmark `https://discovery-backend.fly.dev/admin/metrics` and just click it from then on.
3. The dashboard renders DAU/WAU/MAU, sessions/day, audio-layout breakdown by OS (the validation signal for the Windows `eCommunications` loopback fix), audit success + p50/p95 timing by model, top provider error codes, and the last 200 raw events. A "Sign out" link in the header clears the cookie.

To grant a viewer access (e.g. a non-technical cofounder), share the `ADMIN_TOKEN` over a secure channel (1Password, Signal). They paste it into the login form once. **Note:** today's token grants full admin (read metrics + rotate provider keys + delete keys). If they shouldn't have key-rotation power, rotate the token if their access goes bad: `fly secrets set ADMIN_TOKEN=...`.

**Curl / scripts:** the existing bearer-header flow still works unchanged.

```bash
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://discovery-backend.fly.dev/admin/metrics.json
```

### Set or rotate a provider key

```bash
curl -X PUT https://discovery-backend.fly.dev/admin/keys/anthropic \
  -H "Authorization: Bearer $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"value":"sk-ant-..."}'
```

Allowed providers: `anthropic`, `openai`, `deepgram`, `deepseek`, `google`. The same `PUT` works for both initial set and rotation — `rotated_at` gets stamped on every overwrite.

### List keys (metadata only — never plaintext)

```bash
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://discovery-backend.fly.dev/admin/keys
```

### Forget a key

```bash
curl -X DELETE -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://discovery-backend.fly.dev/admin/keys/anthropic
```

### Configure which model is used for each surface

**Browser:** sign in at `/admin/login`, then visit `/admin/models-ui`. One row per surface (`live`, `guidance`, `audit`, `ask`); pick the upstream provider from the dropdown and type the exact model id. Save. Edits take effect on the next session start in any running desktop client (the desktop refreshes the config with a 60s in-process TTL).

**Curl:**

```bash
# read current assignments + the allowed surface/provider lists
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://discovery-backend.fly.dev/admin/models

# point the live coach at Haiku 4.6 instead
curl -X PUT https://discovery-backend.fly.dev/admin/models/live \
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
- `X-Discovery-Model: <model>` — Gemini only, since Gemini's REST shape puts the model in the URL path.
- The same JSON body the desktop would have sent direct (Anthropic `/v1/messages`, OpenAI / DeepSeek `/v1/chat/completions`, Gemini `:generateContent`).

The proxy injects the upstream auth header from `ProviderKeyService.reveal()` and streams the response back unchanged. Anthropic `cache_control` blocks pass through verbatim, so prompt caching is preserved — and because every install hits with the same backend-held key, the cache hit rate should improve vs. the old per-install BYO-key model.

`GET /v1/models/config` returns the current per-surface (provider, model) assignments. Public — no auth — because the assignments themselves aren't sensitive; only the upstream keys are, and those never leave the server.

### Trust model

The proxy is **not** bearer-authenticated today. Trust is install-id + rate limit, matching the telemetry channel. Anyone with a Discovery binary can hit it; the rate limit caps blast radius. If a runaway client appears, kill it via:

```bash
# evict a single install from the in-memory rate-limit bucket — restart the
# Fly machine to clear all buckets:
fly apps restart discovery-backend
```

A future hardening step is per-install signed envelopes (HMAC over a baked shared secret + timestamp). Tracked alongside the public-distribution gate in `docs/ROADMAP.md`.

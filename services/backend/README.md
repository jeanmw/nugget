# @discovery/backend

Thin backend for Discovery. Handles magic-link auth, workspace membership,
email invites, and encrypted shared-artifact storage. **Never** stores raw
audio or unshared transcripts — see `docs/DECISIONS.md` at the repo root for
the full threat model and scope rationale.

## Running locally

```bash
cp .env.example .env
# Fill in SESSION_SECRET and ARTIFACT_ENCRYPTION_KEY — instructions in the file.
# RESEND_API_KEY is optional in dev; leave it empty to use the console mailer
# which just logs the magic link.

pnpm install           # from the repo root
pnpm --filter @discovery/backend dev
# or, from the repo root:
pnpm backend:dev
```

The service listens on `http://localhost:8787` by default. Health check:
`GET /health`.

## Scripts

| Script        | Purpose                                           |
| ------------- | ------------------------------------------------- |
| `dev`         | tsx watch mode                                    |
| `build`       | `tsc` to `dist/`                                  |
| `start`       | run the built JS                                  |
| `migrate`     | run pending SQL migrations against `DATABASE_URL` |
| `typecheck`   | `tsc --noEmit`                                    |
| `lint`        | eslint                                            |
| `test`        | vitest                                            |

## Routes

- `GET  /health`
- `POST /auth/magic-link`
- `GET  /auth/verify?token=...`
- `GET  /workspaces/me`
- `POST /workspaces/invites`
- `GET  /workspaces/invites`
- `DELETE /workspaces/invites/:id`
- `GET  /workspaces/members`
- `POST /artifacts`
- `GET  /artifacts/:id`
- `DELETE /artifacts/:id`

All routes except `/health`, `/auth/*` require `Authorization: Bearer <token>`.

## Deployment

See `Dockerfile` and `fly.toml`. The SQLite file lives at `DATABASE_URL` —
in Fly we mount a persistent volume at `/data` and point it there.

# Security

## Report a vulnerability

Please do not open a public issue. Use **Report a vulnerability** on the repository's Security tab. This is a volunteer-run project, so response times vary.

## Know before you run it

- **The local database is not encrypted.** Transcripts, nudges, and reports are plain text in SQLite. Use full-disk encryption.
- **The backend holds your provider API keys.** They are encrypted in its database with `ARTIFACT_ENCRYPTION_KEY`. Anyone with `ADMIN_TOKEN` can administer the backend, so use a strong value and serve it only over HTTPS if it is reachable from the internet.
- **Request signing is optional.** When `NUGGET_PROXY_SECRET` is unset, the proxy accepts unsigned requests, although activation is still checked. Set it on any public deployment.
- **Never commit** `.env` files, API keys, or real call data.

-- Install allowlist + minimum-version pin.
--
-- The proxy already accepts every request with a UUID install_id; this
-- migration adds the gates needed for invite-only beta and emergency
-- build revocation:
--   1. install_allowlist — installs are admitted explicitly by an admin
--      (status = 'active') or kicked off without revoking anyone else
--      (status = 'revoked').
--   2. min_version — single-row table holding the lowest desktop
--      version the proxy will serve. Bumping this value rotates every
--      live build below it into "please update" mode without any
--      desktop-side change.
--
-- Both tables are intentionally small and admin-managed — there is no
-- self-service signup. The desktop never writes to either table.

CREATE TABLE IF NOT EXISTS install_allowlist (
  install_id   TEXT PRIMARY KEY,
  status       TEXT NOT NULL CHECK (status IN ('active', 'revoked')),
  note         TEXT,
  added_at     INTEGER NOT NULL,
  revoked_at   INTEGER
);

CREATE INDEX IF NOT EXISTS idx_install_allowlist_status ON install_allowlist (status);

CREATE TABLE IF NOT EXISTS min_version (
  k           TEXT PRIMARY KEY CHECK (k = 'min'),
  value       TEXT NOT NULL,
  updated_at  INTEGER NOT NULL
);

-- Seed with 0.0.0 so the gate is permissive until an admin sets a real
-- floor. The desktop already sends X-Discovery-Version on every proxy
-- call; flipping this from 0.0.0 → e.g. 0.2.0 is the kill-switch.
INSERT OR IGNORE INTO min_version (k, value, updated_at) VALUES
  ('min', '0.0.0', strftime('%s','now') * 1000);

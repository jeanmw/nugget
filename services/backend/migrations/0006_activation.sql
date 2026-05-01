-- Per-user activation flow.
--
-- Replaces the dogfood-era pattern of "tester pastes their
-- self-generated install_id into /admin/installs-ui" with a proper
-- email-bound activation:
--   1. Admin creates an invite for an email → backend mints a 24-char
--      activation code, persisted in `activation_codes`, displayed in
--      /admin/invites-ui for the admin to email.
--   2. On first launch the desktop prompts for email + code, calls
--      POST /v1/activate. The backend validates the code, mints a UUID
--      install_id and a 32-byte hex auth_token, inserts the install
--      into `install_allowlist` with the email and the SHA-256 of the
--      token, then marks the code redeemed.
--   3. The desktop stores the auth_token in the OS keychain (macOS
--      Keychain / Windows Credential Manager) — copying the app data
--      directory does NOT carry the token, so the binary is useless to
--      anyone the admin hasn't activated.
--
-- The X-Install-Id-only path (current dogfood) keeps working for rows
-- created before this migration: they have NULL email + NULL token
-- hash, and the proxy admits them based on the existing allowlist
-- semantics. New rows created via /v1/activate require both
-- X-Install-Id AND a matching Authorization: Bearer <token>.

CREATE TABLE IF NOT EXISTS activation_codes (
  code               TEXT PRIMARY KEY,
  email              TEXT NOT NULL,
  created_at         INTEGER NOT NULL,
  expires_at         INTEGER NOT NULL,
  redeemed_at        INTEGER,
  redeemed_install_id TEXT,
  attempts           INTEGER NOT NULL DEFAULT 0,
  note               TEXT
);

CREATE INDEX IF NOT EXISTS idx_activation_codes_email ON activation_codes (email);

-- Extend install_allowlist with the activation-bound columns. SQLite
-- doesn't support multi-column ALTER TABLE in one statement.

ALTER TABLE install_allowlist ADD COLUMN email TEXT;
ALTER TABLE install_allowlist ADD COLUMN auth_token_hash TEXT;
ALTER TABLE install_allowlist ADD COLUMN auth_token_revoked_at INTEGER;
ALTER TABLE install_allowlist ADD COLUMN activated_at INTEGER;

CREATE INDEX IF NOT EXISTS idx_install_allowlist_token ON install_allowlist (auth_token_hash);
CREATE INDEX IF NOT EXISTS idx_install_allowlist_email ON install_allowlist (email);

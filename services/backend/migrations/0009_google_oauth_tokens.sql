-- Per-install Google OAuth refresh tokens for the Calendar integration.
-- Encrypted at rest with a DEDICATED master key (GOOGLE_TOKEN_ENCRYPTION_KEY),
-- kept separate from ARTIFACT_ENCRYPTION_KEY so a compromise of the artifact
-- key does not also expose calendar access (key separation). Only the
-- long-lived refresh token is stored; access tokens are minted on demand and
-- never persisted, and calendar event data is proxied through, never stored.
-- The row is deleted (and the token revoked at Google) on disconnect.

CREATE TABLE IF NOT EXISTS google_oauth_tokens (
  install_id    TEXT PRIMARY KEY,
  nonce         BLOB NOT NULL,
  ciphertext    BLOB NOT NULL,
  scope         TEXT,
  google_email  TEXT,
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER
);

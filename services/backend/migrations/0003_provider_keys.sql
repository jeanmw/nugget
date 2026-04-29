-- Server-held provider API keys. Encrypted at rest with the existing
-- ARTIFACT_ENCRYPTION_KEY master key (rotating that secret invalidates
-- both shared_artifacts and provider_keys at once — acceptable: the
-- one-shot reset cost is lower than juggling two long-lived master
-- keys). The key value is never returned through any HTTP route — admin
-- surfaces only ever see metadata and the proxy reads via the
-- ProviderKeyService directly.

CREATE TABLE IF NOT EXISTS provider_keys (
  provider      TEXT PRIMARY KEY,
  nonce         BLOB NOT NULL,
  ciphertext    BLOB NOT NULL,
  created_at    INTEGER NOT NULL,
  rotated_at    INTEGER,
  last_used_at  INTEGER
);

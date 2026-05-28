-- Custom modes authored by users. Stored as opaque JSON in `payload`
-- (desktop owns the schema for the body via its Rust serde types) plus
-- top-level columns the backend actually needs to index or filter on.
--
-- Sharing model is subscribe-on-import (live one-way sync): author edits
-- propagate to subscribers automatically. share_token columns live on
-- the author's row; subscribed_to_mode_id + detached_at live on the
-- subscriber's row. Same table; rows are distinguished by which set of
-- columns is populated.

CREATE TABLE IF NOT EXISTS custom_modes (
  id                     TEXT PRIMARY KEY,
  install_id             TEXT NOT NULL,
  slug                   TEXT NOT NULL,
  label                  TEXT NOT NULL,
  payload                TEXT NOT NULL,

  share_token            TEXT UNIQUE,
  share_created_at       INTEGER,
  share_revoked_at       INTEGER,
  subscribed_to_mode_id  TEXT,
  subscribed_at          INTEGER,
  detached_at            INTEGER,

  version                INTEGER NOT NULL DEFAULT 1,
  created_at             INTEGER NOT NULL,
  updated_at             INTEGER NOT NULL,
  deleted_at             INTEGER,

  UNIQUE(install_id, slug)
);

CREATE INDEX IF NOT EXISTS idx_custom_modes_install
  ON custom_modes(install_id)
  WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_custom_modes_share_token
  ON custom_modes(share_token)
  WHERE share_token IS NOT NULL AND share_revoked_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_custom_modes_subscriptions
  ON custom_modes(subscribed_to_mode_id)
  WHERE subscribed_to_mode_id IS NOT NULL AND detached_at IS NULL;

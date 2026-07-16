-- User-authored practice personas (Practice Mode Pass 2). Stored as
-- opaque JSON in `payload` (the desktop owns the body schema via its
-- Rust PracticePersona serde type) plus the columns the backend needs
-- to index on. Deliberately a separate table from custom_modes: a
-- persona describes how a roleplay counterpart BEHAVES, a mode
-- describes what a coach FLAGS — and anything in custom_modes becomes
-- a live-selector swap candidate on real calls. No sharing model in
-- v1 (personas are personal rehearsal targets).

CREATE TABLE IF NOT EXISTS practice_personas (
  id          TEXT PRIMARY KEY,
  install_id  TEXT NOT NULL,
  label       TEXT NOT NULL,
  payload     TEXT NOT NULL,

  version     INTEGER NOT NULL DEFAULT 1,
  created_at  INTEGER NOT NULL,
  updated_at  INTEGER NOT NULL,
  deleted_at  INTEGER
);

CREATE INDEX IF NOT EXISTS idx_practice_personas_install
  ON practice_personas(install_id)
  WHERE deleted_at IS NULL;

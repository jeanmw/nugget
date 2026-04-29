-- Per-surface model assignments. The desktop app fetches these at
-- session start and routes every LLM call through /v1/proxy with the
-- assigned (provider, model). Admin edits via /admin/models. Defaults
-- mirror the historical desktop-side defaults so an empty table still
-- produces a working app.

CREATE TABLE IF NOT EXISTS surface_models (
  surface     TEXT PRIMARY KEY,
  provider    TEXT NOT NULL,
  model       TEXT NOT NULL,
  updated_at  INTEGER NOT NULL
);

INSERT OR IGNORE INTO surface_models (surface, provider, model, updated_at) VALUES
  ('live',     'anthropic', 'claude-haiku-4-5',  strftime('%s','now') * 1000),
  ('guidance', 'anthropic', 'claude-sonnet-4-6', strftime('%s','now') * 1000),
  ('audit',    'anthropic', 'claude-sonnet-4-6', strftime('%s','now') * 1000),
  ('ask',      'anthropic', 'claude-haiku-4-5',  strftime('%s','now') * 1000);

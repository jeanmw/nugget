-- Persisted backend error log. Hono's app.onError middleware writes one
-- row per unhandled exception so we get an admin-dashboard view of
-- 5xx-ish failures that doesn't expire when Fly rotates stdout logs.
--
-- Bounded retention: a periodic vacuum-style trim keeps the table from
-- growing unbounded under a sustained error condition (handled in the
-- service, not here).

CREATE TABLE IF NOT EXISTS backend_errors (
  id           TEXT    PRIMARY KEY,
  server_ts    INTEGER NOT NULL,                -- unix epoch ms
  method       TEXT    NOT NULL,
  path         TEXT    NOT NULL,
  status       INTEGER NOT NULL,                -- HTTP status returned (usually 500)
  err_class    TEXT    NOT NULL,                -- err.name / constructor name
  err_message  TEXT    NOT NULL,                -- first 500 chars of err.message; never request body
  err_stack    TEXT,                            -- first 4000 chars of err.stack; nullable
  install_id   TEXT                             -- if a known X-Install-Id header was on the request
);

CREATE INDEX IF NOT EXISTS idx_backend_errors_server_ts ON backend_errors(server_ts);
CREATE INDEX IF NOT EXISTS idx_backend_errors_path ON backend_errors(path);

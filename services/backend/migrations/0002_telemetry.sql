-- Anonymous metrics-only telemetry. No transcript / audit / nudge content
-- is ever inserted here; allow-listed event types and Zod-validated attrs
-- are enforced at the route layer.

CREATE TABLE IF NOT EXISTS telemetry_events (
  id           TEXT PRIMARY KEY,
  install_id   TEXT NOT NULL,
  event_type   TEXT NOT NULL,
  app_version  TEXT NOT NULL,
  os           TEXT NOT NULL CHECK (os IN ('macos', 'windows', 'linux')),
  os_version   TEXT,
  client_ts    INTEGER NOT NULL,
  server_ts    INTEGER NOT NULL,
  attrs_json   TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_telemetry_install_id ON telemetry_events (install_id);
CREATE INDEX IF NOT EXISTS idx_telemetry_event_type_server_ts ON telemetry_events (event_type, server_ts);
CREATE INDEX IF NOT EXISTS idx_telemetry_server_ts ON telemetry_events (server_ts);

-- Manual attribution for telemetry install_ids (dashboard-only).
--
-- The desktop stamps telemetry with `settings.privacy.install_id`, which
-- can diverge from the activation-minted install_id that carries the
-- email in `install_allowlist` (a tester who activated still shows "—"
-- on the metrics dashboard because their events arrive under the other
-- id). This table lets an admin bind such a stray telemetry install_id to
-- a human email so the Recent-events / provider-error / custom-mode
-- owner joins resolve it.
--
-- It is JOINED only by the admin dashboard's email resolution and grants
-- NO access: the proxy gate reads `install_allowlist`, never this table.
-- Kept separate from `install_allowlist` for exactly that reason —
-- attributing a telemetry id must not silently authorize it.
CREATE TABLE IF NOT EXISTS install_attribution (
  install_id  TEXT PRIMARY KEY,
  email       TEXT NOT NULL,
  note        TEXT,
  created_at  INTEGER NOT NULL,
  updated_at  INTEGER NOT NULL
);

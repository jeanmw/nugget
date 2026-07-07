-- Post-call classification surface (Pass 2 report routing): one small
-- LLM call per report generation that decides the report's frame.
-- Haiku-class default — admins can retune via /admin/models-ui.
INSERT OR IGNORE INTO surface_models (surface, provider, model, updated_at)
VALUES ('classify', 'anthropic', 'claude-haiku-4-5', strftime('%s','now') * 1000);

-- Practice-session counterpart brain (Practice Mode Pass 1): one
-- streaming call per committed user turn. Haiku 4.5 confirmed as the
-- counterpart over six spoken dogfood sessions (Pass-0 S5 verdict) --
-- also the cheapest+fastest candidate; revisit = admin surface swap.
INSERT OR IGNORE INTO surface_models (surface, provider, model, updated_at)
VALUES ('practice', 'anthropic', 'claude-haiku-4-5', strftime('%s','now') * 1000);

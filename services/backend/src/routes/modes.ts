import { Hono } from 'hono';
import { z } from 'zod';
import type { Logger } from '../logger.js';
import type { InstallAuthVariables } from '../lib/install_auth.js';
import type { CustomModeRow, CustomModeService } from '../services/custom_mode.service.js';

export interface ModesRouteDeps {
  customModes: CustomModeService;
  log: Logger;
}

const bodySchema = z.object({
  payload: z.record(z.unknown()),
  slug: z.string().min(1).optional(),
  label: z.string().min(1).optional(),
});

function stringField(obj: Record<string, unknown>, key: string): string | null {
  const v = obj[key];
  return typeof v === 'string' && v.trim().length > 0 ? v.trim() : null;
}

/// The wire shape is the desktop's CustomMode JSON. The desktop's
/// payload carries its own `id` / `slug` / `label` fields; the backend
/// row may have its own canonical id (matching when the desktop chose
/// one, generated when it didn't). We always stitch the row's `id`,
/// `slug`, `label`, and `version` over the payload before returning so
/// the client never sees a stale value on a slug-collision rename.
function modeBody(row: CustomModeRow): Record<string, unknown> {
  const base = (row.payload ?? {}) as Record<string, unknown>;
  return {
    ...base,
    id: row.id,
    slug: row.slug,
    label: row.label,
    version: row.version,
  };
}

export function createModesRoutes(
  deps: ModesRouteDeps,
): Hono<{ Variables: InstallAuthVariables }> {
  const { customModes, log } = deps;
  const app = new Hono<{ Variables: InstallAuthVariables }>();

  app.get('/', (c) => {
    const installId = c.get('installId');
    const rows = customModes.list(installId);
    return c.json({ modes: rows.map(modeBody) });
  });

  app.get('/:id', (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    const row = customModes.get(installId, id);
    if (!row) return c.json({ error: 'not_found' }, 404);
    return c.json(modeBody(row));
  });

  app.post('/', async (c) => {
    const installId = c.get('installId');
    let raw: unknown;
    try {
      raw = await c.req.json();
    } catch {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const parsed = bodySchema.safeParse(raw);
    if (!parsed.success) {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const { payload } = parsed.data;
    const slug = parsed.data.slug ?? stringField(payload, 'slug');
    const label = parsed.data.label ?? stringField(payload, 'label');
    if (!slug || !label) {
      return c.json({ error: 'missing_slug_or_label' }, 400);
    }

    const payloadId = stringField(payload, 'id');
    try {
      const row = customModes.create(installId, {
        id: payloadId ?? undefined,
        slug,
        label,
        payload,
      });
      return c.json(modeBody(row), 201);
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      log.warn({ installId, err: msg }, 'custom_mode create failed');
      return c.json({ error: 'invalid_body' }, 400);
    }
  });

  app.put('/:id', async (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    let raw: unknown;
    try {
      raw = await c.req.json();
    } catch {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const parsed = bodySchema.safeParse(raw);
    if (!parsed.success) {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const { payload } = parsed.data;
    const slug = parsed.data.slug ?? stringField(payload, 'slug') ?? undefined;
    const label = parsed.data.label ?? stringField(payload, 'label') ?? undefined;

    try {
      const row = customModes.update(installId, id, { slug, label, payload });
      if (!row) return c.json({ error: 'not_found' }, 404);
      return c.json(modeBody(row));
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      log.warn({ installId, id, err: msg }, 'custom_mode update failed');
      return c.json({ error: 'invalid_body' }, 400);
    }
  });

  app.delete('/:id', (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    const removed = customModes.remove(installId, id);
    if (!removed) return c.json({ error: 'not_found' }, 404);
    return c.body(null, 204);
  });

  return app;
}

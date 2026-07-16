import { Hono } from 'hono';
import { z } from 'zod';
import type { Logger } from '../logger.js';
import type { InstallAuthVariables } from '../lib/install_auth.js';
import type {
  PracticePersonaRow,
  PracticePersonaService,
} from '../services/practice_persona.service.js';
import type { ProviderKeyService } from '../services/provider_key.service.js';
import { PERSONA_COMPILER_SYSTEM_PROMPT } from '../lib/persona_compiler_prompt.js';
import { extractJsonObject } from './modes.js';

export interface PersonasRouteDeps {
  personas: PracticePersonaService;
  providerKeys: ProviderKeyService;
  log: Logger;
  /// Injectable for tests. Production code uses `globalThis.fetch`.
  fetchImpl?: typeof fetch;
}

interface RateBucket {
  tokens: number;
  lastRefill: number;
}

function makeBucket(capacity: number, refillPerSec: number): (key: string) => boolean {
  const buckets = new Map<string, RateBucket>();
  return (key: string): boolean => {
    const now = Date.now();
    let b = buckets.get(key);
    if (!b) {
      b = { tokens: capacity, lastRefill: now };
      buckets.set(key, b);
    }
    const elapsedSec = (now - b.lastRefill) / 1000;
    b.tokens = Math.min(capacity, b.tokens + elapsedSec * refillPerSec);
    b.lastRefill = now;
    if (b.tokens < 1) return false;
    b.tokens -= 1;
    return true;
  };
}

const bodySchema = z.object({
  payload: z.record(z.unknown()),
  label: z.string().min(1).optional(),
});

const compileSchema = z.object({
  description: z.string().min(1).max(8000),
  // The call type the persona is being compiled for — the compiler
  // shapes the counterpart's desires and behaviors to that call's
  // methodology (a discovery subject ≠ a sales buyer). Optional so
  // older clients still compile (generic persona).
  mode: z.string().min(1).max(64).optional(),
  // For user-defined call types (custom coach modes), a short brief
  // describing how that counterpart behaves — the compiler treats it
  // like a built-in type's brief.
  mode_brief: z.string().max(4000).nullish(),
  // v1.1 seam: verified facts about a real person/company for the
  // compiler to weave in. v1 clients never populate it; `.nullish()`
  // because the desktop's Rust Option<T> serializes None as JSON null.
  research_profile: z.record(z.unknown()).nullish(),
});

function stringField(obj: Record<string, unknown>, key: string): string | null {
  const v = obj[key];
  return typeof v === 'string' && v.trim().length > 0 ? v.trim() : null;
}

/// The wire shape is the desktop's PracticePersona JSON. Stitch the
/// row's canonical `id` / `label` / `version` over the payload so the
/// client never sees a stale value.
function personaBody(row: PracticePersonaRow): Record<string, unknown> {
  const base = (row.payload ?? {}) as Record<string, unknown>;
  return {
    ...base,
    id: row.id,
    label: row.label,
    version: row.version,
  };
}

/// What the persona compiler must emit (mirrors the desktop's
/// CompiledPersona). Voice validity is NOT enforced here — the desktop
/// normalizes unknown voices to its default, and the allowed list
/// should be able to grow without a backend redeploy breaking compiles.
interface CompiledPersona {
  label: string;
  role: string;
  voice: string;
  prompt: string;
}

function validateCompiledPersona(value: unknown): CompiledPersona | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  if (
    typeof v['label'] !== 'string' ||
    typeof v['role'] !== 'string' ||
    typeof v['voice'] !== 'string' ||
    typeof v['prompt'] !== 'string' ||
    v['label'].trim().length === 0 ||
    v['prompt'].trim().length === 0
  ) {
    return null;
  }
  return {
    label: v['label'],
    role: v['role'],
    voice: v['voice'],
    prompt: v['prompt'],
  };
}

function stripCodeFences(text: string): string {
  let t = text.trim();
  if (t.startsWith('```json')) t = t.slice(7);
  else if (t.startsWith('```')) t = t.slice(3);
  if (t.endsWith('```')) t = t.slice(0, -3);
  return t.trim();
}

async function callAnthropic(
  apiKey: string,
  body: unknown,
  fetchImpl: typeof fetch,
): Promise<
  { ok: true; data: { content?: Array<{ text?: string }>; stop_reason?: string } }
  | { ok: false; status: number }
> {
  let res: Response;
  try {
    res = await fetchImpl('https://api.anthropic.com/v1/messages', {
      method: 'POST',
      headers: {
        'x-api-key': apiKey,
        'anthropic-version': '2023-06-01',
        'content-type': 'application/json',
      },
      body: JSON.stringify(body),
    });
  } catch {
    return { ok: false, status: 502 };
  }
  if (!res.ok) return { ok: false, status: res.status };
  let parsed: unknown;
  try {
    parsed = await res.json();
  } catch {
    return { ok: false, status: 502 };
  }
  return {
    ok: true,
    data: parsed as { content?: Array<{ text?: string }>; stop_reason?: string },
  };
}

export function createPersonasRoutes(
  deps: PersonasRouteDeps,
): Hono<{ Variables: InstallAuthVariables }> {
  const { personas, providerKeys, log } = deps;
  const fetchImpl: typeof fetch = deps.fetchImpl ?? ((...args) => fetch(...args));
  const app = new Hono<{ Variables: InstallAuthVariables }>();

  const compileLimiter = makeBucket(5, 5 / 60);

  app.get('/', (c) => {
    const installId = c.get('installId');
    const rows = personas.list(installId);
    return c.json({ personas: rows.map(personaBody) });
  });

  // Registered BEFORE /:id so "deleted" isn't captured as an id.
  app.get('/deleted', (c) => {
    const installId = c.get('installId');
    const rows = personas.listDeleted(installId);
    return c.json({ personas: rows.map(personaBody) });
  });

  app.get('/:id', (c) => {
    const installId = c.get('installId');
    const row = personas.get(installId, c.req.param('id'));
    if (!row) return c.json({ error: 'not_found' }, 404);
    return c.json(personaBody(row));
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
    if (!parsed.success) return c.json({ error: 'invalid_body' }, 400);

    const { payload } = parsed.data;
    const label = parsed.data.label ?? stringField(payload, 'label');
    if (!label) return c.json({ error: 'missing_label' }, 400);

    const payloadId = stringField(payload, 'id');
    try {
      const row = personas.create(installId, {
        id: payloadId ?? undefined,
        label,
        payload,
      });
      return c.json(personaBody(row), 201);
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      log.warn({ installId, err: msg }, 'practice_persona create failed');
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
    if (!parsed.success) return c.json({ error: 'invalid_body' }, 400);

    const { payload } = parsed.data;
    const label = parsed.data.label ?? stringField(payload, 'label') ?? undefined;
    try {
      const row = personas.update(installId, id, { label, payload });
      if (!row) return c.json({ error: 'not_found' }, 404);
      return c.json(personaBody(row));
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      log.warn({ installId, id, err: msg }, 'practice_persona update failed');
      return c.json({ error: 'invalid_body' }, 400);
    }
  });

  app.delete('/:id', (c) => {
    const installId = c.get('installId');
    const removed = personas.remove(installId, c.req.param('id'));
    if (!removed) return c.json({ error: 'not_found' }, 404);
    return c.body(null, 204);
  });

  app.post('/:id/restore', (c) => {
    const installId = c.get('installId');
    const row = personas.restore(installId, c.req.param('id'));
    if (!row) return c.json({ error: 'not_found' }, 404);
    return c.json(personaBody(row));
  });

  // ── Compile ────────────────────────────────────────────────────
  app.post('/compile', async (c) => {
    const installId = c.get('installId');
    if (!compileLimiter(installId)) {
      return c.json({ error: 'rate_limited' }, 429);
    }
    let raw: unknown;
    try {
      raw = await c.req.json();
    } catch {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const parsed = compileSchema.safeParse(raw);
    if (!parsed.success) return c.json({ error: 'invalid_body' }, 400);

    const apiKey = providerKeys.reveal('anthropic');
    if (!apiKey) {
      log.error({}, 'persona compile: anthropic key not configured');
      return c.json({ error: 'provider_key_missing' }, 503);
    }

    const { description, mode, mode_brief, research_profile } = parsed.data;
    // Lead with the target call type so the compiler picks the right
    // counterpart behavior brief (see PERSONA_COMPILER_SYSTEM_PROMPT).
    const callType = mode && mode.startsWith('custom:') ? 'custom' : (mode ?? 'general');
    let userMessage = `Target call type: ${callType}\n`;
    if (mode_brief && mode_brief.trim().length > 0) {
      userMessage += `Counterpart brief: ${mode_brief.trim()}\n`;
    }
    userMessage += `\n${description.trim()}`;
    if (research_profile && Object.keys(research_profile).length > 0) {
      userMessage += `\n\nresearch_profile:\n${JSON.stringify(research_profile, null, 2)}`;
    }

    const body = {
      // Opus, like the mode compiler: one-shot, infrequent, and the prose
      // it emits IS the counterpart for every future rehearsal against
      // this persona — quality dominates latency/cost here. (The runtime
      // counterpart brain is a separate, cheaper surface.)
      model: 'claude-opus-4-8',
      max_tokens: 2048,
      system: [
        {
          type: 'text',
          text: PERSONA_COMPILER_SYSTEM_PROMPT,
          cache_control: { type: 'ephemeral' },
        },
      ],
      messages: [{ role: 'user', content: userMessage }],
    };

    const result = await callAnthropic(apiKey, body, fetchImpl);
    if (!result.ok) {
      log.warn({ installId, status: result.status }, 'persona compile: anthropic call failed');
      return c.json({ error: 'upstream_failed' }, 502);
    }

    const text = result.data.content?.[0]?.text ?? '';
    const stripped = stripCodeFences(text);
    const jsonText = extractJsonObject(stripped) ?? stripped;
    let parsedJson: unknown;
    try {
      parsedJson = JSON.parse(jsonText);
    } catch {
      const truncated = result.data.stop_reason === 'max_tokens';
      log.warn(
        { installId, stop_reason: result.data.stop_reason, sample: stripped.slice(0, 200) },
        'persona compile: unparseable JSON',
      );
      return c.json({ error: truncated ? 'compile_truncated' : 'compile_invalid_json' }, 502);
    }
    const compiled = validateCompiledPersona(parsedJson);
    if (!compiled) {
      log.warn({ installId }, 'persona compile: schema validation failed');
      return c.json({ error: 'compile_invalid_shape' }, 502);
    }
    return c.json({ compiled });
  });

  return app;
}

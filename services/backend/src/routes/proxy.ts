import { Hono } from 'hono';
import { z } from 'zod';
import type { Logger } from '../logger.js';
import {
  ALLOWED_PROVIDERS,
  isProvider,
  type Provider,
  type ProviderKeyService,
} from '../services/provider_key.service.js';
import {
  ALLOWED_SURFACES,
  type SurfaceModelService,
} from '../services/surface_model.service.js';

export interface ProxyRouteDeps {
  providerKeys: ProviderKeyService;
  surfaceModels: SurfaceModelService;
  log: Logger;
}

// Per-install rate limit. The desktop app only makes a few LLM calls
// per minute per session (live coach every 12s, guidance every 15s);
// 120/min keeps a comfortable headroom while capping a runaway client.
const RATE_CAPACITY = 120;
const RATE_REFILL_PER_SEC = 2;

interface Bucket {
  tokens: number;
  lastRefill: number;
}

function makeRateLimiter(): (installId: string) => boolean {
  const buckets = new Map<string, Bucket>();
  return (installId: string): boolean => {
    const now = Date.now();
    let b = buckets.get(installId);
    if (!b) {
      b = { tokens: RATE_CAPACITY, lastRefill: now };
      buckets.set(installId, b);
    }
    const elapsedSec = (now - b.lastRefill) / 1000;
    b.tokens = Math.min(RATE_CAPACITY, b.tokens + elapsedSec * RATE_REFILL_PER_SEC);
    b.lastRefill = now;
    if (b.tokens < 1) return false;
    b.tokens -= 1;
    return true;
  };
}

const installIdSchema = z.string().uuid();

// Reusable upstream config per provider. Only fields that differ are here;
// the proxy logic itself is shared.
interface UpstreamSpec {
  url: (path: string, model: string | null, apiKey: string) => string;
  // Returns the headers that authenticate to the upstream. The desktop's
  // request body is forwarded as-is.
  authHeaders: (apiKey: string) => Record<string, string>;
}

const UPSTREAMS: Record<Provider, UpstreamSpec> = {
  anthropic: {
    url: () => 'https://api.anthropic.com/v1/messages',
    authHeaders: (apiKey) => ({
      'x-api-key': apiKey,
      'anthropic-version': '2023-06-01',
      'content-type': 'application/json',
    }),
  },
  openai: {
    url: () => 'https://api.openai.com/v1/chat/completions',
    authHeaders: (apiKey) => ({
      authorization: `Bearer ${apiKey}`,
      'content-type': 'application/json',
    }),
  },
  deepseek: {
    url: () => 'https://api.deepseek.com/v1/chat/completions',
    authHeaders: (apiKey) => ({
      authorization: `Bearer ${apiKey}`,
      'content-type': 'application/json',
    }),
  },
  google: {
    // Gemini uses model-in-URL + ?key= query param. The desktop encodes
    // the model name in the URL path; the api key goes in the query.
    url: (_path, model, apiKey) =>
      `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(
        model ?? '',
      )}:generateContent?key=${encodeURIComponent(apiKey)}`,
    authHeaders: () => ({
      'content-type': 'application/json',
    }),
  },
  // Deepgram streams audio over a WebSocket and is intentionally NOT
  // proxied here — that is a separate piece of work. Desktop continues
  // to hold the user's Deepgram key locally.
  deepgram: {
    url: () => '',
    authHeaders: () => ({}),
  },
};

export function createProxyRoutes(deps: ProxyRouteDeps): Hono {
  const { providerKeys, surfaceModels, log } = deps;
  const app = new Hono();
  const rateLimit = makeRateLimiter();

  // ── Public surface-model config ─────────────────────────────────
  // The desktop fetches this at session start to learn which model to
  // use for each surface. Returns plain JSON; no auth needed because
  // the assignments themselves aren't sensitive — only the upstream
  // keys are, and those never leave the server.
  app.get('/models/config', (c) => {
    const list = surfaceModels.list();
    const byKey: Record<string, { provider: string; model: string; updatedAt: number }> = {};
    for (const a of list) {
      byKey[a.surface] = {
        provider: a.provider,
        model: a.model,
        updatedAt: a.updatedAt,
      };
    }
    return c.json({
      surfaces: byKey,
      allowed: ALLOWED_SURFACES,
    });
  });

  // ── Deepgram key fetch ─────────────────────────────────────────
  // Deepgram is a streaming WebSocket (real-time PCM in, transcript
  // out), so we don't proxy it — proxying live audio through Fly is
  // bandwidth + latency we don't need at this scale. Instead the
  // desktop fetches the key from us once at launch and opens the
  // WS directly. Server stays the source of truth — rotating the
  // key via /admin/keys-ui pushes the new value to every desktop
  // on its next launch.
  app.get('/deepgram/key', (c) => {
    const installId = c.req.header('x-install-id') ?? '';
    if (!installIdSchema.safeParse(installId).success) {
      return c.json({ error: 'missing_install_id' }, 401);
    }
    if (!rateLimit(installId)) {
      log.warn({ installId }, 'deepgram key fetch rate-limited');
      return c.json({ error: 'rate_limited' }, 429);
    }
    const key = providerKeys.reveal('deepgram');
    if (!key) {
      log.error({}, 'deepgram key fetch: not configured');
      return c.json({ error: 'provider_key_missing' }, 503);
    }
    return c.json({ key });
  });

  // ── Provider proxy ─────────────────────────────────────────────
  // POST /v1/proxy/:provider — body and response are forwarded
  // verbatim to/from the upstream. The X-Install-Id header keys
  // rate-limiting; the X-Nugget-Model header (Gemini only) names
  // the model since Gemini puts it in the URL.

  app.post('/proxy/:provider', async (c) => {
    const providerParam = c.req.param('provider');
    if (!isProvider(providerParam) || providerParam === 'deepgram') {
      return c.json({ error: 'unsupported_provider' }, 400);
    }
    const provider: Provider = providerParam;

    const installId = c.req.header('x-install-id') ?? '';
    if (!installIdSchema.safeParse(installId).success) {
      return c.json({ error: 'missing_install_id' }, 401);
    }
    if (!rateLimit(installId)) {
      log.warn({ installId, provider }, 'proxy rate-limit hit');
      return c.json({ error: 'rate_limited' }, 429);
    }

    const apiKey = providerKeys.reveal(provider);
    if (!apiKey) {
      log.error({ provider }, 'proxy: no key configured for provider');
      return c.json({ error: 'provider_key_missing' }, 503);
    }

    const spec = UPSTREAMS[provider];
    const model = c.req.header('x-nugget-model') ?? null;
    const upstreamUrl = spec.url('', model, apiKey);
    const upstreamHeaders = spec.authHeaders(apiKey);

    let bodyBytes: ArrayBuffer;
    try {
      bodyBytes = await c.req.arrayBuffer();
    } catch (e) {
      return c.json({ error: 'invalid_body' }, 400);
    }

    const t0 = Date.now();
    let upstream: Response;
    try {
      upstream = await fetch(upstreamUrl, {
        method: 'POST',
        headers: upstreamHeaders,
        body: bodyBytes,
      });
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      log.warn({ provider, err: msg }, 'proxy upstream fetch failed');
      return c.json({ error: 'upstream_unreachable' }, 502);
    }

    const elapsed = Date.now() - t0;
    log.info(
      {
        provider,
        installId,
        status: upstream.status,
        ms: elapsed,
        model,
      },
      'proxy.upstream',
    );

    // Pass through verbatim. Strip hop-by-hop / encoding headers so
    // Hono can set the right ones for the client connection.
    const passHeaders = new Headers();
    upstream.headers.forEach((value, key) => {
      const k = key.toLowerCase();
      if (
        k === 'content-encoding' ||
        k === 'transfer-encoding' ||
        k === 'connection' ||
        k === 'keep-alive'
      ) {
        return;
      }
      passHeaders.set(key, value);
    });
    return new Response(upstream.body, {
      status: upstream.status,
      headers: passHeaders,
    });
  });

  // Provider list — lets the admin UI (and a future CLI) know which
  // upstream slugs the proxy understands. Read-only; not sensitive.
  app.get('/proxy/providers', (c) => {
    return c.json({
      providers: ALLOWED_PROVIDERS.filter((p) => p !== 'deepgram'),
    });
  });

  return app;
}

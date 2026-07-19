import { Hono, type Context } from 'hono';
import { z } from 'zod';
import { createHmac, timingSafeEqual } from 'node:crypto';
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
import type { InstallService } from '../services/install.service.js';
import {
  compareSemver,
  type MinVersionService,
} from '../services/min_version.service.js';
import type { ActivationService } from '../services/activation.service.js';

export interface ProxyRouteDeps {
  providerKeys: ProviderKeyService;
  surfaceModels: SurfaceModelService;
  installs: InstallService;
  minVersion: MinVersionService;
  activation: ActivationService;
  /// Shared HMAC secret baked into desktop builds. When unset, every
  /// request is accepted unsigned (dev mode + the existing dogfood
  /// builds without the secret yet). When set, every proxy call must
  /// carry a matching X-Nugget-Sig + X-Nugget-Ts within the
  /// freshness window.
  proxySecret: string | null;
  /// Member-or-higher Deepgram key used solely to mint short-lived grant
  /// tokens at /v1/deepgram/token. Never returned to clients; null disables
  /// the endpoint (503). Distinct from the provider_keys 'deepgram' key.
  deepgramGrantKey: string | null;
  /// Speechmatics org API key used solely to mint short-lived RT JWTs at
  /// /v1/speechmatics/token. Never returned to clients; null disables the
  /// endpoint (503).
  speechmaticsApiKey: string | null;
  log: Logger;
}

/// Pull a Bearer token off the Authorization header. Returns null if
/// the header is missing or doesn't start with "Bearer ".
function extractBearer(header: string | undefined | null): string | null {
  if (!header) return null;
  const m = /^Bearer\s+(.+)$/i.exec(header.trim());
  return m ? (m[1] ?? '').trim() || null : null;
}

const RATE_CAPACITY = 120;
const RATE_REFILL_PER_SEC = 2;

/// Max time to wait for the upstream provider to begin responding
/// (headers). Generous on purpose — a cold prompt-cache miss with a
/// large context can take 20-30s before first byte. Once headers land
/// we stop the clock; the streaming body has no cap. Only a genuinely
/// hung connection trips this.
///
/// This is why every long-running surface sends `"stream": true`. The
/// post-call audit in particular is one big completion that, unstreamed,
/// could take >60s to produce a full body on a long transcript and 504
/// here. Streamed, its first byte (the first SSE delta) arrives within
/// seconds, the TTFB timer clears, and the body relays incrementally with
/// no total-duration cap. The desktop reassembles the SSE deltas back into
/// the final JSON (see the Rust audit provider stream accumulators).
const UPSTREAM_TTFB_TIMEOUT_MS = 60_000;

/// TTL for minted Deepgram grant tokens. The token only needs to be valid
/// at the WS *handshake* — an open stream stays connected past expiry — so
/// this just needs headroom for fetch→connect; the desktop re-mints on
/// reconnect. Constant for now; promote to config if we ever need to tune
/// it per environment.
const DEEPGRAM_TOKEN_TTL_SECONDS = 60;

/// TTL for minted Speechmatics RT JWTs. 60s is the mint API's floor and,
/// as with Deepgram, the token only needs to survive the WS handshake.
const SPEECHMATICS_TOKEN_TTL_SECONDS = 60;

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
const semverSchema = z.string().regex(/^\d+\.\d+\.\d+(-[\w.]+)?$/);

/// Allowable clock skew for the HMAC envelope (±5 min). Wide enough
/// that a laptop with a slightly off clock still works; narrow enough
/// that a leaked signature is unusable after lunch.
const HMAC_SKEW_MS = 5 * 60 * 1000;

function constantTimeEquals(a: string, b: string): boolean {
  const bufA = Buffer.from(a);
  const bufB = Buffer.from(b);
  if (bufA.length !== bufB.length) return false;
  return timingSafeEqual(bufA, bufB);
}

function verifyHmac(
  secret: string,
  installId: string,
  ts: string,
  sig: string,
): boolean {
  const tsNum = Number.parseInt(ts, 10);
  if (!Number.isFinite(tsNum)) return false;
  if (Math.abs(Date.now() - tsNum) > HMAC_SKEW_MS) return false;
  const expected = createHmac('sha256', secret)
    .update(`${installId}.${ts}`)
    .digest('hex');
  return constantTimeEquals(sig, expected);
}

interface UpstreamSpec {
  url: (model: string | null, apiKey: string) => string;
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
    url: (model, apiKey) =>
      `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(
        model ?? '',
      )}:generateContent?key=${encodeURIComponent(apiKey)}`,
    authHeaders: () => ({
      'content-type': 'application/json',
    }),
  },
  deepgram: {
    url: () => '',
    authHeaders: () => ({}),
  },
};

export function createProxyRoutes(deps: ProxyRouteDeps): Hono {
  const {
    providerKeys,
    surfaceModels,
    installs,
    minVersion,
    activation,
    proxySecret,
    deepgramGrantKey,
    speechmaticsApiKey,
    log,
  } = deps;
  const app = new Hono();
  const rateLimit = makeRateLimiter();

  /// Authenticate a proxy / deepgram call. The new path is
  /// Authorization: Bearer <auth_token> (issued by /v1/activate, stored
  /// in the desktop's keychain). When a Bearer token is present we
  /// verify it AND require the X-Install-Id header to match the
  /// install row that owns the token — preventing a leaked token
  /// being replayed with a different install_id.
  ///
  /// For backwards compatibility with pre-activation dogfood builds,
  /// requests without a Bearer token are accepted as long as the
  /// X-Install-Id is present and on the allowlist (or the allowlist
  /// is empty, which means "gate disabled"). Once we revoke that
  /// fallback by removing all rows with a NULL auth_token_hash, only
  /// activated installs will work.
  function authenticate(
    c: Context,
  ): { ok: true; installId: string } | { ok: false; status: number; body: object } {
    const installIdHeader = c.req.header('x-install-id') ?? '';
    if (!installIdSchema.safeParse(installIdHeader).success) {
      return { ok: false, status: 401, body: { error: 'missing_install_id' } };
    }

    const bearer = extractBearer(c.req.header('authorization'));
    if (bearer) {
      const tokenInstallId = activation.resolveAuthToken(bearer);
      if (!tokenInstallId) {
        return { ok: false, status: 401, body: { error: 'invalid_token' } };
      }
      if (tokenInstallId !== installIdHeader) {
        // Token is valid but the caller is sending a different
        // install_id — almost certainly a misuse / replay attempt.
        return { ok: false, status: 401, body: { error: 'token_install_mismatch' } };
      }
      return { ok: true, installId: installIdHeader };
    }

    // Legacy path: no Bearer token. Allowed only if the allowlist
    // currently admits this install_id (or the table is empty).
    if (!installs.isEmpty() && !installs.isAllowed(installIdHeader)) {
      return { ok: false, status: 403, body: { error: 'install_not_authorized' } };
    }
    return { ok: true, installId: installIdHeader };
  }

  // ── Public: surface-model config ───────────────────────────────
  app.get('/models/config', (c) => {
    const list = surfaceModels.list();
    const byKey: Record<string, { provider: string; model: string; updatedAt: number }> = {};
    for (const a of list) {
      byKey[a.surface] = { provider: a.provider, model: a.model, updatedAt: a.updatedAt };
    }
    return c.json({ surfaces: byKey, allowed: ALLOWED_SURFACES });
  });

  // ── Public: minimum-version pin ────────────────────────────────
  // The desktop polls this on launch (and on every 426 from /proxy/*)
  // to decide whether to force the user into the Update modal.
  app.get('/version/min', (c) => {
    const r = minVersion.get();
    return c.json({ min: r.value, updatedAt: r.updatedAt });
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
    const auth = authenticate(c);
    if (!auth.ok) return c.json(auth.body, auth.status as 401 | 403);
    const installId = auth.installId;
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

  // ── Deepgram short-lived token ─────────────────────────────────
  // Preferred over /deepgram/key: hands the desktop a short-lived grant
  // token (Deepgram token-based auth) instead of the long-lived org key,
  // so the key never leaves the backend. A leaked token is useless within
  // ~a minute and only for *opening* a connection. Mints from the dedicated
  // DEEPGRAM_GRANT_KEY (Member-or-higher), NOT the provider_keys 'deepgram'
  // key that /deepgram/key still serves — so old desktops keep getting the
  // lower-privilege key and the granting key never reaches a device.
  app.get('/deepgram/token', async (c) => {
    const auth = authenticate(c);
    if (!auth.ok) return c.json(auth.body, auth.status as 401 | 403);
    const installId = auth.installId;
    if (!rateLimit(installId)) {
      log.warn({ installId }, 'deepgram token fetch rate-limited');
      return c.json({ error: 'rate_limited' }, 429);
    }
    if (!deepgramGrantKey) {
      log.error({}, 'deepgram token mint: DEEPGRAM_GRANT_KEY not configured');
      return c.json({ error: 'provider_key_missing' }, 503);
    }
    let upstream: Response;
    try {
      upstream = await fetch('https://api.deepgram.com/v1/auth/grant', {
        method: 'POST',
        headers: { authorization: `Token ${deepgramGrantKey}`, 'content-type': 'application/json' },
        body: JSON.stringify({ ttl_seconds: DEEPGRAM_TOKEN_TTL_SECONDS }),
      });
    } catch (err) {
      log.error({ err }, 'deepgram token mint: grant request failed');
      return c.json({ error: 'deepgram_unreachable' }, 502);
    }
    if (!upstream.ok) {
      // Most likely the configured key lacks the Member-or-higher role
      // the grant endpoint requires.
      log.error({ status: upstream.status }, 'deepgram token mint: grant rejected');
      return c.json({ error: 'deepgram_grant_failed' }, 502);
    }
    const body = (await upstream.json().catch(() => null)) as
      | { access_token?: string; expires_in?: number }
      | null;
    if (!body?.access_token) {
      log.error({}, 'deepgram token mint: missing access_token in grant response');
      return c.json({ error: 'deepgram_grant_failed' }, 502);
    }
    return c.json({
      access_token: body.access_token,
      expires_in: body.expires_in ?? DEEPGRAM_TOKEN_TTL_SECONDS,
    });
  });

  // ── Speechmatics short-lived token ─────────────────────────────
  // Mirrors /deepgram/token: mints a short-lived RT JWT from the
  // backend-held SPEECHMATICS_API_KEY so the org key never reaches a
  // device. Speechmatics management platform: POST /v1/api_keys?type=rt
  // with {ttl, region} → 201 {key_value}. Self-service accounts are
  // EU-region only.
  app.get('/speechmatics/token', async (c) => {
    const auth = authenticate(c);
    if (!auth.ok) return c.json(auth.body, auth.status as 401 | 403);
    const installId = auth.installId;
    if (!rateLimit(installId)) {
      log.warn({ installId }, 'speechmatics token fetch rate-limited');
      return c.json({ error: 'rate_limited' }, 429);
    }
    if (!speechmaticsApiKey) {
      log.error({}, 'speechmatics token mint: SPEECHMATICS_API_KEY not configured');
      return c.json({ error: 'provider_key_missing' }, 503);
    }
    let upstream: Response;
    try {
      upstream = await fetch('https://mp.speechmatics.com/v1/api_keys?type=rt', {
        method: 'POST',
        headers: {
          authorization: `Bearer ${speechmaticsApiKey}`,
          'content-type': 'application/json',
        },
        body: JSON.stringify({ ttl: SPEECHMATICS_TOKEN_TTL_SECONDS, region: 'eu' }),
      });
    } catch (err) {
      log.error({ err }, 'speechmatics token mint: request failed');
      return c.json({ error: 'speechmatics_unreachable' }, 502);
    }
    if (!upstream.ok) {
      log.error({ status: upstream.status }, 'speechmatics token mint: rejected');
      return c.json({ error: 'speechmatics_mint_failed' }, 502);
    }
    const body = (await upstream.json().catch(() => null)) as { key_value?: string } | null;
    if (!body?.key_value) {
      log.error({}, 'speechmatics token mint: missing key_value in response');
      return c.json({ error: 'speechmatics_mint_failed' }, 502);
    }
    return c.json({
      key_value: body.key_value,
      expires_in: SPEECHMATICS_TOKEN_TTL_SECONDS,
    });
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

    const auth = authenticate(c);
    if (!auth.ok) return c.json(auth.body, auth.status as 401 | 403);
    const installId = auth.installId;

    // Rate limit AFTER auth so we don't burn DB lookups on bogus
    // installs but still cap a single auth'd install's request rate.
    if (!rateLimit(installId)) {
      log.warn({ installId, provider }, 'proxy rate-limit hit');
      return c.json({ error: 'rate_limited' }, 429);
    }

    // Optional HMAC envelope. Production builds bake NUGGET_PROXY_SECRET
    // and sign every request; dogfood / pre-baked builds skip the check.
    if (proxySecret) {
      const sig = c.req.header('x-nugget-sig') ?? '';
      const ts = c.req.header('x-nugget-ts') ?? '';
      if (!sig || !ts || !verifyHmac(proxySecret, installId, ts, sig)) {
        log.warn({ installId, provider }, 'proxy hmac mismatch');
        return c.json({ error: 'invalid_signature' }, 401);
      }
    }

    // Min-version is advisory, not a hard gate. The desktop polls
    // /v1/version/min on launch and surfaces UpdateBanner when its
    // build is below the floor — that's the user-visible nudge.
    // Proxy calls themselves are NOT blocked: a user mid-call shouldn't
    // suddenly lose live coaching / audit because we bumped the floor
    // server-side. If we ever need a true kill-switch (e.g. security
    // incident on a leaked build), reintroduce a separate hard-floor
    // field rather than turning min_version into a block-on-stale.
    const versionHeader = c.req.header('x-nugget-version') ?? '';
    if (semverSchema.safeParse(versionHeader).success) {
      const floor = minVersion.get().value;
      if (compareSemver(versionHeader, floor) < 0) {
        log.debug({ installId, version: versionHeader, floor }, 'proxy below soft floor — letting call through');
      }
    }

    // Allowlist gate is now enforced inside `authenticate()` above
    // (Bearer token covers activated installs; legacy path covers
    // pre-activation dogfood). No additional check needed here.

    const apiKey = providerKeys.reveal(provider);
    if (!apiKey) {
      log.error({ provider }, 'proxy: no key configured for provider');
      return c.json({ error: 'provider_key_missing' }, 503);
    }

    const spec = UPSTREAMS[provider];
    const model = c.req.header('x-nugget-model') ?? null;
    const upstreamUrl = spec.url(model, apiKey);
    const upstreamHeaders = spec.authHeaders(apiKey);

    let bodyBytes: ArrayBuffer;
    try {
      bodyBytes = await c.req.arrayBuffer();
    } catch {
      return c.json({ error: 'invalid_body' }, 400);
    }

    // Guard only time-to-first-byte: a hung upstream that never sends
    // response headers shouldn't tie up a connection forever (those pile
    // up and eat the machine's concurrency budget under load). We clear
    // the timer the instant headers arrive, so streaming bodies — long
    // live-coaching / audit responses — are never cut mid-stream.
    const controller = new AbortController();
    const ttfbTimer = setTimeout(() => controller.abort(), UPSTREAM_TTFB_TIMEOUT_MS);
    const t0 = Date.now();
    let upstream: Response;
    try {
      upstream = await fetch(upstreamUrl, {
        method: 'POST',
        headers: upstreamHeaders,
        body: bodyBytes,
        signal: controller.signal,
      });
    } catch (e) {
      const timedOut = controller.signal.aborted;
      const msg = e instanceof Error ? e.message : String(e);
      log.warn({ provider, err: msg, timedOut }, 'proxy upstream fetch failed');
      return c.json(
        { error: timedOut ? 'upstream_timeout' : 'upstream_unreachable' },
        timedOut ? 504 : 502,
      );
    } finally {
      clearTimeout(ttfbTimer);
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

  app.get('/proxy/providers', (c) => {
    return c.json({
      providers: ALLOWED_PROVIDERS.filter((p) => p !== 'deepgram'),
    });
  });

  return app;
}

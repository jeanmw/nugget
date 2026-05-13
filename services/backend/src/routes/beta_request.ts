import { Hono } from 'hono';
import { zValidator } from '@hono/zod-validator';
import { z } from 'zod';
import type { Logger } from '../logger.js';
import type { Mailer } from '../lib/mailer.js';

export interface BetaRequestRouteDeps {
  mailer: Mailer;
  log: Logger;
}

const BetaRequestBody = z.object({
  email: z.string().trim().email().max(254),
  name: z.string().trim().min(1).max(120),
  building: z
    .string()
    .trim()
    .max(2000)
    .optional()
    .transform((v) => (v && v.length > 0 ? v : undefined)),
  heardFrom: z
    .string()
    .trim()
    .max(500)
    .optional()
    .transform((v) => (v && v.length > 0 ? v : undefined)),
});

// Per-IP token bucket. The marketing form is public and unauthenticated,
// so this is the only thing standing between us and someone scripting
// the endpoint. Tight cap on purpose — a real human submits once.
const RATE_CAPACITY = 5;
const RATE_REFILL_PER_SEC = 5 / 3600; // refill the full bucket in ~1h

interface Bucket {
  tokens: number;
  lastRefill: number;
}

function makeRateLimiter() {
  const buckets = new Map<string, Bucket>();
  return function take(key: string): boolean {
    const now = Date.now();
    let b = buckets.get(key);
    if (!b) {
      b = { tokens: RATE_CAPACITY, lastRefill: now };
      buckets.set(key, b);
    }
    const elapsedSec = (now - b.lastRefill) / 1000;
    b.tokens = Math.min(RATE_CAPACITY, b.tokens + elapsedSec * RATE_REFILL_PER_SEC);
    b.lastRefill = now;
    if (b.tokens < 1) return false;
    b.tokens -= 1;
    return true;
  };
}

function clientIp(headerVal: string | undefined, fallback: string): string {
  if (!headerVal) return fallback;
  // x-forwarded-for can be a comma-separated chain; the left-most entry is the client.
  const first = headerVal.split(',')[0]?.trim();
  return first && first.length > 0 ? first : fallback;
}

export function createBetaRequestRoutes(deps: BetaRequestRouteDeps): Hono {
  const { mailer, log } = deps;
  const app = new Hono();
  const rateLimit = makeRateLimiter();

  app.post('/beta-request', zValidator('json', BetaRequestBody), async (c) => {
    const ip = clientIp(c.req.header('x-forwarded-for'), 'unknown');
    if (!rateLimit(ip)) {
      log.warn({ ip }, 'beta-request rate-limit hit');
      return c.json({ error: 'rate_limited' }, 429);
    }

    const submission = c.req.valid('json');
    try {
      await mailer.sendBetaRequest(submission);
      log.info({ submitter: submission.email, ip }, 'beta-request sent');
    } catch (err) {
      log.error({ err, submitter: submission.email }, 'beta-request send failed');
      return c.json({ error: 'send_failed' }, 502);
    }
    return c.json({ ok: true });
  });

  return app;
}

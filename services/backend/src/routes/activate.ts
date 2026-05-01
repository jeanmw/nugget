import { Hono } from 'hono';
import { zValidator } from '@hono/zod-validator';
import { z } from 'zod';
import type { Logger } from '../logger.js';
import type { ActivationService } from '../services/activation.service.js';

export interface ActivateRouteDeps {
  activation: ActivationService;
  log: Logger;
}

const ActivateBody = z.object({
  email: z.string().email(),
  code: z.string().min(8).max(64),
});

/// POST /v1/activate — desktop calls this on first launch with the
/// activation code the admin emailed and the email it was sent to.
/// Returns {install_id, auth_token} on success; the desktop stores
/// both in the OS keychain. Failures map to specific error codes so
/// the desktop can surface useful messages without leaking which of
/// (email, code) was wrong on a brute-force attempt.
export function createActivateRoutes(deps: ActivateRouteDeps): Hono {
  const { activation, log } = deps;
  const app = new Hono();

  app.post('/activate', zValidator('json', ActivateBody), (c) => {
    const { email, code } = c.req.valid('json');
    const r = activation.redeem(email, code);
    if (!r.ok) {
      log.warn({ email, reason: r.reason }, 'activation.failed');
      // Map every failure (other than too_many_attempts) to a generic
      // 401 + opaque error code so an attacker can't differentiate
      // "wrong email" from "wrong code" by response shape.
      if (r.reason === 'too_many_attempts') {
        return c.json({ error: 'too_many_attempts' }, 429);
      }
      return c.json({ error: 'invalid_activation' }, 401);
    }
    log.info({ email, installId: r.result.installId }, 'activation.success');
    return c.json({
      install_id: r.result.installId,
      auth_token: r.result.authToken,
    });
  });

  return app;
}

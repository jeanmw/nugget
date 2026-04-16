import { Hono } from 'hono';
import { zValidator } from '@hono/zod-validator';
import { z } from 'zod';
import type { Logger } from '../logger.js';
import type { AuthService } from '../services/auth.service.js';
import type { Mailer } from '../lib/mailer.js';

export interface AuthRouteDeps {
  authService: AuthService;
  mailer: Mailer;
  log: Logger;
}

const magicLinkBody = z.object({
  email: z.string().email(),
});

const verifyQuery = z.object({
  token: z.string().min(16).max(256),
});

export function createAuthRoutes(deps: AuthRouteDeps): Hono {
  const { authService, mailer, log } = deps;
  const app = new Hono();

  app.post('/magic-link', zValidator('json', magicLinkBody), async (c) => {
    const { email } = c.req.valid('json');
    try {
      const { link } = authService.createMagicLink({ email, purpose: 'signin' });
      await mailer.sendMagicLink(email, link, 'signin');
    } catch (err) {
      log.error({ err }, 'magic-link send failed');
      // Intentionally still return ok: don't reveal infra errors or user existence.
    }
    return c.json({ ok: true });
  });

  app.get('/verify', zValidator('query', verifyQuery), async (c) => {
    const { token } = c.req.valid('query');
    const result = await authService.verifyMagicLinkToken(token);
    if (!result) {
      return c.json({ error: 'invalid_or_expired_token' }, 400);
    }
    return c.json(result);
  });

  return app;
}

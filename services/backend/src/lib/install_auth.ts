import { z } from 'zod';
import type { MiddlewareHandler } from 'hono';
import type { ActivationService } from '../services/activation.service.js';
import type { InstallService } from '../services/install.service.js';

export interface InstallAuthVariables {
  installId: string;
}

export interface RequireInstallAuthDeps {
  activation: ActivationService;
  installs: InstallService;
}

const installIdSchema = z.string().uuid();

function extractBearer(header: string | undefined | null): string | null {
  if (!header) return null;
  const match = /^Bearer\s+(.+)$/i.exec(header.trim());
  return match ? (match[1] ?? '').trim() || null : null;
}

/// Same authentication semantics as `/v1/proxy/*`:
///  - X-Install-Id header is required and must be a UUID
///  - Authorization: Bearer <auth_token> is preferred. When present, the
///    token must resolve to the same install_id (rejects token replay
///    against a different install_id)
///  - Pre-activation dogfood installs (no Bearer token) are admitted
///    iff the allowlist is empty OR the install_id is on it. Once every
///    install has been migrated to an activation-bound token this
///    fallback can be dropped.
export function requireInstallAuth(
  deps: RequireInstallAuthDeps,
): MiddlewareHandler<{ Variables: InstallAuthVariables }> {
  const { activation, installs } = deps;
  return async (c, next) => {
    const installIdHeader = c.req.header('x-install-id') ?? '';
    if (!installIdSchema.safeParse(installIdHeader).success) {
      return c.json({ error: 'missing_install_id' }, 401);
    }

    const bearer = extractBearer(c.req.header('authorization'));
    if (bearer) {
      const tokenInstallId = activation.resolveAuthToken(bearer);
      if (!tokenInstallId) {
        return c.json({ error: 'invalid_token' }, 401);
      }
      if (tokenInstallId !== installIdHeader) {
        return c.json({ error: 'token_install_mismatch' }, 401);
      }
      c.set('installId', installIdHeader);
      await next();
      return;
    }

    if (!installs.isEmpty() && !installs.isAllowed(installIdHeader)) {
      return c.json({ error: 'install_not_authorized' }, 403);
    }
    c.set('installId', installIdHeader);
    await next();
    return;
  };
}

import { SignJWT, jwtVerify } from 'jose';
import type { MiddlewareHandler } from 'hono';

export interface SessionPayload {
  userId: string;
  sessionId: string;
}

export interface AuthVariables {
  auth: SessionPayload;
}

const ISSUER = 'discovery-backend';
const AUDIENCE = 'discovery-desktop';

function keyFromSecret(secret: string): Uint8Array {
  return new TextEncoder().encode(secret);
}

export async function signSession(
  secret: string,
  userId: string,
  sessionId: string,
  expiresAt: number,
): Promise<string> {
  return new SignJWT({ sid: sessionId })
    .setProtectedHeader({ alg: 'HS256' })
    .setSubject(userId)
    .setIssuer(ISSUER)
    .setAudience(AUDIENCE)
    .setIssuedAt()
    .setExpirationTime(Math.floor(expiresAt / 1000))
    .sign(keyFromSecret(secret));
}

export async function verifySession(
  secret: string,
  token: string,
): Promise<SessionPayload | null> {
  try {
    const { payload } = await jwtVerify(token, keyFromSecret(secret), {
      issuer: ISSUER,
      audience: AUDIENCE,
    });
    const userId = typeof payload.sub === 'string' ? payload.sub : null;
    const sessionId = typeof payload.sid === 'string' ? payload.sid : null;
    if (!userId || !sessionId) return null;
    return { userId, sessionId };
  } catch {
    return null;
  }
}

export interface RequireAuthDeps {
  secret: string;
  isSessionRevoked: (sessionId: string) => boolean;
}

export function requireAuth(deps: RequireAuthDeps): MiddlewareHandler<{
  Variables: AuthVariables;
}> {
  return async (c, next) => {
    const header = c.req.header('authorization') ?? c.req.header('Authorization');
    if (!header || !header.toLowerCase().startsWith('bearer ')) {
      return c.json({ error: 'unauthorized' }, 401);
    }
    const token = header.slice(7).trim();
    const payload = await verifySession(deps.secret, token);
    if (!payload) {
      return c.json({ error: 'unauthorized' }, 401);
    }
    if (deps.isSessionRevoked(payload.sessionId)) {
      return c.json({ error: 'unauthorized' }, 401);
    }
    c.set('auth', payload);
    await next();
    return;
  };
}

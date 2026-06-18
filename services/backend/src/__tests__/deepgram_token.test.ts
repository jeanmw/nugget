import { describe, it, expect, beforeAll, afterEach, vi } from 'vitest';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp } from '../app.js';
import type { Config } from '../config.js';
import { randomBytes } from 'node:crypto';

const ADMIN_TOKEN = randomBytes(32).toString('base64url');
const MASTER_KEY_B64 = randomBytes(32).toString('base64');
const INSTALL_ID = '11111111-1111-1111-1111-111111111111';

const baseConfig: Config = {
  PORT: 8787,
  DATABASE_URL: ':memory:',
  SESSION_SECRET: randomBytes(48).toString('base64'),
  ARTIFACT_ENCRYPTION_KEY: MASTER_KEY_B64,
  ADMIN_TOKEN,
  RESEND_API_KEY: undefined,
  FROM_EMAIL: 'test@example.com',
  APP_BASE_URL: 'http://localhost:1420',
  WEB_BASE_URL: 'http://localhost:8787',
  MAGIC_LINK_TTL_MINUTES: 15,
  INVITE_TOKEN_TTL_HOURS: 168,
  NODE_ENV: 'test',
};

/// `grantKey` is the dedicated DEEPGRAM_GRANT_KEY the /token endpoint mints
/// from — distinct from the provider_keys 'deepgram' key that /key serves.
function makeApp(grantKey?: string) {
  const db = openDb({ url: ':memory:' });
  runMigrations(db);
  const log = createLogger('test');
  const mailer = new ConsoleMailer(log);
  const config: Config = { ...baseConfig, DEEPGRAM_GRANT_KEY: grantKey };
  const app = createApp({ db, mailer, config, log, version: 'test' });
  return { db, app };
}

describe('GET /v1/deepgram/token', () => {
  beforeAll(async () => {
    await initCrypto();
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('mints a short-lived grant token from the dedicated grant key', async () => {
    const { app } = makeApp('dg-member-key-aaaaaaaa');

    const fetchMock = vi.fn(async (url: string | URL | Request, init?: RequestInit) => {
      expect(String(url)).toBe('https://api.deepgram.com/v1/auth/grant');
      expect(init?.method).toBe('POST');
      const headers = init?.headers as Record<string, string>;
      expect(headers.authorization).toBe('Token dg-member-key-aaaaaaaa');
      return new Response(JSON.stringify({ access_token: 'jwt-abc', expires_in: 60 }), {
        status: 200,
        headers: { 'content-type': 'application/json' },
      });
    });
    vi.stubGlobal('fetch', fetchMock);

    const res = await app.request('/v1/deepgram/token', {
      headers: { 'x-install-id': INSTALL_ID },
    });
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ access_token: 'jwt-abc', expires_in: 60 });
    expect(fetchMock).toHaveBeenCalledOnce();
  });

  it('returns 503 when no grant key is configured', async () => {
    const { app } = makeApp(undefined);
    const res = await app.request('/v1/deepgram/token', {
      headers: { 'x-install-id': INSTALL_ID },
    });
    expect(res.status).toBe(503);
  });

  it('returns 502 when the grant is rejected (e.g. key lacks the Member role)', async () => {
    const { app } = makeApp('dg-default-key-bbbbbbbb');
    vi.stubGlobal(
      'fetch',
      vi.fn(
        async () =>
          new Response(JSON.stringify({ err_code: 'FORBIDDEN', err_msg: 'Insufficient permissions.' }), {
            status: 403,
            headers: { 'content-type': 'application/json' },
          }),
      ),
    );
    const res = await app.request('/v1/deepgram/token', {
      headers: { 'x-install-id': INSTALL_ID },
    });
    expect(res.status).toBe(502);
  });

  it('never returns the raw grant key, only the minted token', async () => {
    const { app } = makeApp('dg-member-key-secret-xyz');
    vi.stubGlobal(
      'fetch',
      vi.fn(
        async () =>
          new Response(JSON.stringify({ access_token: 'jwt-only', expires_in: 60 }), {
            status: 200,
            headers: { 'content-type': 'application/json' },
          }),
      ),
    );
    const res = await app.request('/v1/deepgram/token', {
      headers: { 'x-install-id': INSTALL_ID },
    });
    const text = await res.text();
    expect(text).not.toContain('dg-member-key-secret-xyz');
    expect(text).toContain('jwt-only');
  });

  it('requires a valid install id', async () => {
    const { app } = makeApp('dg-member-key-aaaaaaaa');
    const res = await app.request('/v1/deepgram/token');
    expect(res.status).toBe(401);
  });
});

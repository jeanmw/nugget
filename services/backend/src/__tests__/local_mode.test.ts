import { randomBytes, randomUUID } from 'node:crypto';
import { beforeAll, describe, expect, it } from 'vitest';
import { createApp } from '../app.js';
import type { Config } from '../config.js';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';

const base: Config = {
  PORT: 8787,
  DATABASE_URL: ':memory:',
  SESSION_SECRET: randomBytes(48).toString('base64'),
  ARTIFACT_ENCRYPTION_KEY: randomBytes(32).toString('base64'),
  ADMIN_TOKEN: randomBytes(32).toString('base64url'),
  GOOGLE_OAUTH_REDIRECT_URL: 'http://localhost:8787/v1/integrations/google/callback',
  FROM_EMAIL: 'test@example.com',
  APP_BASE_URL: 'http://localhost:1420',
  WEB_BASE_URL: 'http://localhost:8787',
  MAGIC_LINK_TTL_MINUTES: 15,
  INVITE_TOKEN_TTL_HOURS: 168,
  NODE_ENV: 'development',
};

/// The allowlist holds someone else, so only local mode admits a new install.
function appWith(overrides: Partial<Config>) {
  const db = openDb({ url: ':memory:' });
  runMigrations(db);
  db.prepare(
    `INSERT INTO install_allowlist (install_id, status, note, added_at) VALUES (?, 'active', NULL, 1)`,
  ).run(randomUUID());
  const log = createLogger('test');
  return createApp({
    db,
    mailer: new ConsoleMailer(log),
    config: { ...base, ...overrides },
    log,
    version: 'test',
  });
}

const headers = (host: string) => ({ host, 'x-install-id': randomUUID() });

describe('local mode', () => {
  beforeAll(async () => initCrypto());

  it('admits an install that never activated', async () => {
    const res = await appWith({}).request('/v1/modes', { headers: headers('localhost:8787') });
    expect(res.status).toBe(200);
  });

  it('rejects requests addressed to another host name', async () => {
    const res = await appWith({}).request('/v1/modes', { headers: headers('evil.example:8787') });
    expect(res.status).toBe(403);
  });

  it.each([{ NODE_ENV: 'production' as const }, { BIND_HOST: '0.0.0.0' }])(
    'still requires activation when reachable by others (%o)',
    async (overrides) => {
      const res = await appWith(overrides).request('/v1/modes', {
        headers: headers('localhost:8787'),
      });
      expect(res.status).toBe(403);
      expect(await res.json()).toEqual({ error: 'install_not_authorized' });
    },
  );

  it('stores ANTHROPIC_API_KEY as the provider key without exposing it', async () => {
    const res = await appWith({ ANTHROPIC_API_KEY: 'sk-ant-test-local' }).request('/admin/keys', {
      headers: { host: 'localhost', authorization: `Bearer ${base.ADMIN_TOKEN}` },
    });
    const body = await res.text();
    expect(body).toContain('anthropic');
    expect(body).not.toContain('sk-ant-test-local');
  });
});

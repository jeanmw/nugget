import { describe, it, expect, beforeAll } from 'vitest';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp } from '../app.js';
import type { Config } from '../config.js';
import { randomBytes } from 'node:crypto';

const testConfig: Config = {
  PORT: 8787,
  DATABASE_URL: ':memory:',
  SESSION_SECRET: randomBytes(48).toString('base64'),
  ARTIFACT_ENCRYPTION_KEY: randomBytes(32).toString('base64'),
  ADMIN_TOKEN: randomBytes(32).toString('base64url'),
  RESEND_API_KEY: undefined,
  FROM_EMAIL: 'test@example.com',
  APP_BASE_URL: 'http://localhost:1420',
  WEB_BASE_URL: 'http://localhost:8787',
  MAGIC_LINK_TTL_MINUTES: 15,
  INVITE_TOKEN_TTL_HOURS: 168,
  NODE_ENV: 'test',
};

describe('POST /auth/magic-link', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('creates a magic_link row and returns ok', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);

    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const res = await app.request('/auth/magic-link', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'alice@example.com' }),
    });

    expect(res.status).toBe(200);
    const body = (await res.json()) as { ok: boolean };
    expect(body.ok).toBe(true);

    const row = db
      .prepare('SELECT email, purpose FROM magic_links WHERE email = ?')
      .get('alice@example.com') as { email: string; purpose: string } | undefined;

    expect(row).toBeDefined();
    expect(row?.email).toBe('alice@example.com');
    expect(row?.purpose).toBe('signin');

    db.close();
  });

  it('rejects invalid emails with 400', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const res = await app.request('/auth/magic-link', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'not-an-email' }),
    });
    expect(res.status).toBe(400);
    db.close();
  });
});

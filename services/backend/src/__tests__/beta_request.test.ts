import { describe, it, expect, beforeAll, vi } from 'vitest';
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

describe('POST /v1/beta-request', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('accepts a valid submission and calls the mailer once', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);

    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    const spy = vi.spyOn(mailer, 'sendBetaRequest');
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const res = await app.request('/v1/beta-request', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        email: 'alice@example.com',
        name: 'Alice',
        heardFrom: 'Twitter post by @paulg',
      }),
    });

    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ ok: true });
    expect(spy).toHaveBeenCalledTimes(1);
    expect(spy.mock.calls[0]![0]).toEqual({
      email: 'alice@example.com',
      name: 'Alice',
      heardFrom: 'Twitter post by @paulg',
    });

    db.close();
  });

  it('rejects an invalid email with 400', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);

    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const res = await app.request('/v1/beta-request', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'nope', name: 'Eve', heardFrom: 'HN' }),
    });

    expect(res.status).toBe(400);
    db.close();
  });

  it('rejects empty name with 400', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);

    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const res = await app.request('/v1/beta-request', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'a@b.co', name: '', heardFrom: 'HN' }),
    });

    expect(res.status).toBe(400);
    db.close();
  });

  it('rejects missing heardFrom with 400', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);

    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const res = await app.request('/v1/beta-request', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'a@b.co', name: 'Alice' }),
    });

    expect(res.status).toBe(400);
    db.close();
  });

  it('rejects blank-after-trim heardFrom with 400', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);

    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const res = await app.request('/v1/beta-request', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'a@b.co', name: 'Alice', heardFrom: '   ' }),
    });

    expect(res.status).toBe(400);
    db.close();
  });

  it('rate-limits after 5 requests from the same IP', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);

    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const submit = () =>
      app.request('/v1/beta-request', {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'x-forwarded-for': '203.0.113.7' },
        body: JSON.stringify({ email: 'a@b.co', name: 'Alice', heardFrom: 'HN' }),
      });

    for (let i = 0; i < 5; i++) {
      const res = await submit();
      expect(res.status).toBe(200);
    }
    const sixth = await submit();
    expect(sixth.status).toBe(429);

    db.close();
  });

  it('returns 502 when the mailer throws', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);

    const log = createLogger('test');
    const mailer = new ConsoleMailer(log);
    vi.spyOn(mailer, 'sendBetaRequest').mockRejectedValueOnce(new Error('boom'));
    const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });

    const res = await app.request('/v1/beta-request', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'c@d.co', name: 'Carol', heardFrom: 'HN' }),
    });

    expect(res.status).toBe(502);
    db.close();
  });
});

import { describe, it, expect, beforeAll } from 'vitest';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp } from '../app.js';
import { createProviderKeyService } from '../services/provider_key.service.js';
import { loadMasterKey } from '../lib/crypto.js';
import type { Config } from '../config.js';
import { randomBytes } from 'node:crypto';

const ADMIN_TOKEN = randomBytes(32).toString('base64url');
const MASTER_KEY_B64 = randomBytes(32).toString('base64');

const testConfig: Config = {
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

function makeApp() {
  const db = openDb({ url: ':memory:' });
  runMigrations(db);
  const log = createLogger('test');
  const mailer = new ConsoleMailer(log);
  const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });
  return { db, app };
}

describe('provider key admin routes', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('rejects unauthenticated calls', async () => {
    const { app } = makeApp();
    const res = await app.request('/admin/keys');
    expect(res.status).toBe(401);
  });

  it('lists empty initially and accepts a PUT then lists metadata', async () => {
    const { app } = makeApp();

    const empty = await app.request('/admin/keys', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    expect(empty.status).toBe(200);
    const emptyBody = (await empty.json()) as { keys: unknown[] };
    expect(emptyBody.keys).toEqual([]);

    const set = await app.request('/admin/keys/anthropic', {
      method: 'PUT',
      headers: {
        Authorization: `Bearer ${ADMIN_TOKEN}`,
        'content-type': 'application/json',
      },
      body: JSON.stringify({ value: 'sk-ant-test-aaaaaaaaaaaaaaaaaaaa' }),
    });
    expect(set.status).toBe(200);

    const listed = await app.request('/admin/keys', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    const body = (await listed.json()) as {
      keys: Array<{ provider: string; createdAt: number; rotatedAt: number | null }>;
    };
    expect(body.keys).toHaveLength(1);
    expect(body.keys[0]?.provider).toBe('anthropic');
    expect(body.keys[0]?.rotatedAt).toBeNull();
  });

  it('rotates an existing key and stamps rotated_at', async () => {
    const { app } = makeApp();
    const headers = {
      Authorization: `Bearer ${ADMIN_TOKEN}`,
      'content-type': 'application/json',
    };
    await app.request('/admin/keys/anthropic', {
      method: 'PUT',
      headers,
      body: JSON.stringify({ value: 'sk-ant-original-aaaaaaaa' }),
    });
    const rotate = await app.request('/admin/keys/anthropic', {
      method: 'PUT',
      headers,
      body: JSON.stringify({ value: 'sk-ant-rotated-bbbbbbbbb' }),
    });
    expect(rotate.status).toBe(200);
    const meta = (await rotate.json()) as { rotatedAt: number | null };
    expect(meta.rotatedAt).not.toBeNull();
  });

  it('rejects an unknown provider', async () => {
    const { app } = makeApp();
    const res = await app.request('/admin/keys/madeup', {
      method: 'PUT',
      headers: {
        Authorization: `Bearer ${ADMIN_TOKEN}`,
        'content-type': 'application/json',
      },
      body: JSON.stringify({ value: 'sk-whatever-aaaaaaaa' }),
    });
    expect(res.status).toBe(400);
  });

  it('rejects an empty key value', async () => {
    const { app } = makeApp();
    const res = await app.request('/admin/keys/openai', {
      method: 'PUT',
      headers: {
        Authorization: `Bearer ${ADMIN_TOKEN}`,
        'content-type': 'application/json',
      },
      body: JSON.stringify({ value: '' }),
    });
    expect(res.status).toBe(400);
  });

  it('removes a key', async () => {
    const { app } = makeApp();
    const headers = {
      Authorization: `Bearer ${ADMIN_TOKEN}`,
      'content-type': 'application/json',
    };
    await app.request('/admin/keys/openai', {
      method: 'PUT',
      headers,
      body: JSON.stringify({ value: 'sk-openai-test-aaaaaaaa' }),
    });
    const del = await app.request('/admin/keys/openai', {
      method: 'DELETE',
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    expect(del.status).toBe(200);
    const body = (await del.json()) as { removed: boolean };
    expect(body.removed).toBe(true);
  });
});

describe('ProviderKeyService internals', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('reveal returns the original plaintext and updates last_used_at', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createProviderKeyService({
      db,
      masterKey: loadMasterKey(MASTER_KEY_B64),
    });
    svc.set('deepgram', 'dg-secret-aaaaaaaa');
    const before = svc.list().find((k) => k.provider === 'deepgram');
    expect(before?.lastUsedAt).toBeNull();

    const revealed = svc.reveal('deepgram');
    expect(revealed).toBe('dg-secret-aaaaaaaa');

    const after = svc.list().find((k) => k.provider === 'deepgram');
    expect(after?.lastUsedAt).not.toBeNull();
  });

  it('reveal returns null for a missing provider', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createProviderKeyService({
      db,
      masterKey: loadMasterKey(MASTER_KEY_B64),
    });
    expect(svc.reveal('anthropic')).toBeNull();
  });
});

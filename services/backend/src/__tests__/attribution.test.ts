import { describe, it, expect, beforeAll } from 'vitest';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp } from '../app.js';
import type { Config } from '../config.js';
import { randomBytes, randomUUID } from 'node:crypto';

const ADMIN_TOKEN = randomBytes(32).toString('base64url');

const testConfig: Config = {
  PORT: 8787,
  DATABASE_URL: ':memory:',
  SESSION_SECRET: randomBytes(48).toString('base64'),
  ARTIFACT_ENCRYPTION_KEY: randomBytes(32).toString('base64'),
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

type App = ReturnType<typeof makeApp>['app'];

function postEvent(app: App, installId: string) {
  return app.request('/telemetry/events', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      events: [
        {
          install_id: installId,
          app_version: '0.1.0',
          os: 'macos',
          os_version: '15.2',
          client_ts: Date.now(),
          type: 'app_launched',
          attrs: { first_launch: true },
        },
      ],
    }),
  });
}

async function recentEmailFor(app: App, installId: string): Promise<string | null> {
  const res = await app.request('/admin/metrics.json', {
    headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
  });
  const body = (await res.json()) as {
    recentEvents: Array<{ install_id: string; email: string | null }>;
  };
  const row = body.recentEvents.find((e) => e.install_id === installId);
  return row ? row.email : null;
}

describe('manual install attribution', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('resolves the recent-events email via install_attribution for a diverged telemetry id', async () => {
    const { app } = makeApp();
    const installId = randomUUID();
    await postEvent(app, installId);

    // A telemetry id that never activated and isn't on the allowlist shows "—".
    expect(await recentEmailFor(app, installId)).toBeNull();

    const put = await app.request(`/admin/attribution/${installId}`, {
      method: 'PUT',
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}`, 'content-type': 'application/json' },
      body: JSON.stringify({ install_id: installId, email: 'teo@example.com', note: 'diverged id' }),
    });
    expect(put.status).toBe(200);

    // Now the metrics join resolves it.
    expect(await recentEmailFor(app, installId)).toBe('teo@example.com');

    const list = await app.request('/admin/attribution', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    const listed = (await list.json()) as {
      attribution: Array<{ install_id: string; email: string }>;
    };
    expect(
      listed.attribution.some((a) => a.install_id === installId && a.email === 'teo@example.com'),
    ).toBe(true);

    const del = await app.request(`/admin/attribution/${installId}`, {
      method: 'DELETE',
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    expect(del.status).toBe(200);
    expect(await recentEmailFor(app, installId)).toBeNull();
  });

  it('rejects a bad email and an install_id mismatch', async () => {
    const { app } = makeApp();
    const installId = randomUUID();

    const badEmail = await app.request(`/admin/attribution/${installId}`, {
      method: 'PUT',
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}`, 'content-type': 'application/json' },
      body: JSON.stringify({ install_id: installId, email: 'not-an-email' }),
    });
    expect(badEmail.status).toBe(400);

    const mismatch = await app.request(`/admin/attribution/${installId}`, {
      method: 'PUT',
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}`, 'content-type': 'application/json' },
      body: JSON.stringify({ install_id: randomUUID(), email: 'teo@example.com' }),
    });
    expect(mismatch.status).toBe(400);
  });

  it('requires admin auth', async () => {
    const { app } = makeApp();
    const res = await app.request('/admin/attribution');
    expect(res.status).toBe(401);
  });
});

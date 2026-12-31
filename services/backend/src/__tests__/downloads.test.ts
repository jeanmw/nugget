import { describe, it, expect, beforeAll } from 'vitest';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp } from '../app.js';
import { createMinVersionService } from '../services/min_version.service.js';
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

function makeApp() {
  const db = openDb({ url: ':memory:' });
  runMigrations(db);
  const log = createLogger('test');
  const mailer = new ConsoleMailer(log);
  const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });
  return { db, app };
}

const adminAuth = { Authorization: `Bearer ${testConfig.ADMIN_TOKEN}` };

describe('GET /admin/downloads', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('renders version-pinned R2 download links from the current min_version', async () => {
    const { db, app } = makeApp();
    createMinVersionService(db).set('0.1.0-beta.28');

    const res = await app.request('/admin/downloads', { headers: adminAuth });
    expect(res.status).toBe(200);
    expect(res.headers.get('content-type')).toContain('text/html');

    const html = await res.text();
    expect(html).toContain(
      'https://github.com/jeanmw/discovery/releases/download/v0.1.0-beta.28/Nugget_0.1.0-beta.28_universal.dmg',
    );
    expect(html).toContain(
      'https://github.com/jeanmw/discovery/releases/download/v0.1.0-beta.28/Nugget_0.1.0-beta.28_x64-setup.exe',
    );
    expect(html).toContain('0.1.0-beta.28');
  });

  it('exposes copy-to-clipboard controls for both download links', async () => {
    const { db, app } = makeApp();
    createMinVersionService(db).set('0.1.0-beta.28');

    const res = await app.request('/admin/downloads', { headers: adminAuth });
    const html = await res.text();

    expect(html).toContain(
      'data-copy="https://github.com/jeanmw/discovery/releases/download/v0.1.0-beta.28/Nugget_0.1.0-beta.28_universal.dmg"',
    );
    expect(html).toContain(
      'data-copy="https://github.com/jeanmw/discovery/releases/download/v0.1.0-beta.28/Nugget_0.1.0-beta.28_x64-setup.exe"',
    );
    expect(html).toContain('navigator.clipboard.writeText');
  });

  it('is gated behind admin auth — unauthenticated requests do not get the page', async () => {
    const { app } = makeApp();
    const res = await app.request('/admin/downloads', {
      headers: { Accept: 'text/html' },
    });
    // HTML GETs without a valid cookie/bearer are redirected to the
    // admin login rather than served the download links.
    expect(res.status).toBe(302);
    expect(res.headers.get('location')).toContain('/admin/login');
  });
});

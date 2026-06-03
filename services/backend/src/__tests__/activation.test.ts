import { describe, it, expect, beforeAll } from 'vitest';
import { randomBytes } from 'node:crypto';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp } from '../app.js';
import { createActivationService } from '../services/activation.service.js';
import type { Config } from '../config.js';
import type { DB } from '../db/index.js';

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

interface CodeRow {
  email: string;
  redeemed_at: number | null;
  redeemed_install_id: string | null;
}
interface InstallRow {
  install_id: string;
  email: string | null;
  status: string;
  auth_token_hash: string | null;
}

function freshDb(): DB {
  const db = openDb({ url: ':memory:' });
  runMigrations(db);
  return db;
}

function codeRow(db: DB, code: string): CodeRow | undefined {
  return db
    .prepare('SELECT email, redeemed_at, redeemed_install_id FROM activation_codes WHERE code = ?')
    .get(code) as CodeRow | undefined;
}

function installRow(db: DB, installId: string): InstallRow | undefined {
  return db
    .prepare(
      'SELECT install_id, email, status, auth_token_hash FROM install_allowlist WHERE install_id = ?',
    )
    .get(installId) as InstallRow | undefined;
}

describe('activation.redeem — email/code decoupling', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('redeems when the entered email matches the issued one (regression)', () => {
    const db = freshDb();
    const svc = createActivationService(db);
    const invite = svc.createInvite('alice@example.com', 'note');

    const r = svc.redeem('alice@example.com', invite.code);

    expect(r.ok).toBe(true);
    if (r.ok) {
      expect(r.result.installId).toBeTruthy();
      expect(r.result.authToken).toMatch(/^[0-9a-f]{64}$/);
    }
    db.close();
  });

  it('redeems with a DIFFERENT email and records the entered email', () => {
    const db = freshDb();
    const svc = createActivationService(db);
    const invite = svc.createInvite('invited@example.com', 'cohort-1');

    const r = svc.redeem('actual-user@other.com', invite.code);

    expect(r.ok).toBe(true);
    if (!r.ok) return;

    // The code row is marked redeemed and its email is overwritten with
    // what the user actually typed.
    const code = codeRow(db, invite.code);
    expect(code?.email).toBe('actual-user@other.com');
    expect(code?.redeemed_at).not.toBeNull();
    expect(code?.redeemed_install_id).toBe(r.result.installId);

    // The new install row carries the entered email + the issued note,
    // is active, and stores a token hash.
    const install = installRow(db, r.result.installId);
    expect(install?.email).toBe('actual-user@other.com');
    expect(install?.status).toBe('active');
    expect(install?.auth_token_hash).toBeTruthy();

    // The issued token actually resolves to the new install.
    expect(svc.resolveAuthToken(r.result.authToken)).toBe(r.result.installId);
    db.close();
  });

  it('normalizes the entered email (trim + lowercase) before recording', () => {
    const db = freshDb();
    const svc = createActivationService(db);
    const invite = svc.createInvite('invited@example.com', null);

    const r = svc.redeem('  MixedCase@Example.COM  ', invite.code);

    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(codeRow(db, invite.code)?.email).toBe('mixedcase@example.com');
    expect(installRow(db, r.result.installId)?.email).toBe('mixedcase@example.com');
    db.close();
  });

  it('accepts the code in any hyphenation/case (normalizeCode)', () => {
    const db = freshDb();
    const svc = createActivationService(db);
    const invite = svc.createInvite('invited@example.com', null);
    const messy = invite.code.replace(/-/g, '').toLowerCase();

    const r = svc.redeem('user@other.com', messy);

    expect(r.ok).toBe(true);
    db.close();
  });

  it('still enforces one-time redemption regardless of email', () => {
    const db = freshDb();
    const svc = createActivationService(db);
    const invite = svc.createInvite('invited@example.com', null);

    const first = svc.redeem('user-a@other.com', invite.code);
    expect(first.ok).toBe(true);

    // A second attempt — even with a different email — is rejected as
    // already_redeemed, and does not mint a new install.
    const second = svc.redeem('user-b@elsewhere.com', invite.code);
    expect(second.ok).toBe(false);
    if (!second.ok) expect(second.reason).toBe('already_redeemed');

    const installs = db
      .prepare('SELECT COUNT(*) AS n FROM install_allowlist')
      .get() as { n: number };
    expect(installs.n).toBe(1);
    db.close();
  });

  it('rejects an unknown code', () => {
    const db = freshDb();
    const svc = createActivationService(db);
    const r = svc.redeem('user@other.com', 'ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ');
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.reason).toBe('unknown_code');
    db.close();
  });

  it('rejects an expired code', () => {
    const db = freshDb();
    const svc = createActivationService(db);
    // Insert a code that expired an hour ago.
    const past = Date.now() - 60 * 60 * 1000;
    db.prepare(
      `INSERT INTO activation_codes
         (code, email, created_at, expires_at, redeemed_at, redeemed_install_id, attempts, note)
       VALUES (?, ?, ?, ?, NULL, NULL, 0, NULL)`,
    ).run('EXPI-RED0-0000-0000-0000-0000', 'invited@example.com', past - 1000, past);

    const r = svc.redeem('user@other.com', 'EXPI-RED0-0000-0000-0000-0000');
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.reason).toBe('expired');
    db.close();
  });
});

describe('POST /v1/activate — end to end', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('activates with a non-matching email and returns install_id + auth_token', async () => {
    const db = freshDb();
    const svc = createActivationService(db);
    const invite = svc.createInvite('invited@example.com', null);

    const log = createLogger('test');
    const app = createApp({
      db,
      mailer: new ConsoleMailer(log),
      config: testConfig,
      log,
      version: 'test',
    });

    const res = await app.request('/v1/activate', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'someone-else@other.com', code: invite.code }),
    });

    expect(res.status).toBe(200);
    const body = (await res.json()) as { install_id: string; auth_token: string };
    expect(body.install_id).toBeTruthy();
    expect(body.auth_token).toMatch(/^[0-9a-f]{64}$/);
    expect(installRow(db, body.install_id)?.email).toBe('someone-else@other.com');

    // Re-redeeming the same code is a generic 401 (already_redeemed).
    const again = await app.request('/v1/activate', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ email: 'someone-else@other.com', code: invite.code }),
    });
    expect(again.status).toBe(401);
    db.close();
  });
});

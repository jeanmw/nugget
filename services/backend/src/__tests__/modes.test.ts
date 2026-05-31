import { describe, it, expect, beforeAll } from 'vitest';
import { randomBytes, randomUUID, createHash } from 'node:crypto';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp } from '../app.js';
import { createCustomModeService } from '../services/custom_mode.service.js';
import type { Config } from '../config.js';
import type { DB } from '../db/index.js';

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

interface SeededInstall {
  installId: string;
  token: string;
  headers: Record<string, string>;
}

function seedActivatedInstall(db: DB): SeededInstall {
  const installId = randomUUID();
  const token = randomBytes(32).toString('hex');
  const tokenHash = createHash('sha256').update(token, 'utf8').digest('hex');
  const now = Date.now();
  db.prepare(
    `INSERT INTO install_allowlist
       (install_id, status, note, added_at, email, auth_token_hash, activated_at)
     VALUES (?, 'active', NULL, ?, ?, ?, ?)`,
  ).run(installId, now, `${installId}@test`, tokenHash, now);
  return {
    installId,
    token,
    headers: {
      Authorization: `Bearer ${token}`,
      'X-Install-Id': installId,
      'content-type': 'application/json',
    },
  };
}

function samplePayload(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: 'cm_sample',
    slug: 'vc-pitch-coach',
    label: 'VC Pitch Coach',
    emoji: 'M',
    accent_color: '#abcdef',
    persona: 'VC taking pitches from founders',
    one_liner: 'Catches hype-wooing and TAM handwaving.',
    coach_rules: [],
    guidance_focus: [],
    shared_triggers: [],
    nudge_level: 3,
    source: {
      free_form_description: 'Coach me on VC-side pitch meetings.',
      ingested_urls: [],
      compiled_at: 0,
      compiler_model: 'claude-sonnet-4-6',
    },
    version: 1,
    ...overrides,
  };
}

describe('CustomModeService internals', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('create → list → get round trip', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installId = randomUUID();

    const created = svc.create(installId, {
      slug: 'vc-pitch-coach',
      label: 'VC Pitch Coach',
      payload: samplePayload(),
    });
    expect(created.id).toMatch(/^cm_/);
    expect(created.version).toBe(1);
    expect(created.created_at).toBeGreaterThan(0);
    expect(created.updated_at).toBe(created.created_at);

    const listed = svc.list(installId);
    expect(listed).toHaveLength(1);
    expect(listed[0]?.id).toBe(created.id);

    const fetched = svc.get(installId, created.id);
    expect(fetched?.label).toBe('VC Pitch Coach');
    expect((fetched?.payload as { slug: string }).slug).toBe('vc-pitch-coach');
  });

  it('list is scoped to install_id', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installA = randomUUID();
    const installB = randomUUID();

    svc.create(installA, { slug: 'one', label: 'One', payload: samplePayload() });
    svc.create(installA, { slug: 'two', label: 'Two', payload: samplePayload() });

    expect(svc.list(installA)).toHaveLength(2);
    expect(svc.list(installB)).toEqual([]);
  });

  it('update bumps version and updated_at', async () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installId = randomUUID();
    const created = svc.create(installId, {
      slug: 'm',
      label: 'M',
      payload: samplePayload(),
    });

    await new Promise((r) => setTimeout(r, 5));

    const updated = svc.update(installId, created.id, { label: 'M2' });
    expect(updated?.version).toBe(2);
    expect(updated?.label).toBe('M2');
    expect(updated!.updated_at).toBeGreaterThan(created.updated_at);
  });

  it('update returns null for unknown id', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installId = randomUUID();
    const result = svc.update(installId, 'cm_nope', { label: 'x' });
    expect(result).toBeNull();
  });

  it('delete is soft — row stays in sqlite but disappears from list/get', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installId = randomUUID();
    const created = svc.create(installId, {
      slug: 'm',
      label: 'M',
      payload: samplePayload(),
    });

    expect(svc.remove(installId, created.id)).toBe(true);
    expect(svc.list(installId)).toEqual([]);
    expect(svc.get(installId, created.id)).toBeNull();

    const raw = db
      .prepare<[string], { id: string; deleted_at: number | null }>(
        'SELECT id, deleted_at FROM custom_modes WHERE id = ?',
      )
      .get(created.id);
    expect(raw?.id).toBe(created.id);
    expect(raw?.deleted_at).not.toBeNull();
  });

  it('delete returns false on second call (idempotent surface)', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installId = randomUUID();
    const created = svc.create(installId, {
      slug: 'm',
      label: 'M',
      payload: samplePayload(),
    });
    expect(svc.remove(installId, created.id)).toBe(true);
    expect(svc.remove(installId, created.id)).toBe(false);
  });

  it('appends -2, -3 on slug collision within an install', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installId = randomUUID();

    const a = svc.create(installId, { slug: 'vc', label: 'A', payload: samplePayload() });
    const b = svc.create(installId, { slug: 'vc', label: 'B', payload: samplePayload() });
    const c = svc.create(installId, { slug: 'vc', label: 'C', payload: samplePayload() });

    expect(a.slug).toBe('vc');
    expect(b.slug).toBe('vc-2');
    expect(c.slug).toBe('vc-3');
  });

  it('slug uniqueness is per-install (same slug in two installs is fine)', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installA = randomUUID();
    const installB = randomUUID();

    const a = svc.create(installA, { slug: 'vc', label: 'A', payload: samplePayload() });
    const b = svc.create(installB, { slug: 'vc', label: 'B', payload: samplePayload() });
    expect(a.slug).toBe('vc');
    expect(b.slug).toBe('vc');
  });

  it('rejects payloads that are not JSON objects', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createCustomModeService(db);
    const installId = randomUUID();

    for (const bad of [null, [], 'a string', 42, true]) {
      expect(() =>
        svc.create(installId, {
          slug: 's',
          label: 'L',
          payload: bad as unknown,
        }),
      ).toThrow();
    }
  });
});

describe('/v1/modes routes', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('rejects calls without an install id', async () => {
    const { app } = makeApp();
    const res = await app.request('/v1/modes');
    expect(res.status).toBe(401);
  });

  it('rejects calls with an invalid Bearer token', async () => {
    const { db, app } = makeApp();
    const { installId } = seedActivatedInstall(db);
    const res = await app.request('/v1/modes', {
      headers: {
        Authorization: 'Bearer not-a-real-token',
        'X-Install-Id': installId,
      },
    });
    expect(res.status).toBe(401);
  });

  it('rejects when the Bearer token belongs to a different install', async () => {
    const { db, app } = makeApp();
    const a = seedActivatedInstall(db);
    const b = seedActivatedInstall(db);
    const res = await app.request('/v1/modes', {
      headers: {
        Authorization: `Bearer ${a.token}`,
        'X-Install-Id': b.installId,
      },
    });
    expect(res.status).toBe(401);
  });

  it('round-trips a CustomMode payload through POST → GET list → GET id', async () => {
    const { db, app } = makeApp();
    const { headers } = seedActivatedInstall(db);

    const create = await app.request('/v1/modes', {
      method: 'POST',
      headers,
      body: JSON.stringify({ payload: samplePayload() }),
    });
    expect(create.status).toBe(201);
    const created = (await create.json()) as { slug: string; label: string };
    expect(created.slug).toBe('vc-pitch-coach');

    const list = await app.request('/v1/modes', { headers });
    expect(list.status).toBe(200);
    const body = (await list.json()) as { modes: Array<{ slug: string }> };
    expect(body.modes).toHaveLength(1);
    expect(body.modes[0]?.slug).toBe('vc-pitch-coach');
  });

  it('GET /:id 404s for another install', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const other = seedActivatedInstall(db);

    const create = await app.request('/v1/modes', {
      method: 'POST',
      headers: author.headers,
      body: JSON.stringify({ payload: samplePayload() }),
    });
    expect(create.status).toBe(201);
    const created = (await create.json()) as { id: string };

    const cross = await app.request(`/v1/modes/${encodeURIComponent(created.id)}`, {
      headers: other.headers,
    });
    expect(cross.status).toBe(404);
  });

  it('PUT bumps version and preserves updated payload fields', async () => {
    const { db, app } = makeApp();
    const { headers } = seedActivatedInstall(db);

    const create = await app.request('/v1/modes', {
      method: 'POST',
      headers,
      body: JSON.stringify({ payload: samplePayload() }),
    });
    const created = (await create.json()) as { id: string; version: number };

    const put = await app.request(`/v1/modes/${created.id}`, {
      method: 'PUT',
      headers,
      body: JSON.stringify({
        payload: samplePayload({ label: 'Renamed', version: 2, nudge_level: 1 }),
        label: 'Renamed',
      }),
    });
    expect(put.status).toBe(200);
    const updated = (await put.json()) as { label: string; nudge_level: number };
    expect(updated.label).toBe('Renamed');
    expect(updated.nudge_level).toBe(1);

    const row = db
      .prepare<[string], { version: number }>(
        'SELECT version FROM custom_modes WHERE id = ?',
      )
      .get(created.id);
    expect(row?.version).toBe(2);
  });

  it('DELETE returns 204 and removes from the list', async () => {
    const { db, app } = makeApp();
    const { headers } = seedActivatedInstall(db);

    const create = await app.request('/v1/modes', {
      method: 'POST',
      headers,
      body: JSON.stringify({ payload: samplePayload() }),
    });
    const created = (await create.json()) as { id: string };

    const del = await app.request(`/v1/modes/${created.id}`, {
      method: 'DELETE',
      headers,
    });
    expect(del.status).toBe(204);

    const list = await app.request('/v1/modes', { headers });
    const body = (await list.json()) as { modes: unknown[] };
    expect(body.modes).toEqual([]);
  });

  it('POST rejects a payload that is not an object', async () => {
    const { db, app } = makeApp();
    const { headers } = seedActivatedInstall(db);
    const res = await app.request('/v1/modes', {
      method: 'POST',
      headers,
      body: JSON.stringify({ payload: 'not-an-object' }),
    });
    expect(res.status).toBe(400);
  });

  it('POST rejects when slug + label cannot be derived', async () => {
    const { db, app } = makeApp();
    const { headers } = seedActivatedInstall(db);
    const res = await app.request('/v1/modes', {
      method: 'POST',
      headers,
      body: JSON.stringify({ payload: { foo: 'bar' } }),
    });
    expect(res.status).toBe(400);
  });

  it('legacy pre-activation path admits installs when no Bearer is sent and allowlist is empty', async () => {
    const { app } = makeApp();
    const installId = randomUUID();
    const res = await app.request('/v1/modes', {
      headers: { 'X-Install-Id': installId },
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { modes: unknown[] };
    expect(body.modes).toEqual([]);
  });
});

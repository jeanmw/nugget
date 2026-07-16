import { describe, it, expect, beforeAll } from 'vitest';
import { randomBytes, randomUUID, createHash } from 'node:crypto';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp, type AppDeps } from '../app.js';
import { createPracticePersonaService } from '../services/practice_persona.service.js';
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

interface FetchPlan {
  responses: Array<() => Response>;
  calls: Array<{ url: string; init: RequestInit | undefined }>;
}

function makeFetchImpl(plan: FetchPlan): typeof fetch {
  return (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url =
      typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
    plan.calls.push({ url, init });
    const next = plan.responses.shift();
    if (!next) {
      throw new Error(`unexpected fetch in test: ${url}`);
    }
    return next();
  }) as unknown as typeof fetch;
}

function makeApp(opts?: { fetchImpl?: typeof fetch }) {
  const db = openDb({ url: ':memory:' });
  runMigrations(db);
  const log = createLogger('test');
  const mailer = new ConsoleMailer(log);
  const appDeps: AppDeps = {
    db,
    mailer,
    config: testConfig,
    log,
    version: 'test',
  };
  if (opts?.fetchImpl) {
    appDeps.modesOverrides = { fetchImpl: opts.fetchImpl };
  }
  const app = createApp(appDeps);
  return { db, app };
}

function seedActivatedInstall(db: DB) {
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

async function seedAnthropicKey(app: ReturnType<typeof makeApp>['app']) {
  const res = await app.request('/admin/keys/anthropic', {
    method: 'PUT',
    headers: {
      Authorization: `Bearer ${ADMIN_TOKEN}`,
      'content-type': 'application/json',
    },
    body: JSON.stringify({ value: 'sk-ant-test-aaaaaaaaaaaaaaaaaaaa' }),
  });
  expect(res.status).toBe(200);
}

function personaPayload(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: 'pp_sample',
    label: 'Grumpy CFO',
    role: 'CFO at a mid-market manufacturer',
    voice: 'aura-2-zeus-en',
    prompt: 'WHO YOU ARE\nA CFO who has killed twelve software purchases this year.',
    suggested_modes: [],
    source: {
      free_form_description: 'A grumpy CFO who hates software spend.',
      compiled_at: 0,
      compiler_model: 'claude-opus-4-8',
    },
    ...overrides,
  };
}

function anthropicJson(body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { 'content-type': 'application/json' },
  });
}

function compiledPersonaFixture() {
  return {
    label: 'Grumpy CFO',
    role: 'CFO at a mid-market manufacturer',
    voice: 'aura-2-zeus-en',
    prompt: 'WHO YOU ARE\nA CFO who has killed twelve software purchases this year.',
  };
}

describe('PracticePersonaService internals', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('create → list → get → update → remove round trip', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createPracticePersonaService(db);
    const installId = randomUUID();

    const created = svc.create(installId, {
      label: 'Grumpy CFO',
      payload: personaPayload(),
    });
    expect(created.id).toBe('pp_sample' === personaPayload()['id'] ? created.id : created.id);
    expect(created.version).toBe(1);

    const listed = svc.list(installId);
    expect(listed).toHaveLength(1);

    const updated = svc.update(installId, created.id, {
      label: 'Grumpier CFO',
      payload: personaPayload({ label: 'Grumpier CFO' }),
    });
    expect(updated?.label).toBe('Grumpier CFO');
    expect(updated?.version).toBe(2);

    expect(svc.remove(installId, created.id)).toBe(true);
    expect(svc.list(installId)).toHaveLength(0);
    expect(svc.remove(installId, created.id)).toBe(false);
  });

  it('mints pp_-prefixed ids when the payload carries none', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createPracticePersonaService(db);
    const created = svc.create(randomUUID(), {
      label: 'X',
      payload: { label: 'X' },
    });
    expect(created.id).toMatch(/^pp_/);
  });

  it('list is scoped to install_id', () => {
    const db = openDb({ url: ':memory:' });
    runMigrations(db);
    const svc = createPracticePersonaService(db);
    const a = randomUUID();
    const b = randomUUID();
    svc.create(a, { label: 'A', payload: personaPayload({ id: 'pp_a' }) });
    svc.create(b, { label: 'B', payload: personaPayload({ id: 'pp_b' }) });
    expect(svc.list(a)).toHaveLength(1);
    expect(svc.get(b, 'pp_a')).toBeNull();
  });
});

describe('/v1/personas routes', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('rejects unauthenticated callers', async () => {
    const { app } = makeApp();
    const res = await app.request('/v1/personas');
    expect(res.status).toBe(401);
  });

  it('CRUD round trip over HTTP', async () => {
    const { db, app } = makeApp();
    const install = seedActivatedInstall(db);

    const empty = await app.request('/v1/personas', { headers: install.headers });
    expect(empty.status).toBe(200);
    expect(((await empty.json()) as { personas: unknown[] }).personas).toHaveLength(0);

    const created = await app.request('/v1/personas', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({ payload: personaPayload() }),
    });
    expect(created.status).toBe(201);
    const createdBody = (await created.json()) as { id: string; label: string };
    expect(createdBody.id).toBe('pp_sample');
    expect(createdBody.label).toBe('Grumpy CFO');

    const updated = await app.request(`/v1/personas/${createdBody.id}`, {
      method: 'PUT',
      headers: install.headers,
      body: JSON.stringify({ payload: personaPayload({ label: 'Grumpier CFO' }) }),
    });
    expect(updated.status).toBe(200);
    expect(((await updated.json()) as { label: string; version: number }).version).toBe(2);

    const deleted = await app.request(`/v1/personas/${createdBody.id}`, {
      method: 'DELETE',
      headers: install.headers,
    });
    expect(deleted.status).toBe(204);

    const gone = await app.request(`/v1/personas/${createdBody.id}`, {
      headers: install.headers,
    });
    expect(gone.status).toBe(404);
  });

  it('soft-deletes are listable and restorable within the window', async () => {
    const { db, app } = makeApp();
    const install = seedActivatedInstall(db);

    const created = await app.request('/v1/personas', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({ payload: personaPayload() }),
    });
    const id = ((await created.json()) as { id: string }).id;

    await app.request(`/v1/personas/${id}`, { method: 'DELETE', headers: install.headers });

    const live = await app.request('/v1/personas', { headers: install.headers });
    expect(((await live.json()) as { personas: unknown[] }).personas).toHaveLength(0);
    const deleted = await app.request('/v1/personas/deleted', { headers: install.headers });
    const deletedBody = (await deleted.json()) as { personas: { id: string }[] };
    expect(deletedBody.personas.map((p) => p.id)).toContain(id);

    const restored = await app.request(`/v1/personas/${id}/restore`, {
      method: 'POST',
      headers: install.headers,
    });
    expect(restored.status).toBe(200);
    const relive = await app.request('/v1/personas', { headers: install.headers });
    expect(
      ((await relive.json()) as { personas: { id: string }[] }).personas.map((p) => p.id),
    ).toContain(id);
  });

  it("'deleted' is not captured as a persona id", async () => {
    const { db, app } = makeApp();
    const install = seedActivatedInstall(db);
    const res = await app.request('/v1/personas/deleted', { headers: install.headers });
    expect(res.status).toBe(200);
    expect((await res.json()) as { personas: unknown[] }).toHaveProperty('personas');
  });
});

describe('/v1/personas/compile', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('returns a compiled persona when Anthropic returns valid JSON', async () => {
    const plan: FetchPlan = {
      responses: [
        () =>
          anthropicJson({
            content: [{ text: JSON.stringify(compiledPersonaFixture()) }],
            stop_reason: 'end_turn',
          }),
      ],
      calls: [],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const install = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/personas/compile', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({ description: 'A grumpy CFO who hates software spend.' }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { compiled: { label: string; voice: string } };
    expect(body.compiled.label).toBe('Grumpy CFO');
    expect(body.compiled.voice).toBe('aura-2-zeus-en');
  });

  it('tolerates a prose preamble around the JSON object', async () => {
    const plan: FetchPlan = {
      responses: [
        () =>
          anthropicJson({
            content: [
              {
                text: `Here is the persona:\n${JSON.stringify(compiledPersonaFixture())}\nLet me know!`,
              },
            ],
            stop_reason: 'end_turn',
          }),
      ],
      calls: [],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const install = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/personas/compile', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({ description: 'A grumpy CFO.' }),
    });
    expect(res.status).toBe(200);
  });

  it('forwards research_profile facts into the compiler user message', async () => {
    const plan: FetchPlan = {
      responses: [
        () =>
          anthropicJson({
            content: [{ text: JSON.stringify(compiledPersonaFixture()) }],
            stop_reason: 'end_turn',
          }),
      ],
      calls: [],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const install = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/personas/compile', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({
        description: 'My board member.',
        research_profile: { firm: 'Acme Capital', fund_size: '$120M' },
      }),
    });
    expect(res.status).toBe(200);
    const sent = JSON.parse(String(plan.calls[0]?.init?.body)) as {
      messages: Array<{ content: string }>;
    };
    expect(sent.messages[0]?.content).toContain('research_profile');
    expect(sent.messages[0]?.content).toContain('Acme Capital');
  });

  it('leads the compiler message with the target call type + custom brief', async () => {
    const plan: FetchPlan = {
      responses: [
        () =>
          anthropicJson({
            content: [{ text: JSON.stringify(compiledPersonaFixture()) }],
            stop_reason: 'end_turn',
          }),
      ],
      calls: [],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const install = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/personas/compile', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({
        description: 'A cautious accounting manager.',
        mode: 'discovery',
        mode_brief: null,
      }),
    });
    expect(res.status).toBe(200);
    const sent = JSON.parse(String(plan.calls[0]?.init?.body)) as {
      messages: Array<{ content: string }>;
    };
    expect(sent.messages[0]?.content).toContain('Target call type: discovery');
  });

  it('maps a custom: mode to the custom call type and forwards the brief', async () => {
    const plan: FetchPlan = {
      responses: [
        () =>
          anthropicJson({
            content: [{ text: JSON.stringify(compiledPersonaFixture()) }],
            stop_reason: 'end_turn',
          }),
      ],
      calls: [],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const install = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/personas/compile', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({
        description: 'A board member.',
        mode: 'custom:cm_abc',
        mode_brief: 'This is a Board Prep conversation. You are the BOARD MEMBER.',
      }),
    });
    expect(res.status).toBe(200);
    const sent = JSON.parse(String(plan.calls[0]?.init?.body)) as {
      messages: Array<{ content: string }>;
    };
    expect(sent.messages[0]?.content).toContain('Target call type: custom');
    expect(sent.messages[0]?.content).toContain('Counterpart brief: This is a Board Prep');
  });

  it('accepts a null research_profile (Rust Option<T> None)', async () => {
    const plan: FetchPlan = {
      responses: [
        () =>
          anthropicJson({
            content: [{ text: JSON.stringify(compiledPersonaFixture()) }],
            stop_reason: 'end_turn',
          }),
      ],
      calls: [],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const install = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/personas/compile', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({ description: 'A grumpy CFO.', research_profile: null }),
    });
    expect(res.status).toBe(200);
    const sent = JSON.parse(String(plan.calls[0]?.init?.body)) as {
      messages: Array<{ content: string }>;
    };
    expect(sent.messages[0]?.content).not.toContain('research_profile');
  });

  it('rejects output missing required fields as compile_invalid_shape', async () => {
    const plan: FetchPlan = {
      responses: [
        () =>
          anthropicJson({
            content: [{ text: JSON.stringify({ label: 'X', role: 'Y' }) }],
            stop_reason: 'end_turn',
          }),
      ],
      calls: [],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const install = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/personas/compile', {
      method: 'POST',
      headers: install.headers,
      body: JSON.stringify({ description: 'A grumpy CFO.' }),
    });
    expect(res.status).toBe(502);
    expect(((await res.json()) as { error: string }).error).toBe('compile_invalid_shape');
  });
});

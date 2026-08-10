import { describe, it, expect, beforeAll } from 'vitest';
import { randomBytes, randomUUID, createHash } from 'node:crypto';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { initCrypto } from '../lib/crypto.js';
import { ConsoleMailer } from '../lib/mailer.js';
import { createLogger } from '../logger.js';
import { createApp, type AppDeps } from '../app.js';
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
    const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
    plan.calls.push({ url, init });
    const next = plan.responses.shift();
    if (!next) {
      throw new Error(`unexpected fetch in test: ${url}`);
    }
    return next();
  }) as unknown as typeof fetch;
}

type DnsLookupFn = (
  hostname: string,
) => Promise<Array<{ address: string; family: number }>>;

function makeApp(opts?: {
  fetchImpl?: typeof fetch;
  dnsLookup?: DnsLookupFn;
}) {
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
  if (opts?.fetchImpl || opts?.dnsLookup) {
    appDeps.modesOverrides = {
      ...(opts.fetchImpl ? { fetchImpl: opts.fetchImpl } : {}),
      ...(opts.dnsLookup ? { dnsLookup: opts.dnsLookup } : {}),
    };
  }
  const app = createApp(appDeps);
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

function samplePayload(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: 'cm_sample',
    slug: 'vc-pitch-coach',
    label: 'VC Pitch Coach',
    emoji: 'M',
    accent_color: '#abcdef',
    persona: 'VC taking pitches from founders',
    one_liner: 'Catches hype-wooing and TAM handwaving.',
    coach_rules: [
      { id: 'VC-01', name: 'TAM handwave', family: 'pin-to-past' },
    ],
    guidance_focus: ['traction'],
    shared_triggers: [],
    nudge_level: 3,
    source: {
      free_form_description: 'Coach me on VC-side pitch meetings.',
      ingested_urls: [
        { url: 'https://ref.example/post', title: 'Pitch Tips', summary: 'short summary' },
      ],
      compiled_at: 0,
      compiler_model: 'claude-sonnet-4-6',
    },
    version: 1,
    ...overrides,
  };
}

function anthropicJson(body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { 'content-type': 'application/json' },
  });
}

function compiledModeFixture() {
  return {
    label: 'VC Pitch Coach',
    emoji: '💸',
    accent_color: '#7c3aed',
    persona: 'Seed-stage VC',
    one_liner: 'Catch hype and fuzzy TAM math.',
    coach_rules: [{ id: 'VC-01', name: 'TAM handwave' }],
    guidance_focus: ['traction'],
    shared_triggers: [],
  };
}

describe('/v1/modes/compile', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('returns a compiled mode when Anthropic returns valid JSON', async () => {
    const fixture = compiledModeFixture();
    const plan: FetchPlan = {
      calls: [],
      responses: [() => anthropicJson({ content: [{ text: JSON.stringify(fixture) }] })],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/compile', {
      method: 'POST',
      headers,
      body: JSON.stringify({ description: 'I am a seed VC.' }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { compiled: { label: string } };
    expect(body.compiled.label).toBe('VC Pitch Coach');
    expect(plan.calls).toHaveLength(1);
    expect(plan.calls[0]?.url).toBe('https://api.anthropic.com/v1/messages');
  });

  it('passes through seat labels and per-rule target', async () => {
    const fixture = {
      ...compiledModeFixture(),
      user_label: 'YOU',
      counterpart_label: 'FOUNDER',
      coach_rules: [{ id: 'VC-01', name: 'TAM handwave', target: 'counterpart' }],
    };
    const plan: FetchPlan = {
      calls: [],
      responses: [() => anthropicJson({ content: [{ text: JSON.stringify(fixture) }] })],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/compile', {
      method: 'POST',
      headers,
      body: JSON.stringify({ description: 'I am a seed VC; catch the founder hype.' }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as {
      compiled: { user_label: string; counterpart_label: string; coach_rules: { target: string }[] };
    };
    expect(body.compiled.user_label).toBe('YOU');
    expect(body.compiled.counterpart_label).toBe('FOUNDER');
    expect(body.compiled.coach_rules[0]?.target).toBe('counterpart');
  });

  it('strips ```json fences from Anthropic content', async () => {
    const fixture = compiledModeFixture();
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          anthropicJson({
            content: [{ text: '```json\n' + JSON.stringify(fixture) + '\n```' }],
          }),
      ],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/compile', {
      method: 'POST',
      headers,
      body: JSON.stringify({ description: 'desc' }),
    });
    expect(res.status).toBe(200);
  });

  it('returns 502 when Anthropic returns unparseable text', async () => {
    const plan: FetchPlan = {
      calls: [],
      responses: [() => anthropicJson({ content: [{ text: 'this is not json' }] })],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/compile', {
      method: 'POST',
      headers,
      body: JSON.stringify({ description: 'desc' }),
    });
    expect(res.status).toBe(502);
  });

  it('returns 502 when Anthropic returns JSON of wrong shape', async () => {
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () => anthropicJson({ content: [{ text: JSON.stringify({ label: 'no rules' }) }] }),
      ],
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/compile', {
      method: 'POST',
      headers,
      body: JSON.stringify({ description: 'desc' }),
    });
    expect(res.status).toBe(502);
  });

  it('rate-limits after 5 calls per install', async () => {
    const fixture = compiledModeFixture();
    const plan: FetchPlan = {
      calls: [],
      responses: Array.from({ length: 6 }, () => () =>
        anthropicJson({ content: [{ text: JSON.stringify(fixture) }] }),
      ),
    };
    const { db, app } = makeApp({ fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    for (let i = 0; i < 5; i++) {
      const ok = await app.request('/v1/modes/compile', {
        method: 'POST',
        headers,
        body: JSON.stringify({ description: 'd' }),
      });
      expect(ok.status).toBe(200);
    }
    const limited = await app.request('/v1/modes/compile', {
      method: 'POST',
      headers,
      body: JSON.stringify({ description: 'd' }),
    });
    expect(limited.status).toBe(429);
  });

  it('rejects when the body schema is wrong', async () => {
    const { db, app } = makeApp();
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/compile', {
      method: 'POST',
      headers,
      body: JSON.stringify({}),
    });
    expect(res.status).toBe(400);
  });

  it('503 when no anthropic key configured', async () => {
    const { db, app } = makeApp();
    const { headers } = seedActivatedInstall(db);
    const res = await app.request('/v1/modes/compile', {
      method: 'POST',
      headers,
      body: JSON.stringify({ description: 'd' }),
    });
    expect(res.status).toBe(503);
  });
});

describe('/v1/modes/ingest-url', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  const publicIpv4: DnsLookupFn = async () => [{ address: '93.184.216.34', family: 4 }];

  it('rejects non-https URLs', async () => {
    const { db, app } = makeApp({ dnsLookup: publicIpv4 });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'http://example.com/page' }),
    });
    expect(res.status).toBe(400);
  });

  it('rejects URLs that resolve to a private IP', async () => {
    const privateIp: DnsLookupFn = async () => [{ address: '127.0.0.1', family: 4 }];
    const { db, app } = makeApp({ dnsLookup: privateIp });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://intranet.example/page' }),
    });
    expect(res.status).toBe(400);
    const body = (await res.json()) as { error: string };
    expect(body.error).toBe('private_address_blocked');
  });

  it('rejects literal IPv4 loopback in URL', async () => {
    const { db, app } = makeApp({ dnsLookup: publicIpv4 });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://127.0.0.1/' }),
    });
    expect(res.status).toBe(400);
    const body = (await res.json()) as { error: string };
    expect(body.error).toBe('private_address_blocked');
  });

  it('rejects literal IPv6 loopback in URL', async () => {
    const { db, app } = makeApp({ dnsLookup: publicIpv4 });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://[::1]/' }),
    });
    expect(res.status).toBe(400);
    const body = (await res.json()) as { error: string };
    expect(body.error).toBe('private_address_blocked');
  });

  it('rejects disallowed content-types (e.g. image/png)', async () => {
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response(Buffer.from([0x89, 0x50, 0x4e, 0x47]), {
            status: 200,
            headers: { 'content-type': 'image/png' },
          }),
      ],
    };
    const { db, app } = makeApp({
      dnsLookup: publicIpv4,
      fetchImpl: makeFetchImpl(plan),
    });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://example.com/logo.png' }),
    });
    expect(res.status).toBe(400);
    const body = (await res.json()) as { error: string };
    expect(body.error).toBe('disallowed_content_type');
  });

  // purpose: 'call_context' is the extraction a live coach consumes. The
  // assertions that matter are the ones protecting the methodology: claims
  // stay labelled as claims, and a content-free page reports itself rather
  // than returning a summary inferred from the domain.
  it('call_context: quarantines claims and surfaces named entities', async () => {
    const html =
      '<html><head><title>Acme</title></head><body><p>Acme Flow saves teams 10 hours a week.</p></body></html>';
    const extraction = {
      title: 'Acme — Ops automation',
      insufficient_content: false,
      who_they_are: 'Acme sells ops automation to mid-market logistics teams.',
      named_entities: ['Acme Flow', 'Riley Chen (VP Ops)'],
      their_vocabulary: ['lane'],
      stated_claims: ['Teams save 10 hours a week'],
      not_stated: ['pricing'],
    };
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response(html, {
            status: 200,
            headers: { 'content-type': 'text/html; charset=utf-8' },
          }),
        () => anthropicJson({ content: [{ text: JSON.stringify(extraction) }] }),
      ],
    };
    const { db, app } = makeApp({ dnsLookup: publicIpv4, fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://acme.com', purpose: 'call_context' }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as {
      ingested: { summary: string; key_concepts: string[]; insufficient_content?: boolean };
    };
    // The claim must never read as established fact.
    expect(body.ingested.summary).toContain('THEY CLAIM');
    expect(body.ingested.summary).toContain('10 hours a week');
    expect(body.ingested.summary).toContain('NOT STATED');
    // Entities are what let the coach avoid flagging real names as vague.
    expect(body.ingested.key_concepts).toContain('Acme Flow');
    expect(body.ingested.key_concepts).toContain('lane');
    expect(body.ingested.insufficient_content).toBe(false);
  });

  // Modelled on a real client-rendered site: 72KB of HTML reduced to ~500
  // chars, nearly all navigation, with one tagline and one product name
  // surviving. Those fragments are exactly what stops the coach flagging a
  // real product name as vague, so they must be kept — labelled, not dropped.
  it('call_context: a thin page keeps its fragments and is marked partial', async () => {
    const html =
      '<html><head><title>Home | Arena Physica</title></head><body><nav>Thesis Product Services</nav>' +
      '<p>Atlas RF Studio is now in Beta! Advance humanity&rsquo;s rate of hardware innovation</p></body></html>';
    const extraction = {
      title: 'Arena Physica',
      insufficient_content: false,
      content_coverage: 'partial',
      who_they_are: 'Hardware innovation. Their tagline is "advance humanity\'s rate of hardware innovation".',
      named_entities: ['Arena Physica', 'Atlas RF Studio'],
      their_vocabulary: [],
      stated_claims: ['Atlas RF Studio is in beta'],
      not_stated: ['what the product does', 'pricing', 'customers'],
    };
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response(html, {
            status: 200,
            headers: { 'content-type': 'text/html; charset=utf-8' },
          }),
        () => anthropicJson({ content: [{ text: JSON.stringify(extraction) }] }),
      ],
    };
    const { db, app } = makeApp({ dnsLookup: publicIpv4, fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://arenaphysica.com', purpose: 'call_context' }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as {
      ingested: { summary: string; key_concepts: string[]; insufficient_content?: boolean };
    };
    // The fragments survive — this is the whole point.
    expect(body.ingested.insufficient_content).toBe(false);
    expect(body.ingested.key_concepts).toContain('Atlas RF Studio');
    expect(body.ingested.summary).toContain('hardware innovation');
    // ...but they arrive labelled, so a two-line extract can't read as a
    // complete picture of the company.
    expect(body.ingested.summary).toContain('COVERAGE: PARTIAL');
  });

  it('call_context: short pages are marked partial even if the model says otherwise', async () => {
    const extraction = {
      title: 'Acme',
      insufficient_content: false,
      content_coverage: 'full', // model overconfident; the length floor wins
      who_they_are: 'Acme does things.',
      named_entities: ['Acme'],
      their_vocabulary: [],
      stated_claims: [],
      not_stated: [],
    };
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response('<html><body><p>Acme does things.</p></body></html>', {
            status: 200,
            headers: { 'content-type': 'text/html; charset=utf-8' },
          }),
        () => anthropicJson({ content: [{ text: JSON.stringify(extraction) }] }),
      ],
    };
    const { db, app } = makeApp({ dnsLookup: publicIpv4, fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://acme.com', purpose: 'call_context' }),
    });
    const body = (await res.json()) as { ingested: { summary: string } };
    expect(body.ingested.summary).toContain('COVERAGE: PARTIAL');
    expect(body.ingested.summary).toContain('Acme does things');
  });

  it('call_context: a content-free page reports itself instead of guessing', async () => {
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response('<html><body><nav>Home</nav></body></html>', {
            status: 200,
            headers: { 'content-type': 'text/html; charset=utf-8' },
          }),
        () =>
          anthropicJson({
            content: [
              {
                text: JSON.stringify({
                  title: 'Acme',
                  insufficient_content: true,
                  who_they_are: '',
                  named_entities: [],
                  their_vocabulary: [],
                  stated_claims: [],
                  not_stated: [],
                }),
              },
            ],
          }),
      ],
    };
    const { db, app } = makeApp({ dnsLookup: publicIpv4, fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://acme.com', purpose: 'call_context' }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as {
      ingested: { summary: string; key_concepts: string[]; insufficient_content?: boolean };
    };
    expect(body.ingested.insufficient_content).toBe(true);
    expect(body.ingested.summary).toBe('');
    expect(body.ingested.key_concepts).toEqual([]);
  });

  it('happy path: HTML page summarised via haiku', async () => {
    const html =
      '<html><head><title>Pitch Tips</title></head><body><script>x</script><p>Pitch crisply, avoid hype, anchor to past outcomes.</p></body></html>';
    const summary = {
      title: 'Pitch Tips (Haiku)',
      summary: 'A short methodology for crisp pitches.',
      key_concepts: ['anchor to past', 'avoid hype'],
    };
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response(html, {
            status: 200,
            headers: { 'content-type': 'text/html; charset=utf-8' },
          }),
        () => anthropicJson({ content: [{ text: JSON.stringify(summary) }] }),
      ],
    };
    const { db, app } = makeApp({
      dnsLookup: publicIpv4,
      fetchImpl: makeFetchImpl(plan),
    });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);

    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://example.com/post' }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as {
      ingested: { url: string; title: string; summary: string; key_concepts: string[] };
    };
    expect(body.ingested.url).toBe('https://example.com/post');
    expect(body.ingested.title).toBe('Pitch Tips (Haiku)');
    expect(body.ingested.summary).toContain('crisp');
    expect(body.ingested.key_concepts).toContain('anchor to past');
    expect(plan.calls).toHaveLength(2);
    expect(plan.calls[0]?.url).toBe('https://example.com/post');
    expect(plan.calls[1]?.url).toBe('https://api.anthropic.com/v1/messages');
  });

  it('accepts the founder_context purpose, returns prose, and dispatches the founder prompt, not call_context', async () => {
    const html =
      '<html><head><title>Nugget</title></head><body><p>Nugget coaches founders through customer discovery calls.</p></body></html>';
    const summary = {
      title: 'Nugget',
      summary: 'Nugget is a desktop app that coaches founders through customer discovery calls.',
      key_concepts: ['discovery calls', 'live coaching'],
    };
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response(html, {
            status: 200,
            headers: { 'content-type': 'text/html; charset=utf-8' },
          }),
        () => anthropicJson({ content: [{ text: JSON.stringify(summary) }] }),
      ],
    };
    const { db, app } = makeApp({ dnsLookup: publicIpv4, fetchImpl: makeFetchImpl(plan) });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({
        url: 'https://nugget.rocks',
        purpose: 'founder_context',
      }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as {
      ingested: { title: string; summary: string; key_concepts: string[] };
    };
    expect(body.ingested.title).toBe('Nugget');
    expect(body.ingested.summary).toContain('coaches founders');
    expect(body.ingested.key_concepts).toContain('discovery calls');
    expect(plan.calls).toHaveLength(2);
    expect(plan.calls[1]?.url).toBe('https://api.anthropic.com/v1/messages');
    // The response shape alone can't tell founder_context and call_context
    // apart (both return a string summary from the same mocked completion),
    // so this reads the actual dispatched request to pin which system
    // prompt was used — otherwise the test stays green even if the wrong
    // one is sent.
    const sentBody = String(plan.calls[1]?.init?.body ?? '');
    expect(sentBody).toContain("reading a founder's own company or product website");
    expect(sentBody).not.toContain('extracting reference material from a web page');
  });

  it('rejects an unknown purpose', async () => {
    const { db, app } = makeApp({ dnsLookup: publicIpv4 });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://nugget.rocks', purpose: 'nope' }),
    });
    expect(res.status).toBe(400);
  });

  it('graceful degrade for PDFs (no parsing, but 200)', async () => {
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response(Buffer.from('%PDF-1.4 stub'), {
            status: 200,
            headers: { 'content-type': 'application/pdf' },
          }),
      ],
    };
    const { db, app } = makeApp({
      dnsLookup: publicIpv4,
      fetchImpl: makeFetchImpl(plan),
    });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://example.com/doc.pdf' }),
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { ingested: { title: string; summary: string } };
    expect(body.ingested.title).toBe('doc.pdf');
    expect(body.ingested.summary.toLowerCase()).toContain('pdf parsing');
  });

  it('rejects body larger than 2 MB', async () => {
    const big = Buffer.alloc(3 * 1024 * 1024, 0x41); // 3 MB of A's
    const plan: FetchPlan = {
      calls: [],
      responses: [
        () =>
          new Response(big, {
            status: 200,
            headers: { 'content-type': 'text/html' },
          }),
      ],
    };
    const { db, app } = makeApp({
      dnsLookup: publicIpv4,
      fetchImpl: makeFetchImpl(plan),
    });
    const { headers } = seedActivatedInstall(db);
    await seedAnthropicKey(app);
    const res = await app.request('/v1/modes/ingest-url', {
      method: 'POST',
      headers,
      body: JSON.stringify({ url: 'https://example.com/huge.html' }),
    });
    expect(res.status).toBe(400);
    const body = (await res.json()) as { error: string };
    expect(body.error).toBe('body_too_large');
  });
});

describe('/v1/modes share / preview / subscribe / detach', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  async function createMode(
    app: ReturnType<typeof makeApp>['app'],
    headers: Record<string, string>,
    overrides: Record<string, unknown> = {},
  ): Promise<{ id: string }> {
    const res = await app.request('/v1/modes', {
      method: 'POST',
      headers,
      body: JSON.stringify({ payload: samplePayload(overrides) }),
    });
    expect(res.status).toBe(201);
    return (await res.json()) as { id: string };
  }

  it('owner shares, gets a token, token is idempotent', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);

    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    expect(r1.status).toBe(200);
    const b1 = (await r1.json()) as { share_token: string; share_url: string };
    expect(b1.share_token.length).toBeGreaterThan(10);
    expect(b1.share_url).toContain('/m/');

    const r2 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const b2 = (await r2.json()) as { share_token: string };
    expect(b2.share_token).toBe(b1.share_token);
  });

  it('revoke makes preview 410', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);
    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const token = ((await r1.json()) as { share_token: string }).share_token;

    const ok = await app.request(`/v1/modes/preview/${token}`);
    expect(ok.status).toBe(200);

    const del = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'DELETE',
      headers: author.headers,
    });
    expect(del.status).toBe(204);

    const gone = await app.request(`/v1/modes/preview/${token}`);
    expect(gone.status).toBe(410);
  });

  it('preview does NOT return coach_rules or free_form_description', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);
    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const token = ((await r1.json()) as { share_token: string }).share_token;

    const res = await app.request(`/v1/modes/preview/${token}`);
    expect(res.status).toBe(200);
    const body = (await res.json()) as Record<string, unknown>;
    expect(body['label']).toBe('VC Pitch Coach');
    expect(body['rule_count']).toBe(1);
    expect(body['coach_rules']).toBeUndefined();
    expect(body['source']).toBeUndefined();
    const str = JSON.stringify(body);
    expect(str).not.toContain('free_form_description');
    expect(str).not.toContain('Coach me on VC-side pitch meetings');
    expect(body['ingested_url_summaries']).toEqual([
      { url: 'https://ref.example/post', title: 'Pitch Tips', summary: 'short summary' },
    ]);
  });

  it('cannot self-subscribe', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);
    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const token = ((await r1.json()) as { share_token: string }).share_token;

    const res = await app.request(`/v1/modes/subscribe/${token}`, {
      method: 'POST',
      headers: author.headers,
    });
    expect(res.status).toBe(400);
    const body = (await res.json()) as { error: string };
    expect(body.error).toBe('cannot_subscribe_to_own_mode');
  });

  it('subscribing creates a new row; subscriber sees author edits live', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const subscriber = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);
    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const token = ((await r1.json()) as { share_token: string }).share_token;

    const sub = await app.request(`/v1/modes/subscribe/${token}`, {
      method: 'POST',
      headers: subscriber.headers,
    });
    expect(sub.status).toBe(201);
    const subRow = (await sub.json()) as {
      id: string;
      label: string;
      subscription_status?: string;
    };
    expect(subRow.id).not.toBe(created.id);
    expect(subRow.label).toBe('VC Pitch Coach');
    expect(subRow.subscription_status).toBe('active');

    const updatedPayload = samplePayload({ label: 'VC Pitch Coach v2' });
    const put = await app.request(`/v1/modes/${created.id}`, {
      method: 'PUT',
      headers: author.headers,
      body: JSON.stringify({ payload: updatedPayload, label: 'VC Pitch Coach v2' }),
    });
    expect(put.status).toBe(200);

    const list = await app.request('/v1/modes', { headers: subscriber.headers });
    const body = (await list.json()) as {
      modes: Array<{ id: string; label: string; subscription_status?: string }>;
    };
    expect(body.modes).toHaveLength(1);
    expect(body.modes[0]?.label).toBe('VC Pitch Coach v2');
    expect(body.modes[0]?.subscription_status).toBe('active');
  });

  it('author revoke → subscription_status=revoked, cached payload still returned', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const subscriber = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);
    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const token = ((await r1.json()) as { share_token: string }).share_token;
    await app.request(`/v1/modes/subscribe/${token}`, {
      method: 'POST',
      headers: subscriber.headers,
    });

    const del = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'DELETE',
      headers: author.headers,
    });
    expect(del.status).toBe(204);

    const list = await app.request('/v1/modes', { headers: subscriber.headers });
    const body = (await list.json()) as {
      modes: Array<{ label: string; subscription_status?: string }>;
    };
    expect(body.modes).toHaveLength(1);
    expect(body.modes[0]?.subscription_status).toBe('revoked');
    expect(body.modes[0]?.label).toBe('VC Pitch Coach');
  });

  it('author soft-delete → subscription_status=author_deleted', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const subscriber = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);
    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const token = ((await r1.json()) as { share_token: string }).share_token;
    await app.request(`/v1/modes/subscribe/${token}`, {
      method: 'POST',
      headers: subscriber.headers,
    });

    const del = await app.request(`/v1/modes/${created.id}`, {
      method: 'DELETE',
      headers: author.headers,
    });
    expect(del.status).toBe(204);

    const list = await app.request('/v1/modes', { headers: subscriber.headers });
    const body = (await list.json()) as {
      modes: Array<{ subscription_status?: string }>;
    };
    expect(body.modes[0]?.subscription_status).toBe('author_deleted');
  });

  it('detach: subscriber row becomes editable, author edits no longer propagate', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const subscriber = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);
    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const token = ((await r1.json()) as { share_token: string }).share_token;
    const sub = await app.request(`/v1/modes/subscribe/${token}`, {
      method: 'POST',
      headers: subscriber.headers,
    });
    const subRow = (await sub.json()) as { id: string };

    const detach = await app.request(`/v1/modes/${subRow.id}/detach`, {
      method: 'POST',
      headers: subscriber.headers,
    });
    expect(detach.status).toBe(200);
    const detached = (await detach.json()) as { subscription_status?: string };
    expect(detached.subscription_status).toBeUndefined();

    const put = await app.request(`/v1/modes/${created.id}`, {
      method: 'PUT',
      headers: author.headers,
      body: JSON.stringify({
        payload: samplePayload({ label: 'Author Renamed' }),
        label: 'Author Renamed',
      }),
    });
    expect(put.status).toBe(200);

    const list = await app.request('/v1/modes', { headers: subscriber.headers });
    const body = (await list.json()) as {
      modes: Array<{ label: string; subscription_status?: string }>;
    };
    expect(body.modes[0]?.label).toBe('VC Pitch Coach');
    expect(body.modes[0]?.subscription_status).toBeUndefined();
  });

  it('subscribe is idempotent — second call returns same row', async () => {
    const { db, app } = makeApp();
    const author = seedActivatedInstall(db);
    const subscriber = seedActivatedInstall(db);
    const created = await createMode(app, author.headers);
    const r1 = await app.request(`/v1/modes/${created.id}/share`, {
      method: 'POST',
      headers: author.headers,
    });
    const token = ((await r1.json()) as { share_token: string }).share_token;

    const first = await app.request(`/v1/modes/subscribe/${token}`, {
      method: 'POST',
      headers: subscriber.headers,
    });
    const firstRow = (await first.json()) as { id: string };
    const second = await app.request(`/v1/modes/subscribe/${token}`, {
      method: 'POST',
      headers: subscriber.headers,
    });
    const secondRow = (await second.json()) as { id: string };
    expect(secondRow.id).toBe(firstRow.id);
  });

  it('subscribe to unknown token returns 410', async () => {
    const { db, app } = makeApp();
    const subscriber = seedActivatedInstall(db);
    const res = await app.request(`/v1/modes/subscribe/nope-not-real-token`, {
      method: 'POST',
      headers: subscriber.headers,
    });
    expect(res.status).toBe(410);
  });

  it('preview to unknown token returns 410', async () => {
    const { app } = makeApp();
    const res = await app.request('/v1/modes/preview/nope-not-real-token');
    expect(res.status).toBe(410);
  });
});

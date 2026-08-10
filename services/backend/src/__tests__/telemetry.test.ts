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

function makeEvent(overrides: Record<string, unknown> = {}) {
  return {
    install_id: randomUUID(),
    app_version: '0.1.0',
    os: 'macos',
    os_version: '15.2',
    client_ts: Date.now(),
    type: 'app_launched',
    attrs: { first_launch: true },
    ...overrides,
  };
}

describe('POST /telemetry/events', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('accepts a valid batch and persists it', async () => {
    const { db, app } = makeApp();
    const ev = makeEvent();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ events: [ev] }),
    });
    expect(res.status).toBe(202);
    const row = db.prepare('SELECT event_type FROM telemetry_events').get() as
      | { event_type: string }
      | undefined;
    expect(row?.event_type).toBe('app_launched');
    db.close();
  });

  it('rejects an unknown event type', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [makeEvent({ type: 'transcript_uploaded', attrs: { text: 'oops' } })],
      }),
    });
    expect(res.status).toBe(400);
    db.close();
  });

  it('rejects malformed attrs for a known event type', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'session_started',
            attrs: { source: 'live' },
          }),
        ],
      }),
    });
    expect(res.status).toBe(400);
    db.close();
  });

  it('accepts an export_failed event with format + code slugs', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'export_failed',
            attrs: { format: 'audit_pdf', code: 'audit_parse_failed' },
          }),
        ],
      }),
    });
    expect(res.status).toBe(202);
    const row = db.prepare('SELECT event_type FROM telemetry_events').get() as
      | { event_type: string }
      | undefined;
    expect(row?.event_type).toBe('export_failed');
    db.close();
  });

  // One malformed event 400s the whole batch, so a desktop event with no
  // schema entry here silently costs every event queued alongside it.
  it('accepts the pre-call-context and Patterns events', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({ type: 'context_url_attached', attrs: { outcome: 'no_content' } }),
          makeEvent({ type: 'plan_call_started', attrs: {} }),
          makeEvent({
            type: 'trends_viewed',
            attrs: {
              generated: true,
              duration_ms: 4200,
              total_calls: 11,
              findings: 3,
              moments: 2,
            },
          }),
          makeEvent({
            type: 'practice_session_started',
            attrs: {
              mode_kind: 'discovery',
              persona_kind: 'archetype',
              coached: true,
              default_arm: 'coached',
              has_scenario: true,
            },
          }),
          makeEvent({
            type: 'counterpart_association_changed',
            attrs: { disabled: true },
          }),
          makeEvent({
            type: 'founder_website_context_fetched',
            attrs: { chars: 480, ok: true },
          }),
          makeEvent({
            type: 'founder_website_context_toggled',
            attrs: { enabled: false },
          }),
        ],
      }),
    });
    expect(res.status).toBe(202);
    const rows = db.prepare('SELECT event_type FROM telemetry_events').all() as {
      event_type: string;
    }[];
    expect(rows.map((r) => r.event_type).sort()).toEqual([
      'context_url_attached',
      'counterpart_association_changed',
      'founder_website_context_fetched',
      'founder_website_context_toggled',
      'plan_call_started',
      'practice_session_started',
      'trends_viewed',
    ]);
    db.close();
  });

  it('accepts practice_create_mode_clicked with no attrs key at all, matching its Rust unit-variant wire shape', async () => {
    const { db, app } = makeApp();
    const event = makeEvent({ type: 'practice_create_mode_clicked' }) as Record<
      string,
      unknown
    >;
    delete event.attrs;
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ events: [event] }),
    });
    expect(res.status).toBe(202);
    const rows = db.prepare('SELECT event_type FROM telemetry_events').all() as {
      event_type: string;
    }[];
    expect(rows.map((r) => r.event_type)).toEqual(['practice_create_mode_clicked']);
    db.close();
  });

  it('rejects export_failed attrs that are not short slugs', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'export_failed',
            attrs: { format: 'audit_pdf', code: 'Error: something exploded at /Users/x' },
          }),
        ],
      }),
    });
    expect(res.status).toBe(400);
    db.close();
  });

  it('accepts session_ended with optional audio-channel health fields', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'session_ended',
            attrs: {
              duration_sec: 1347,
              nudge_count: 0,
              dismissed_count: 0,
              completed: true,
              sys_channel_silent: true,
              sys_active_pct: 0,
            },
          }),
        ],
      }),
    });
    expect(res.status).toBe(202);
    const row = db
      .prepare('SELECT attrs_json FROM telemetry_events')
      .get() as { attrs_json: string } | undefined;
    expect(JSON.parse(row?.attrs_json ?? '{}').sys_channel_silent).toBe(true);
    db.close();
  });

  it('accepts audit_generated with classification-routing attrs and classify-surface calls', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          // Old shape (pre-classification clients) must keep validating.
          makeEvent({
            type: 'audit_generated',
            attrs: { duration_ms: 4200, model: 'sonnet-4-6', success: true },
          }),
          // New shape: routing attrs are closed enums/bools.
          makeEvent({
            type: 'audit_generated',
            attrs: {
              duration_ms: 5200,
              model: 'sonnet-4-6',
              success: true,
              regenerated: false,
              classified_type: 'not_a_call',
              confidence: 'high',
              frame: 'not_a_call',
              matched_live_mode: false,
              mode_overridden: false,
            },
          }),
          // The classification pass's own COGS line.
          makeEvent({
            type: 'model_call_completed',
            attrs: {
              surface: 'classify',
              model: 'claude-haiku-4-5',
              prompt_tokens: 6000,
              completion_tokens: 150,
              cached_tokens: 0,
              latency_ms: 2100,
              success: true,
            },
          }),
          makeEvent({
            type: 'provider_error',
            attrs: { surface: 'classify', code: 'network_timeout' },
          }),
        ],
      }),
    });
    expect(res.status).toBe(202);
    db.close();
  });

  it('rejects audit_generated with a free-text classified_type', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'audit_generated',
            attrs: {
              duration_ms: 100,
              model: 'sonnet-4-6',
              success: true,
              // The no-content invariant: only the closed enum passes.
              classified_type: 'weekly vendor sync with Dana',
            },
          }),
        ],
      }),
    });
    expect(res.status).toBe(400);
    db.close();
  });

  it('rejects session_ended with an out-of-range sys_active_pct', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'session_ended',
            attrs: {
              duration_sec: 600,
              nudge_count: 0,
              dismissed_count: 0,
              completed: true,
              sys_active_pct: 150,
            },
          }),
        ],
      }),
    });
    expect(res.status).toBe(400);
    db.close();
  });

  it('caps batch size', async () => {
    const { db, app } = makeApp();
    const events = Array.from({ length: 101 }, () => makeEvent());
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ events }),
    });
    expect(res.status).toBe(400);
    db.close();
  });

  it('rate-limits a noisy install_id', async () => {
    const { db, app } = makeApp();
    const installId = randomUUID();
    // Capacity 120 — first 100-event batch passes, second 100 should not.
    for (let i = 0; i < 1; i++) {
      const events = Array.from({ length: 100 }, () => makeEvent({ install_id: installId }));
      const ok = await app.request('/telemetry/events', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ events }),
      });
      expect(ok.status).toBe(202);
    }
    const events = Array.from({ length: 100 }, () => makeEvent({ install_id: installId }));
    const limited = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ events }),
    });
    expect(limited.status).toBe(429);
    db.close();
  });

  it('accepts report_surface_opened for a deeper_report open with a mode', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'report_surface_opened',
            attrs: { surface: 'deeper_report', mode: 'flex' },
          }),
        ],
      }),
    });
    expect(res.status).toBe(202);
    const row = db.prepare('SELECT event_type FROM telemetry_events').get() as
      | { event_type: string }
      | undefined;
    expect(row?.event_type).toBe('report_surface_opened');
    db.close();
  });

  it('accepts report_surface_opened with an empty mode (ask_history has none)', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'report_surface_opened',
            attrs: { surface: 'ask_history', mode: '' },
          }),
        ],
      }),
    });
    expect(res.status).toBe(202);
    db.close();
  });

  // The regression this schema entry exists to prevent: zValidator rejects
  // the WHOLE batch on one unknown type, and the desktop drops rather than
  // retries — so a missing entry silently loses every co-batched event.
  it('does not drop co-batched events when a report_surface_opened rides along', async () => {
    const { db, app } = makeApp();
    const install = randomUUID();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({ install_id: install }),
          makeEvent({
            install_id: install,
            type: 'report_surface_opened',
            attrs: { surface: 'deeper_report', mode: 'discovery' },
          }),
          makeEvent({
            install_id: install,
            type: 'audit_exported',
            attrs: { format: 'audit_md' },
          }),
        ],
      }),
    });
    expect(res.status).toBe(202);
    const types = (
      db.prepare('SELECT event_type FROM telemetry_events').all() as Array<{
        event_type: string;
      }>
    ).map((r) => r.event_type);
    expect(types).toContain('app_launched');
    expect(types).toContain('report_surface_opened');
    expect(types).toContain('audit_exported');
    db.close();
  });

  it('rejects a report_surface_opened surface outside the fixed slug set', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({
            type: 'report_surface_opened',
            attrs: { surface: 'my custom mode name', mode: 'discovery' },
          }),
        ],
      }),
    });
    expect(res.status).toBe(400);
    db.close();
  });
});

describe('GET /admin/metrics', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('rejects JSON requests without bearer token', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/admin/metrics.json');
    expect(res.status).toBe(401);
    db.close();
  });

  it('redirects HTML requests to /admin/login when unauthenticated', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/admin/metrics', {
      headers: { Accept: 'text/html' },
    });
    expect(res.status).toBe(302);
    expect(res.headers.get('location')).toContain('/admin/login');
    db.close();
  });

  it('rejects with wrong bearer token', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/admin/metrics.json', {
      headers: { Authorization: 'Bearer wrong-token-of-correct-length-xxxxxxx' },
    });
    expect(res.status).toBe(401);
    db.close();
  });

  it('login form rejects a bad token', async () => {
    const { db, app } = makeApp();
    const res = await app.request('/admin/login', {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: 'token=not-the-right-one&next=%2Fadmin%2Fmetrics',
    });
    expect(res.status).toBe(401);
    db.close();
  });

  it('login form accepts the admin token, sets a cookie, and authenticates subsequent calls', async () => {
    const { db, app } = makeApp();
    const login = await app.request('/admin/login', {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: `token=${encodeURIComponent(ADMIN_TOKEN)}&next=%2Fadmin%2Fmetrics`,
    });
    expect(login.status).toBe(302);
    const setCookieHeader = login.headers.get('set-cookie') ?? '';
    expect(setCookieHeader).toContain('nugget_admin=');
    expect(setCookieHeader).toContain('HttpOnly');

    const cookieValue = setCookieHeader.split(';')[0] ?? '';
    const protect = await app.request('/admin/metrics.json', {
      headers: { Cookie: cookieValue },
    });
    expect(protect.status).toBe(200);
    db.close();
  });

  it('returns aggregated metrics with valid token', async () => {
    const { db, app } = makeApp();
    const installId = randomUUID();

    // Seed a minimal funnel.
    await app.request('/telemetry/events', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        events: [
          makeEvent({ install_id: installId }),
          makeEvent({
            install_id: installId,
            type: 'session_started',
            attrs: {
              source: 'file',
              audio_layout: 'stereo_mic_system',
              platform_audio_fallback: false,
            },
          }),
          makeEvent({
            install_id: installId,
            type: 'session_ended',
            attrs: { duration_sec: 600, nudge_count: 4, dismissed_count: 1, completed: true },
          }),
          makeEvent({
            install_id: installId,
            type: 'audit_generated',
            attrs: { duration_ms: 4200, model: 'sonnet-4-6', success: true },
          }),
        ],
      }),
    });

    const res = await app.request('/admin/metrics.json', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    expect(res.status).toBe(200);
    const body = (await res.json()) as {
      totals: { events: number; installs: number; dau: number };
      audit: Array<{ model: string; n: number; successRate: number }>;
      audioLayout: Array<{ os: string; audio_layout: string; n: number }>;
    };
    expect(body.totals.events).toBe(4);
    expect(body.totals.installs).toBe(1);
    expect(body.totals.dau).toBe(1);
    expect(body.audit.find((r) => r.model === 'sonnet-4-6')?.n).toBe(1);
    expect(
      body.audioLayout.find((r) => r.os === 'macos' && r.audio_layout === 'stereo_mic_system')?.n,
    ).toBe(1);
    db.close();
  });
});

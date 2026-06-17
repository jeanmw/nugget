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

type DbHandle = ReturnType<typeof openDb>;

function makeApp() {
  const db = openDb({ url: ':memory:' });
  runMigrations(db);
  const log = createLogger('test');
  const mailer = new ConsoleMailer(log);
  const app = createApp({ db, mailer, config: testConfig, log, version: 'test' });
  return { db, app };
}

const NOW = Date.now();

function insertEvent(
  db: DbHandle,
  installId: string,
  type: string,
  attrs: Record<string, unknown>,
  serverTs: number = NOW,
): void {
  db.prepare(
    `INSERT INTO telemetry_events
       (id, install_id, event_type, app_version, os, os_version, client_ts, server_ts, attrs_json)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
  ).run(
    randomUUID(),
    installId,
    type,
    '0.1.0',
    'macos',
    '15.2',
    serverTs,
    serverTs,
    JSON.stringify(attrs),
  );
}

function liveSession(db: DbHandle, installId: string, n: number): void {
  for (let i = 0; i < n; i++) {
    insertEvent(db, installId, 'session_started', {
      source: 'live',
      audio_layout: 'stereo_mic_system',
      platform_audio_fallback: false,
    });
  }
}

function fileSession(db: DbHandle, installId: string, n: number): void {
  for (let i = 0; i < n; i++) {
    insertEvent(db, installId, 'session_started', {
      source: 'file',
      audio_layout: 'stereo_mic_system',
      platform_audio_fallback: false,
    });
  }
}

function endedSession(db: DbHandle, installId: string, durationSec: number): void {
  insertEvent(db, installId, 'session_ended', {
    duration_sec: durationSec,
    nudge_count: 0,
    dismissed_count: 0,
    completed: true,
  });
}

function allowlist(db: DbHandle, installId: string, email: string): void {
  db.prepare(
    `INSERT INTO install_allowlist (install_id, status, added_at, email)
     VALUES (?, 'active', ?, ?)`,
  ).run(installId, NOW, email);
}

interface EngagementBody {
  engagement: {
    liveCallDist: {
      buckets: Array<{ label: string; installs: number }>;
      zeroCallInstalls: number;
      summary: { withCall: number; medianCalls: number; twoPlus: number; fivePlus: number };
    };
    callLengthDist: {
      buckets: Array<{ label: string; calls: number }>;
      totalCalls: number;
    };
    who: {
      rows: Array<{
        installId: string;
        email: string | null;
        note: string | null;
        liveCalls: number;
        totalCallSec: number;
        firstSeen: number;
        lastActive: number;
      }>;
      shown: number;
      total: number;
    };
  };
}

// Standard fixture, exercised by every test below:
//   A — 3 live calls + 1 file replay, ended 600s + 1800s   (email a@)
//   B — 1 live call, ended 120s                            (email b@)
//   C — app_launched + 2 file replays, no live call        (email c@)
//   X — 5 live calls, ended 900s, INTERNAL account         (founder@example.com)
function seedFixture(db: DbHandle): { a: string; b: string; c: string; x: string } {
  const a = randomUUID();
  const b = randomUUID();
  const c = randomUUID();
  const x = randomUUID();

  allowlist(db, a, 'a@example.com');
  allowlist(db, b, 'b@example.com');
  allowlist(db, c, 'c@example.com');
  allowlist(db, x, 'founder@example.com'); // listed in INTERNAL_EMAILS

  liveSession(db, a, 3);
  fileSession(db, a, 1);
  endedSession(db, a, 600);
  endedSession(db, a, 1800);

  liveSession(db, b, 1);
  endedSession(db, b, 120);

  insertEvent(db, c, 'app_launched', { first_launch: true });
  fileSession(db, c, 2);

  liveSession(db, x, 5);
  endedSession(db, x, 900);

  return { a, b, c, x };
}

async function getEngagement(app: ReturnType<typeof makeApp>['app']): Promise<EngagementBody> {
  const res = await app.request('/admin/retention.json', {
    headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
  });
  expect(res.status).toBe(200);
  return (await res.json()) as EngagementBody;
}

describe('retention engagement-depth', () => {
  beforeAll(async () => {
    await initCrypto();
  });

  it('buckets installs by live-call count, ignoring file replays', async () => {
    const { db, app } = makeApp();
    seedFixture(db);
    const { engagement } = await getEngagement(app);

    const bucket = (label: string): number =>
      engagement.liveCallDist.buckets.find((b) => b.label === label)?.installs ?? -1;

    expect(bucket('1')).toBe(1); // B
    expect(bucket('3')).toBe(1); // A (file replay does not bump it to 4)
    expect(bucket('2')).toBe(0);
    db.close();
  });

  it('counts installs that launched but never ran a live call', async () => {
    const { db, app } = makeApp();
    seedFixture(db);
    const { engagement } = await getEngagement(app);
    expect(engagement.liveCallDist.zeroCallInstalls).toBe(1); // C
    db.close();
  });

  it('summarises repeat-caller depth among installs with a live call', async () => {
    const { db, app } = makeApp();
    seedFixture(db);
    const { engagement } = await getEngagement(app);
    const s = engagement.liveCallDist.summary;
    expect(s.withCall).toBe(2); // A, B
    expect(s.medianCalls).toBe(2); // median of [1, 3]
    expect(s.twoPlus).toBe(1); // A
    expect(s.fivePlus).toBe(0);
    db.close();
  });

  it('excludes internal accounts from every engagement number', async () => {
    const { db, app } = makeApp();
    const ids = seedFixture(db);
    const { engagement } = await getEngagement(app);

    expect(engagement.who.rows.some((r) => r.installId === ids.x)).toBe(false);
    expect(engagement.who.rows.some((r) => r.email === 'founder@example.com')).toBe(false);
    // X had 5 live calls; that bucket must be empty once it's excluded.
    expect(engagement.liveCallDist.buckets.find((b) => b.label === '5')?.installs).toBe(0);
    db.close();
  });

  it('buckets calls by duration across all (live + replay) sessions', async () => {
    const { db, app } = makeApp();
    seedFixture(db);
    const { engagement } = await getEngagement(app);

    const lenBucket = (label: string): number =>
      engagement.callLengthDist.buckets.find((b) => b.label === label)?.calls ?? -1;

    expect(lenBucket('<5m')).toBe(1); // 120s (B)
    expect(lenBucket('5–15m')).toBe(1); // 600s (A)
    expect(lenBucket('30–60m')).toBe(1); // 1800s (A)
    expect(lenBucket('15–30m')).toBe(0);
    expect(engagement.callLengthDist.totalCalls).toBe(3); // X's ended session excluded
    db.close();
  });

  it('exposes the allowlist note so emailless installs can be labelled', async () => {
    const { db, app } = makeApp();
    const noteOnly = randomUUID();
    db.prepare(
      `INSERT INTO install_allowlist (install_id, status, added_at, note)
       VALUES (?, 'active', ?, ?)`,
    ).run(noteOnly, NOW, 'Jane @ Acme');
    liveSession(db, noteOnly, 2);

    const { engagement } = await getEngagement(app);
    const row = engagement.who.rows.find((r) => r.installId === noteOnly);
    expect(row?.email).toBeNull();
    expect(row?.note).toBe('Jane @ Acme');
    db.close();
  });

  it('shows the note (not the install-id hash) when there is no email', async () => {
    const { db, app } = makeApp();
    const noteOnly = randomUUID();
    db.prepare(
      `INSERT INTO install_allowlist (install_id, status, added_at, note)
       VALUES (?, 'active', ?, ?)`,
    ).run(noteOnly, NOW, 'Jane @ Acme');
    liveSession(db, noteOnly, 2);

    const res = await app.request('/admin/retention', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}`, Accept: 'text/html' },
    });
    const html = await res.text();
    expect(html).toContain('Jane @ Acme');
    expect(html).not.toContain(`${noteOnly.slice(0, 8)}…`); // hash fallback not used
    db.close();
  });

  it('renders the engagement section on the HTML retention page', async () => {
    const { db, app } = makeApp();
    seedFixture(db);
    const res = await app.request('/admin/retention', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}`, Accept: 'text/html' },
    });
    expect(res.status).toBe(200);
    const html = await res.text();
    expect(html).toContain('Engagement depth');
    expect(html).toContain("Who's running calls");
    expect(html).toContain('a@example.com');
    // Internal email shows in the exclusion banner but never as a caller row.
    expect(html).not.toContain('<td class="who">founder@example.com');
    db.close();
  });

  it('lists who is calling, with emails, ordered by live-call count', async () => {
    const { db, app } = makeApp();
    const ids = seedFixture(db);
    const { engagement } = await getEngagement(app);

    const rows = engagement.who.rows;
    expect(rows.map((r) => r.email)).toEqual(['a@example.com', 'b@example.com']);
    expect(rows[0]?.installId).toBe(ids.a);
    expect(rows[0]?.liveCalls).toBe(3);
    expect(rows[0]?.totalCallSec).toBe(2400); // 600 + 1800
    expect(rows[1]?.liveCalls).toBe(1);
    expect(rows[0]?.firstSeen).toBeGreaterThan(0);
    expect(rows[0]?.lastActive).toBeGreaterThan(0);
    expect(engagement.who.total).toBe(2);
    expect(engagement.who.shown).toBe(2);
    db.close();
  });
});

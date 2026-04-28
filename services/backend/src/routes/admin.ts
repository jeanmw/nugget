import { Hono } from 'hono';
import { zValidator } from '@hono/zod-validator';
import { z } from 'zod';
import { timingSafeEqual } from 'node:crypto';
import type { DB } from '../db/index.js';
import {
  ALLOWED_PROVIDERS,
  isProvider,
  type ProviderKeyService,
} from '../services/provider_key.service.js';

export interface AdminRouteDeps {
  db: DB;
  adminToken: string;
  providerKeys: ProviderKeyService;
}

interface CountRow {
  n: number;
}

interface DayBucketRow {
  day: string;
  n: number;
}

interface AudioLayoutRow {
  os: string;
  audio_layout: string;
  fallback: number;
  n: number;
}

interface AuditRow {
  model: string;
  success: number;
  duration_ms: number;
}

interface ProviderErrorRow {
  surface: string;
  code: string;
  n: number;
}

interface RawEventRow {
  id: string;
  install_id: string;
  event_type: string;
  app_version: string;
  os: string;
  os_version: string | null;
  client_ts: number;
  server_ts: number;
  attrs_json: string;
}

function bearerEquals(provided: string | null, expected: string): boolean {
  if (!provided) return false;
  const a = Buffer.from(provided);
  const b = Buffer.from(expected);
  if (a.length !== b.length) return false;
  return timingSafeEqual(a, b);
}

function percentile(sorted: number[], p: number): number {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
  return sorted[idx] ?? 0;
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

interface MetricsSummary {
  generatedAt: number;
  totals: {
    events: number;
    installs: number;
    dau: number;
    wau: number;
    mau: number;
  };
  sessionsPerDay: DayBucketRow[];
  sessionDuration: { avgSec: number; p50Sec: number; p95Sec: number; n: number };
  audioLayout: AudioLayoutRow[];
  audit: Array<{
    model: string;
    n: number;
    successRate: number;
    p50Ms: number;
    p95Ms: number;
  }>;
  providerErrors: ProviderErrorRow[];
  recentEvents: RawEventRow[];
}

function buildSummary(db: DB): MetricsSummary {
  const now = Date.now();
  const dayMs = 24 * 60 * 60 * 1000;

  const totalEvents = db.prepare<[], CountRow>('SELECT COUNT(*) AS n FROM telemetry_events').get();
  const totalInstalls = db
    .prepare<[], CountRow>('SELECT COUNT(DISTINCT install_id) AS n FROM telemetry_events')
    .get();

  const activeWindow = (sinceMs: number): number =>
    db
      .prepare<[number], CountRow>(
        'SELECT COUNT(DISTINCT install_id) AS n FROM telemetry_events WHERE server_ts >= ?',
      )
      .get(sinceMs)?.n ?? 0;

  const sessionsPerDay = db
    .prepare<[number], DayBucketRow>(
      `SELECT strftime('%Y-%m-%d', server_ts / 1000, 'unixepoch') AS day, COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'session_started' AND server_ts >= ?
       GROUP BY day
       ORDER BY day DESC
       LIMIT 30`,
    )
    .all(now - 30 * dayMs);

  const durations = db
    .prepare<[number], { duration_sec: number }>(
      `SELECT CAST(json_extract(attrs_json, '$.duration_sec') AS INTEGER) AS duration_sec
       FROM telemetry_events
       WHERE event_type = 'session_ended'
         AND server_ts >= ?`,
    )
    .all(now - 30 * dayMs)
    .map((r) => r.duration_sec)
    .filter((v): v is number => typeof v === 'number')
    .sort((a, b) => a - b);

  const avgSec = durations.length
    ? Math.round(durations.reduce((s, v) => s + v, 0) / durations.length)
    : 0;

  const audioLayout = db
    .prepare<[], AudioLayoutRow>(
      `SELECT os,
              json_extract(attrs_json, '$.audio_layout') AS audio_layout,
              SUM(CASE WHEN json_extract(attrs_json, '$.platform_audio_fallback') = 1 THEN 1 ELSE 0 END) AS fallback,
              COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'session_started'
       GROUP BY os, audio_layout
       ORDER BY os, audio_layout`,
    )
    .all();

  const auditRows = db
    .prepare<[], AuditRow>(
      `SELECT json_extract(attrs_json, '$.model') AS model,
              CAST(json_extract(attrs_json, '$.success') AS INTEGER) AS success,
              CAST(json_extract(attrs_json, '$.duration_ms') AS INTEGER) AS duration_ms
       FROM telemetry_events
       WHERE event_type = 'audit_generated'`,
    )
    .all();

  const auditByModel = new Map<string, { successes: number; n: number; durations: number[] }>();
  for (const r of auditRows) {
    const key = r.model ?? 'unknown';
    let acc = auditByModel.get(key);
    if (!acc) {
      acc = { successes: 0, n: 0, durations: [] };
      auditByModel.set(key, acc);
    }
    acc.n += 1;
    if (r.success) acc.successes += 1;
    if (r.duration_ms != null) acc.durations.push(r.duration_ms);
  }
  const audit = [...auditByModel.entries()]
    .map(([model, v]) => {
      const sorted = [...v.durations].sort((a, b) => a - b);
      return {
        model,
        n: v.n,
        successRate: v.n ? v.successes / v.n : 0,
        p50Ms: percentile(sorted, 50),
        p95Ms: percentile(sorted, 95),
      };
    })
    .sort((a, b) => b.n - a.n);

  const providerErrors = db
    .prepare<[], ProviderErrorRow>(
      `SELECT json_extract(attrs_json, '$.surface') AS surface,
              json_extract(attrs_json, '$.code') AS code,
              COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'provider_error'
       GROUP BY surface, code
       ORDER BY n DESC
       LIMIT 50`,
    )
    .all();

  const recentEvents = db
    .prepare<[], RawEventRow>(
      `SELECT id, install_id, event_type, app_version, os, os_version, client_ts, server_ts, attrs_json
       FROM telemetry_events
       ORDER BY server_ts DESC
       LIMIT 200`,
    )
    .all();

  return {
    generatedAt: now,
    totals: {
      events: totalEvents?.n ?? 0,
      installs: totalInstalls?.n ?? 0,
      dau: activeWindow(now - dayMs),
      wau: activeWindow(now - 7 * dayMs),
      mau: activeWindow(now - 30 * dayMs),
    },
    sessionsPerDay,
    sessionDuration: {
      avgSec,
      p50Sec: percentile(durations, 50),
      p95Sec: percentile(durations, 95),
      n: durations.length,
    },
    audioLayout,
    audit,
    providerErrors,
    recentEvents,
  };
}

function renderHtml(s: MetricsSummary): string {
  const fmtPct = (v: number): string => `${(v * 100).toFixed(1)}%`;
  const ts = (ms: number): string => new Date(ms).toISOString();

  const rowsAudio = s.audioLayout
    .map(
      (r) =>
        `<tr><td>${escapeHtml(r.os)}</td><td>${escapeHtml(r.audio_layout)}</td><td>${r.n}</td><td>${
          r.n ? fmtPct(r.fallback / r.n) : '-'
        }</td></tr>`,
    )
    .join('');

  const rowsAudit = s.audit
    .map(
      (r) =>
        `<tr><td>${escapeHtml(r.model)}</td><td>${r.n}</td><td>${fmtPct(r.successRate)}</td><td>${r.p50Ms}</td><td>${r.p95Ms}</td></tr>`,
    )
    .join('');

  const rowsErrors = s.providerErrors
    .map(
      (r) =>
        `<tr><td>${escapeHtml(r.surface)}</td><td>${escapeHtml(r.code)}</td><td>${r.n}</td></tr>`,
    )
    .join('');

  const rowsSessions = s.sessionsPerDay
    .map((r) => `<tr><td>${escapeHtml(r.day)}</td><td>${r.n}</td></tr>`)
    .join('');

  const rowsRecent = s.recentEvents
    .map(
      (r) =>
        `<tr><td>${ts(r.server_ts)}</td><td>${escapeHtml(r.event_type)}</td><td>${escapeHtml(r.os)}</td><td>${escapeHtml(r.app_version)}</td><td><code>${escapeHtml(r.install_id.slice(0, 8))}</code></td><td><code>${escapeHtml(r.attrs_json)}</code></td></tr>`,
    )
    .join('');

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>discovery telemetry</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; }
  h1 { margin: 0 0 4px; }
  h2 { margin: 24px 0 8px; font-size: 14px; text-transform: uppercase; letter-spacing: 0.04em; color: #666; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; }
  th, td { text-align: left; padding: 6px 10px; border-bottom: 1px solid #eee; }
  th { color: #666; font-weight: 500; }
  code { font-family: ui-monospace, Menlo, monospace; font-size: 12px; }
  .totals { display: grid; grid-template-columns: repeat(5, 1fr); gap: 12px; margin: 8px 0 16px; }
  .totals div { padding: 12px; border: 1px solid #eee; border-radius: 6px; }
  .totals span { display: block; font-size: 11px; color: #666; text-transform: uppercase; }
  .totals strong { font-size: 22px; }
  .meta { color: #888; font-size: 12px; }
</style></head>
<body>
<h1>Discovery telemetry</h1>
<div class="meta">generated ${ts(s.generatedAt)}</div>
<div class="totals">
  <div><span>events</span><strong>${s.totals.events.toLocaleString()}</strong></div>
  <div><span>installs</span><strong>${s.totals.installs.toLocaleString()}</strong></div>
  <div><span>DAU</span><strong>${s.totals.dau}</strong></div>
  <div><span>WAU</span><strong>${s.totals.wau}</strong></div>
  <div><span>MAU</span><strong>${s.totals.mau}</strong></div>
</div>

<h2>Session duration (last 30d)</h2>
<table><tr><th>n</th><th>avg sec</th><th>p50 sec</th><th>p95 sec</th></tr>
<tr><td>${s.sessionDuration.n}</td><td>${s.sessionDuration.avgSec}</td><td>${s.sessionDuration.p50Sec}</td><td>${s.sessionDuration.p95Sec}</td></tr></table>

<h2>Sessions per day (last 30d)</h2>
<table><tr><th>day</th><th>started</th></tr>${rowsSessions || '<tr><td colspan="2">no data</td></tr>'}</table>

<h2>Audio layout by OS</h2>
<table><tr><th>os</th><th>layout</th><th>sessions</th><th>fallback rate</th></tr>${rowsAudio || '<tr><td colspan="4">no data</td></tr>'}</table>

<h2>Audit by model</h2>
<table><tr><th>model</th><th>n</th><th>success</th><th>p50 ms</th><th>p95 ms</th></tr>${rowsAudit || '<tr><td colspan="5">no data</td></tr>'}</table>

<h2>Provider errors (top 50)</h2>
<table><tr><th>surface</th><th>code</th><th>n</th></tr>${rowsErrors || '<tr><td colspan="3">no data</td></tr>'}</table>

<h2>Recent events (last 200)</h2>
<table><tr><th>server ts</th><th>type</th><th>os</th><th>version</th><th>install</th><th>attrs</th></tr>${rowsRecent || '<tr><td colspan="6">no data</td></tr>'}</table>
</body></html>`;
}

const setKeyBody = z.object({
  value: z.string().min(8).max(512),
});

const providerParam = z.object({
  provider: z.enum(ALLOWED_PROVIDERS),
});

export function createAdminRoutes(deps: AdminRouteDeps): Hono {
  const { db, adminToken, providerKeys } = deps;
  const app = new Hono();

  app.use('*', async (c, next) => {
    const header = c.req.header('Authorization') ?? '';
    const provided = header.startsWith('Bearer ') ? header.slice(7) : null;
    if (!bearerEquals(provided, adminToken)) {
      return c.json({ error: 'unauthorized' }, 401);
    }
    await next();
    return;
  });

  app.get('/metrics', (c) => {
    const summary = buildSummary(db);
    return c.html(renderHtml(summary));
  });

  app.get('/metrics.json', (c) => {
    const summary = buildSummary(db);
    return c.json(summary);
  });

  // ── Provider API keys ──────────────────────────────────────────
  // Admin-managed, server-held keys for the future model proxy. The
  // value field is write-only — there is intentionally no GET that
  // returns it. The proxy reads keys via the ProviderKeyService.

  app.get('/keys', (c) => {
    return c.json({
      allowed: ALLOWED_PROVIDERS,
      keys: providerKeys.list(),
    });
  });

  app.put('/keys/:provider', zValidator('param', providerParam), zValidator('json', setKeyBody), (c) => {
    const { provider } = c.req.valid('param');
    if (!isProvider(provider)) {
      return c.json({ error: 'unknown_provider' }, 400);
    }
    const { value } = c.req.valid('json');
    const meta = providerKeys.set(provider, value);
    return c.json(meta, 200);
  });

  app.delete('/keys/:provider', zValidator('param', providerParam), (c) => {
    const { provider } = c.req.valid('param');
    const ok = providerKeys.remove(provider);
    return c.json({ removed: ok });
  });

  return app;
}

import { Hono } from 'hono';
import { zValidator } from '@hono/zod-validator';
import { getCookie, setCookie, deleteCookie } from 'hono/cookie';
import { z } from 'zod';
import { createHmac, timingSafeEqual } from 'node:crypto';
import type { DB } from '../db/index.js';
import {
  ALLOWED_PROVIDERS,
  isProvider,
  type ProviderKeyService,
} from '../services/provider_key.service.js';
import {
  ALLOWED_SURFACES,
  isSurface,
  type SurfaceModelService,
} from '../services/surface_model.service.js';
import type { InstallService } from '../services/install.service.js';
import type { MinVersionService } from '../services/min_version.service.js';
import type { ActivationService } from '../services/activation.service.js';
import type { BackendErrorService } from '../services/backend_error.service.js';
import { createDownloadsRoutes } from './downloads.js';

export interface AdminRouteDeps {
  db: DB;
  adminToken: string;
  sessionSecret: string;
  providerKeys: ProviderKeyService;
  surfaceModels: SurfaceModelService;
  installs: InstallService;
  minVersion: MinVersionService;
  activation: ActivationService;
  backendErrors: BackendErrorService;
}

const COOKIE_NAME = 'nugget_admin';
const COOKIE_MAX_AGE_SEC = 7 * 24 * 60 * 60;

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

interface SilentChannelRow {
  os: string;
  // Live stereo sessions with enough audio to judge (reported the field).
  judged: number;
  // Of those, how many had the system-audio channel (remote party) silent
  // the whole call — the "other side missing from the transcript" failure
  // that a healthy-looking stereo session otherwise hides.
  silent: number;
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
  // Resolved server-side (admin-authed only) via COALESCE(install_allowlist
  // .email, install_attribution.email). NULL for installs that neither
  // activated with an email nor have a manual attribution row. The
  // telemetry event itself never carries an email.
  email: string | null;
}

interface AttributionEntry {
  install_id: string;
  email: string;
  note: string | null;
  created_at: number;
  updated_at: number;
}

interface RecentProviderErrorRow {
  server_ts: number;
  install_id: string;
  email: string | null;
  app_version: string;
  surface: string | null;
  code: string | null;
}

interface ActivationRow {
  install_id: string;
  email: string | null;
  activated_at: number;
  status: string;
}

interface LabelCountRow {
  label: string;
  n: number;
}

function bearerEquals(provided: string | null, expected: string): boolean {
  if (!provided) return false;
  const a = Buffer.from(provided);
  const b = Buffer.from(expected);
  if (a.length !== b.length) return false;
  return timingSafeEqual(a, b);
}

function signCookie(payload: string, secret: string): string {
  return createHmac('sha256', secret).update(payload).digest('base64url');
}

function issueCookieValue(secret: string): string {
  const exp = Date.now() + COOKIE_MAX_AGE_SEC * 1000;
  const payload = Buffer.from(JSON.stringify({ v: 1, exp }), 'utf8').toString('base64url');
  return `${payload}.${signCookie(payload, secret)}`;
}

function verifyCookieValue(value: string | undefined, secret: string): boolean {
  if (!value) return false;
  const dot = value.lastIndexOf('.');
  if (dot === -1) return false;
  const payload = value.slice(0, dot);
  const sig = value.slice(dot + 1);
  const expected = signCookie(payload, secret);
  if (sig.length !== expected.length) return false;
  if (!timingSafeEqual(Buffer.from(sig), Buffer.from(expected))) return false;
  try {
    const decoded = JSON.parse(Buffer.from(payload, 'base64url').toString('utf8')) as {
      v: number;
      exp: number;
    };
    return typeof decoded.exp === 'number' && decoded.exp > Date.now();
  } catch {
    return false;
  }
}

function percentile(sorted: number[], p: number): number {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
  return sorted[idx] ?? 0;
}

/// Resolve a set of install_ids to their activation emails in one query.
/// Used where rows come from a service that doesn't itself join the
/// allowlist (e.g. backend errors). Installs with no bound email are
/// simply absent from the map.
function resolveEmails(db: DB, installIds: Array<string | null | undefined>): Map<string, string> {
  const ids = [...new Set(installIds.filter((x): x is string => !!x))];
  const map = new Map<string, string>();
  if (ids.length === 0) return map;
  const placeholders = ids.map(() => '?').join(',');
  const rows = db
    .prepare<string[], { install_id: string; email: string | null }>(
      `SELECT install_id, email FROM install_allowlist WHERE install_id IN (${placeholders})`,
    )
    .all(...ids);
  for (const r of rows) if (r.email) map.set(r.install_id, r.email);
  return map;
}

/// Render a table body that shows the first `visible` rows and tucks the
/// remainder behind a "Show all" toggle (pure inline JS — see `tmToggle`
/// in the page script). No-ops for tables at/under the threshold, and
/// handles the empty case, so every section can route through it and
/// short ones render exactly as before. Keeps long occurrence/top-N
/// tables from dominating the page as event volume grows.
function collapsible(rows: string[], colspan: number, visible = 15): string {
  if (rows.length === 0) return `<tr><td colspan="${colspan}">no data</td></tr>`;
  if (rows.length <= visible) return rows.join('');
  const head = rows.slice(0, visible).join('');
  const rest = rows
    .slice(visible)
    .map((r) => r.replace(/^<tr>/, '<tr class="tm-extra">'))
    .join('');
  const hidden = rows.length - visible;
  const toggle =
    `<tr class="tm-togglerow"><td colspan="${colspan}">` +
    `<button type="button" class="tm-toggle" onclick="tmToggle(this)">` +
    `<span class="tm-more">Show ${hidden} more (${rows.length} total)</span>` +
    `<span class="tm-less">Show fewer</span></button></td></tr>`;
  return head + rest + toggle;
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

type AdminSection =
  | 'metrics'
  | 'retention'
  | 'errors'
  | 'models'
  | 'custom-modes'
  | 'invites'
  | 'installs'
  | 'version'
  | 'versions-live'
  | 'keys';

const ADMIN_NAV: ReadonlyArray<{ id: AdminSection; label: string; href: string }> = [
  { id: 'metrics', label: 'Metrics', href: '/admin/metrics' },
  { id: 'retention', label: 'Retention', href: '/admin/retention' },
  { id: 'errors', label: 'Errors', href: '/admin/errors-ui' },
  { id: 'models', label: 'Models', href: '/admin/models-ui' },
  { id: 'custom-modes', label: 'Custom modes', href: '/admin/custom-modes' },
  { id: 'invites', label: 'Invites', href: '/admin/invites-ui' },
  { id: 'installs', label: 'Installs', href: '/admin/installs-ui' },
  { id: 'version', label: 'Min version', href: '/admin/version-ui' },
  { id: 'versions-live', label: 'Live versions', href: '/admin/versions-live' },
  { id: 'keys', label: 'Provider keys', href: '/admin/keys-ui' },
];

function renderAdminTopbar(current: AdminSection, title: string): string {
  const links = ADMIN_NAV.map((item) => {
    if (item.id === current) {
      return `<strong style="color:#111;text-decoration:underline">${item.label}</strong>`;
    }
    return `<a href="${item.href}">${item.label}</a>`;
  }).join('&nbsp;·&nbsp;');
  return `<div class="topbar">
  <h1>${escapeHtml(title)}</h1>
  <div>${links}&nbsp;·&nbsp;<a href="/admin/logout">Sign out</a></div>
</div>`;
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
  funnel: {
    installs: number;
    activated: number;
    completedOne: number;
    returning: number;
  };
  /// Behavioral signal that we're actually being used in production.
  /// `eligible` = installs whose first event is ≥14 days old (anyone
  /// younger than that hasn't *had* a chance to be a week-2 returner).
  /// `retainedW2` = subset that ran ≥1 session in the 7–14d window after
  /// their install date.
  weekTwoRetention: { eligible: number; retainedW2: number };
  /// Among installs with ≥1 session in the trailing 7-day window, the
  /// average session count and the share running ≥2/week (the "really
  /// in discovery" threshold).
  callsPerWeek: {
    activeInstalls: number;
    avgCallsPerActive: number;
    pctTwoPlus: number;
  };
  sessionsPerDay: DayBucketRow[];
  sessionDuration: { avgSec: number; p50Sec: number; p95Sec: number; n: number };
  audioLayout: AudioLayoutRow[];
  audioLayoutDaily: Array<{ day: string; os: string; layout: string; n: number }>;
  silentChannel: SilentChannelRow[];
  audit: Array<{
    model: string;
    n: number;
    successRate: number;
    p50Ms: number;
    p95Ms: number;
  }>;
  coachEngagement: {
    sessions: number;
    sessionsWithNudges: number;
    avgNudgesPerSession: number;
    totalNudges: number;
    totalDismissed: number;
    /// Aggregate dismiss rate = sum(dismissed) / sum(nudges_fired) across
    /// every completed session in the table. NaN-protected: 0 when no
    /// nudges have fired yet.
    dismissalRate: number;
  };
  tokenUsage: {
    bySurfaceAndModel: Array<{
      surface: string;
      model: string;
      n: number;
      promptTokens: number;
      completionTokens: number;
      cachedTokens: number;
      avgLatencyMs: number;
    }>;
    totals: {
      calls: number;
      promptTokens: number;
      completionTokens: number;
      cachedTokens: number;
    };
  };
  providerErrors: ProviderErrorRow[];
  /// Per-occurrence provider errors (newest first), joined to the
  /// activation email so an admin can see *which* user is hitting upstream
  /// failures — not just the aggregate counts above.
  recentProviderErrors: RecentProviderErrorRow[];
  /// Installs bound to an email via /v1/activate, newest first. Sourced
  /// from install_allowlist (not telemetry), so it's present even for
  /// users who opted out of metrics.
  recentActivations: ActivationRow[];
  /// session_started counts grouped by the coaching mode the session ran
  /// in. Events from clients predating the `mode_kind` attr bucket as
  /// 'unknown'.
  sessionsByMode: LabelCountRow[];
  /// Custom-mode lifecycle counts (compiled / saved / shared / imported).
  customModeActions: LabelCountRow[];
  /// Post-call export/copy actions grouped by format.
  auditExports: LabelCountRow[];
  /// Collapsed post-call surfaces expanded, grouped by surface and — for
  /// the "Deeper report" body — by audit mode. Tests the digest-first bet:
  /// if the digest answers the question, most readers never open these.
  reportSurfaceOpens: LabelCountRow[];
  /// Ad-hoc "ask a question" actions grouped by UI origin (pill / full /
  /// review) — shows whether the in-pill ask is actually used. Token/latency
  /// detail rides on tokenUsage's surface=ask row.
  askByOrigin: LabelCountRow[];
  /// session_resumed counts grouped by source (report screen vs orphan
  /// recovery) — resume usage, one row per source.
  sessionResumesBySource: LabelCountRow[];
  onboardingCompleted: number;
  /// Count of audit_generated events with regenerated=true — how often
  /// users manually re-ran the post-call audit (a proxy for first-audit
  /// dissatisfaction).
  auditRegenerations: number;
  /// Counts for misc tracked user actions (follow-up email drafts, update
  /// accepts, mid-session mode switches).
  featureUsage: LabelCountRow[];
  topSettingsChanged: Array<{ key: string; n: number }>;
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

  // Silent system channel: a live stereo session that *looked* healthy
  // (audio_layout=stereo_mic_system, fallback=false) but whose system-audio
  // channel — the remote party — never carried audio, so they're missing
  // from the transcript. The fallback rate above can't see this; only
  // session_ended.sys_channel_silent (added beta.51) does. Field is absent
  // on older clients, so `judged` counts only sessions that reported it.
  const silentChannel = db
    .prepare<[], SilentChannelRow>(
      `SELECT os,
              SUM(CASE WHEN json_extract(attrs_json, '$.sys_channel_silent') IS NOT NULL THEN 1 ELSE 0 END) AS judged,
              SUM(CASE WHEN json_extract(attrs_json, '$.sys_channel_silent') = 1 THEN 1 ELSE 0 END) AS silent
       FROM telemetry_events
       WHERE event_type = 'session_ended'
       GROUP BY os
       HAVING judged > 0
       ORDER BY os`,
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
    if (r.success) {
      acc.successes += 1;
      // Time only successful runs — failed audits typically fail fast
      // (network / auth) and would skew p50/p95 toward zero, hiding the
      // actual user-perceived audit latency.
      if (r.duration_ms != null) acc.durations.push(r.duration_ms);
    }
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

  // ── Activation funnel ─────────────────────────────────────────
  const installsTotal = totalInstalls?.n ?? 0;
  const activated = db
    .prepare<[], CountRow>(
      "SELECT COUNT(DISTINCT install_id) AS n FROM telemetry_events WHERE event_type = 'session_started'",
    )
    .get()?.n ?? 0;
  const completedOne = db
    .prepare<[], CountRow>(
      "SELECT COUNT(DISTINCT install_id) AS n FROM telemetry_events WHERE event_type = 'session_ended'",
    )
    .get()?.n ?? 0;
  const returning = db
    .prepare<[], CountRow>(
      `SELECT COUNT(*) AS n FROM (
         SELECT install_id
         FROM telemetry_events
         WHERE event_type = 'session_started'
         GROUP BY install_id, strftime('%Y-%m-%d', server_ts / 1000, 'unixepoch')
       ) GROUP BY install_id HAVING COUNT(*) >= 2`,
    )
    .get()?.n ?? 0;

  // ── Audio layout daily (last 14 days) ────────────────────────
  const audioLayoutDaily = db
    .prepare<[number], { day: string; os: string; layout: string; n: number }>(
      `SELECT strftime('%Y-%m-%d', server_ts / 1000, 'unixepoch') AS day,
              os,
              json_extract(attrs_json, '$.audio_layout') AS layout,
              COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'session_started'
         AND server_ts >= ?
       GROUP BY day, os, layout
       ORDER BY day DESC, os, layout`,
    )
    .all(now - 14 * dayMs);

  // ── Coach engagement (from session_ended counts) ─────────────
  const coachAggRows = db
    .prepare<[], { nudge_count: number; dismissed_count: number }>(
      `SELECT CAST(json_extract(attrs_json, '$.nudge_count') AS INTEGER) AS nudge_count,
              CAST(json_extract(attrs_json, '$.dismissed_count') AS INTEGER) AS dismissed_count
       FROM telemetry_events
       WHERE event_type = 'session_ended'`,
    )
    .all();
  const coachSessions = coachAggRows.length;
  const sessionsWithNudges = coachAggRows.filter((r) => (r.nudge_count ?? 0) > 0).length;
  const totalNudges = coachAggRows.reduce((s, r) => s + (r.nudge_count ?? 0), 0);
  const totalDismissed = coachAggRows.reduce((s, r) => s + (r.dismissed_count ?? 0), 0);
  const avgNudgesPerSession = coachSessions > 0 ? totalNudges / coachSessions : 0;
  const dismissalRate = totalNudges > 0 ? totalDismissed / totalNudges : 0;

  // ── Week-2 retention ─────────────────────────────────────────
  // For each install, find when we first heard from them (any event)
  // and check whether they fired a session_started in the [7d, 14d]
  // window after that. Eligible = installs whose install_ts is at least
  // 14 days old; younger installs haven't had the chance to retain yet.
  const w2Cutoff = now - 14 * dayMs;
  const w2 = db
    .prepare<[number], { eligible: number; retained: number }>(
      `SELECT
         COUNT(*) AS eligible,
         SUM(CASE WHEN retained_at IS NOT NULL THEN 1 ELSE 0 END) AS retained
       FROM (
         SELECT
           install_id,
           MIN(server_ts) AS install_ts,
           (
             SELECT MIN(server_ts)
             FROM telemetry_events s
             WHERE s.install_id = telemetry_events.install_id
               AND s.event_type = 'session_started'
               AND s.server_ts >= MIN(telemetry_events.server_ts) + 7 * 86400000
               AND s.server_ts <  MIN(telemetry_events.server_ts) + 14 * 86400000
           ) AS retained_at
         FROM telemetry_events
         GROUP BY install_id
         HAVING install_ts <= ?
       )`,
    )
    .get(w2Cutoff);
  const weekTwoRetention = {
    eligible: w2?.eligible ?? 0,
    retainedW2: w2?.retained ?? 0,
  };

  // ── Calls per week per active user ───────────────────────────
  // Bucket: trailing 7 days (matches WAU). "Active" = ≥1
  // session_started in the window. Reports avg-calls-per-active and
  // the share of actives running ≥2/week ("really in discovery").
  const cpwRows = db
    .prepare<[number], { install_id: string; n: number }>(
      `SELECT install_id, COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'session_started'
         AND server_ts >= ?
       GROUP BY install_id`,
    )
    .all(now - 7 * dayMs);
  const cpwActive = cpwRows.length;
  const cpwTotal = cpwRows.reduce((s, r) => s + r.n, 0);
  const cpwTwoPlus = cpwRows.filter((r) => r.n >= 2).length;
  const callsPerWeek = {
    activeInstalls: cpwActive,
    avgCallsPerActive: cpwActive > 0 ? cpwTotal / cpwActive : 0,
    pctTwoPlus: cpwActive > 0 ? cpwTwoPlus / cpwActive : 0,
  };

  // ── Token usage by surface + model ───────────────────────────
  const tokenRows = db
    .prepare<[], {
      surface: string;
      model: string;
      n: number;
      pt: number;
      ct: number;
      cached: number;
      avg_lat: number;
    }>(
      `SELECT json_extract(attrs_json, '$.surface') AS surface,
              json_extract(attrs_json, '$.model') AS model,
              COUNT(*) AS n,
              COALESCE(SUM(CAST(json_extract(attrs_json, '$.prompt_tokens') AS INTEGER)), 0) AS pt,
              COALESCE(SUM(CAST(json_extract(attrs_json, '$.completion_tokens') AS INTEGER)), 0) AS ct,
              COALESCE(SUM(CAST(json_extract(attrs_json, '$.cached_tokens') AS INTEGER)), 0) AS cached,
              COALESCE(AVG(CAST(json_extract(attrs_json, '$.latency_ms') AS INTEGER)), 0) AS avg_lat
       FROM telemetry_events
       WHERE event_type = 'model_call_completed'
       GROUP BY surface, model
       ORDER BY pt + ct DESC`,
    )
    .all();
  const tokenUsage = {
    bySurfaceAndModel: tokenRows.map((r) => ({
      surface: r.surface ?? 'unknown',
      model: r.model ?? 'unknown',
      n: r.n,
      promptTokens: r.pt,
      completionTokens: r.ct,
      cachedTokens: r.cached,
      avgLatencyMs: Math.round(r.avg_lat),
    })),
    totals: {
      calls: tokenRows.reduce((s, r) => s + r.n, 0),
      promptTokens: tokenRows.reduce((s, r) => s + r.pt, 0),
      completionTokens: tokenRows.reduce((s, r) => s + r.ct, 0),
      cachedTokens: tokenRows.reduce((s, r) => s + r.cached, 0),
    },
  };

  // ── Top settings changed ─────────────────────────────────────
  const topSettingsChanged = db
    .prepare<[], { key: string; n: number }>(
      `SELECT json_extract(attrs_json, '$.key') AS key, COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'settings_changed'
       GROUP BY key
       ORDER BY n DESC
       LIMIT 20`,
    )
    .all();

  const recentEvents = db
    .prepare<[], RawEventRow>(
      `SELECT te.id, te.install_id, te.event_type, te.app_version, te.os, te.os_version,
              te.client_ts, te.server_ts, te.attrs_json,
              COALESCE(ia.email, attr.email) AS email
       FROM telemetry_events te
       LEFT JOIN install_allowlist ia ON ia.install_id = te.install_id
       LEFT JOIN install_attribution attr ON attr.install_id = te.install_id
       ORDER BY te.server_ts DESC
       LIMIT 200`,
    )
    .all();

  const recentProviderErrors = db
    .prepare<[], RecentProviderErrorRow>(
      `SELECT te.server_ts AS server_ts,
              te.install_id AS install_id,
              COALESCE(ia.email, attr.email) AS email,
              te.app_version AS app_version,
              json_extract(te.attrs_json, '$.surface') AS surface,
              json_extract(te.attrs_json, '$.code') AS code
       FROM telemetry_events te
       LEFT JOIN install_allowlist ia ON ia.install_id = te.install_id
       LEFT JOIN install_attribution attr ON attr.install_id = te.install_id
       WHERE te.event_type = 'provider_error'
       ORDER BY te.server_ts DESC
       LIMIT 100`,
    )
    .all();

  const recentActivations = db
    .prepare<[], ActivationRow>(
      `SELECT install_id, email, activated_at, status
       FROM install_allowlist
       WHERE activated_at IS NOT NULL
       ORDER BY activated_at DESC
       LIMIT 50`,
    )
    .all();

  const sessionsByMode = db
    .prepare<[], LabelCountRow>(
      `SELECT COALESCE(json_extract(attrs_json, '$.mode_kind'), 'unknown') AS label,
              COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'session_started'
       GROUP BY label
       ORDER BY n DESC`,
    )
    .all();

  const customModeActions = db
    .prepare<[], LabelCountRow>(
      `SELECT event_type AS label, COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type IN
         ('custom_mode_compiled', 'custom_mode_saved', 'custom_mode_shared', 'custom_mode_imported')
       GROUP BY label
       ORDER BY n DESC`,
    )
    .all();

  const auditExports = db
    .prepare<[], LabelCountRow>(
      `SELECT COALESCE(json_extract(attrs_json, '$.format'), 'unknown') AS label,
              COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'audit_exported'
       GROUP BY label
       ORDER BY n DESC`,
    )
    .all();

  // deeper_report rows carry the audit mode so the digest-first bet can be
  // read per methodology; ask_history has no mode, so it stays a bare label.
  const reportSurfaceOpens = db
    .prepare<[], LabelCountRow>(
      `SELECT CASE
                WHEN json_extract(attrs_json, '$.surface') = 'deeper_report'
                  AND COALESCE(json_extract(attrs_json, '$.mode'), '') <> ''
                THEN 'deeper_report:' || json_extract(attrs_json, '$.mode')
                ELSE COALESCE(json_extract(attrs_json, '$.surface'), 'unknown')
              END AS label,
              COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'report_surface_opened'
       GROUP BY label
       ORDER BY n DESC`,
    )
    .all();

  const askByOrigin = db
    .prepare<[], LabelCountRow>(
      `SELECT COALESCE(json_extract(attrs_json, '$.origin'), 'unknown') AS label,
              COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'ask_asked'
       GROUP BY label
       ORDER BY n DESC`,
    )
    .all();

  const sessionResumesBySource = db
    .prepare<[], LabelCountRow>(
      `SELECT COALESCE(json_extract(attrs_json, '$.source'), 'unknown') AS label,
              COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type = 'session_resumed'
       GROUP BY label
       ORDER BY n DESC`,
    )
    .all();

  const onboardingCompleted = db
    .prepare<[], CountRow>(
      "SELECT COUNT(*) AS n FROM telemetry_events WHERE event_type = 'onboarding_completed'",
    )
    .get()?.n ?? 0;

  const auditRegenerations = db
    .prepare<[], CountRow>(
      `SELECT COUNT(*) AS n FROM telemetry_events
       WHERE event_type = 'audit_generated'
         AND json_extract(attrs_json, '$.regenerated') = 1`,
    )
    .get()?.n ?? 0;

  const featureUsage = db
    .prepare<[], LabelCountRow>(
      `SELECT event_type AS label, COUNT(*) AS n
       FROM telemetry_events
       WHERE event_type IN
         ('followup_email_drafted', 'update_accepted', 'session_mode_switched')
       GROUP BY label
       ORDER BY n DESC`,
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
    funnel: {
      installs: installsTotal,
      activated,
      completedOne,
      returning,
    },
    sessionsPerDay,
    sessionDuration: {
      avgSec,
      p50Sec: percentile(durations, 50),
      p95Sec: percentile(durations, 95),
      n: durations.length,
    },
    audioLayout,
    audioLayoutDaily,
    silentChannel,
    audit,
    coachEngagement: {
      sessions: coachSessions,
      sessionsWithNudges,
      avgNudgesPerSession,
      totalNudges,
      totalDismissed,
      dismissalRate,
    },
    weekTwoRetention,
    callsPerWeek,
    tokenUsage,
    providerErrors,
    recentProviderErrors,
    recentActivations,
    sessionsByMode,
    customModeActions,
    auditExports,
    reportSurfaceOpens,
    askByOrigin,
    sessionResumesBySource,
    onboardingCompleted,
    auditRegenerations,
    featureUsage,
    topSettingsChanged,
    recentEvents,
  };
}

function renderHtml(s: MetricsSummary): string {
  const fmtPct = (v: number): string => `${(v * 100).toFixed(1)}%`;
  const ts = (ms: number): string => new Date(ms).toISOString();

  const rowsAudio = s.audioLayout.map(
    (r) =>
      `<tr><td>${escapeHtml(r.os)}</td><td>${escapeHtml(r.audio_layout)}</td><td>${r.n}</td><td>${
        r.n ? fmtPct(r.fallback / r.n) : '-'
      }</td></tr>`,
  );

  const rowsSilentChannel = s.silentChannel.map(
    (r) =>
      `<tr><td>${escapeHtml(r.os)}</td><td>${r.judged}</td><td>${r.silent}</td><td>${
        r.judged ? fmtPct(r.silent / r.judged) : '-'
      }</td></tr>`,
  );

  const rowsAudit = s.audit.map(
    (r) =>
      `<tr><td>${escapeHtml(r.model)}</td><td>${r.n}</td><td>${fmtPct(r.successRate)}</td><td>${r.p50Ms}</td><td>${r.p95Ms}</td></tr>`,
  );

  const rowsErrors = s.providerErrors.map(
    (r) => `<tr><td>${escapeHtml(r.surface)}</td><td>${escapeHtml(r.code)}</td><td>${r.n}</td></tr>`,
  );

  // Email when the install is bound to one; otherwise the anonymous
  // install-id prefix. Used everywhere a per-occurrence row identifies a user.
  const who = (email: string | null, installId: string): string =>
    email
      ? escapeHtml(email)
      : `<code>${escapeHtml(installId.slice(0, 8))}</code>`;

  const rowsRecentErrors = s.recentProviderErrors.map(
    (r) =>
      `<tr><td>${ts(r.server_ts)}</td><td>${who(r.email, r.install_id)}</td><td>${escapeHtml(r.surface ?? '')}</td><td>${escapeHtml(r.code ?? '')}</td><td>${escapeHtml(r.app_version)}</td></tr>`,
  );

  const rowsActivations = s.recentActivations.map(
    (r) =>
      `<tr><td>${ts(r.activated_at)}</td><td>${r.email ? escapeHtml(r.email) : '<em>—</em>'}</td><td>${escapeHtml(r.status)}</td><td><code>${escapeHtml(r.install_id.slice(0, 8))}</code></td></tr>`,
  );

  const labelRows = (rows: LabelCountRow[]): string[] =>
    rows.map((r) => `<tr><td>${escapeHtml(r.label)}</td><td>${r.n}</td></tr>`);
  const rowsByMode = labelRows(s.sessionsByMode);
  const rowsCustomModes = labelRows(s.customModeActions);
  const rowsAuditExports = labelRows(s.auditExports);
  const rowsReportSurfaces = labelRows(s.reportSurfaceOpens);
  const rowsAskByOrigin = labelRows(s.askByOrigin);
  const rowsSessionResumes = labelRows(s.sessionResumesBySource);
  const rowsFeatureUsage = labelRows(s.featureUsage);

  const rowsSessions = s.sessionsPerDay.map(
    (r) => `<tr><td>${escapeHtml(r.day)}</td><td>${r.n}</td></tr>`,
  );

  const rowsRecent = s.recentEvents.map(
    (r) =>
      `<tr><td>${ts(r.server_ts)}</td><td>${escapeHtml(r.event_type)}</td><td>${r.email ? escapeHtml(r.email) : '<em>—</em>'}</td><td>${escapeHtml(r.os)}</td><td>${escapeHtml(r.app_version)}</td><td><code>${escapeHtml(r.install_id.slice(0, 8))}</code></td><td><code>${escapeHtml(r.attrs_json)}</code></td></tr>`,
  );

  const rowsAudioDaily = s.audioLayoutDaily.map(
    (r) =>
      `<tr><td>${escapeHtml(r.day)}</td><td>${escapeHtml(r.os)}</td><td>${escapeHtml(r.layout)}</td><td>${r.n}</td></tr>`,
  );

  const rowsSettings = s.topSettingsChanged.map(
    (r) => `<tr><td><code>${escapeHtml(r.key)}</code></td><td>${r.n}</td></tr>`,
  );

  const f = s.funnel;
  const pctOf = (a: number, b: number): string => (b > 0 ? `${((a / b) * 100).toFixed(0)}%` : '—');
  const ce = s.coachEngagement;

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>nugget telemetry</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 1100px; }
  h1 { margin: 0 0 4px; }
  h2 { margin: 28px 0 4px; font-size: 14px; text-transform: uppercase; letter-spacing: 0.04em; color: #666; }
  .desc { margin: 0 0 10px; font-size: 12px; color: #888; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; }
  th, td { text-align: left; padding: 6px 10px; border-bottom: 1px solid #eee; }
  th { color: #666; font-weight: 500; }
  code { font-family: ui-monospace, Menlo, monospace; font-size: 12px; }
  .totals { display: grid; grid-template-columns: repeat(5, 1fr); gap: 12px; margin: 8px 0 16px; }
  .totals div { padding: 12px; border: 1px solid #eee; border-radius: 6px; }
  .totals span { display: block; font-size: 11px; color: #666; text-transform: uppercase; }
  .totals strong { font-size: 22px; }
  .funnel { display: grid; grid-template-columns: repeat(4, 1fr); gap: 12px; margin: 8px 0 16px; }
  .funnel div { padding: 12px; border: 1px solid #eee; border-radius: 6px; }
  .funnel span { display: block; font-size: 11px; color: #666; text-transform: uppercase; }
  .funnel strong { font-size: 22px; }
  .funnel em { display: block; font-style: normal; color: #888; font-size: 11px; margin-top: 4px; }
  .meta { color: #888; font-size: 12px; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
  .intro { background: #f6f6f6; border: 1px solid #eee; padding: 14px 16px; border-radius: 8px; margin: 16px 0 24px; font-size: 13px; line-height: 1.5; color: #333; }
  .intro strong { color: #111; }
  details { margin-top: 32px; padding: 12px 16px; background: #fafafa; border: 1px solid #eee; border-radius: 8px; }
  details summary { cursor: pointer; font-weight: 500; font-size: 13px; }
  details dl { font-size: 12px; line-height: 1.5; }
  details dt { font-weight: 500; margin-top: 8px; color: #111; }
  details dd { margin: 0 0 0 0; color: #555; }
  tr.tm-extra { display: none; }
  table.tm-expanded tr.tm-extra { display: table-row; }
  tr.tm-togglerow td { border-bottom: none; padding-top: 8px; }
  .tm-toggle { background: none; border: none; color: #2563eb; font-size: 12px; cursor: pointer; padding: 0; }
  .tm-toggle:hover { text-decoration: underline; }
  .tm-less { display: none; }
  table.tm-expanded .tm-more { display: none; }
  table.tm-expanded .tm-less { display: inline; }
</style></head>
<body>
${renderAdminTopbar('metrics', 'Nugget telemetry')}
<div class="meta">generated ${ts(s.generatedAt)}</div>

<div class="intro">
  <strong>What this is.</strong> Opt-in usage metrics from the Nugget desktop app — counts, durations, and short error codes only.
  Events are keyed by a stable anonymous install UUID; the desktop never transmits an email. <strong>This admin view</strong> resolves that UUID to the
  activation email server-side (joined from the install allowlist) so you can tell <em>who</em> a row belongs to — that join happens here, behind admin auth, never in the telemetry stream.
  <strong>What's never sent:</strong> transcripts, audit text, nudge content, prompts, model output, meeting titles, participant names.
  See the Glossary at the bottom for what each section means.
</div>

<h2>Headline numbers</h2>
<p class="desc">Total volume + active-install windows. DAU = installs that sent any event in the last 24h.</p>
<div class="totals">
  <div><span>events</span><strong>${s.totals.events.toLocaleString()}</strong></div>
  <div><span>installs</span><strong>${s.totals.installs.toLocaleString()}</strong></div>
  <div><span>DAU</span><strong>${s.totals.dau}</strong></div>
  <div><span>WAU</span><strong>${s.totals.wau}</strong></div>
  <div><span>MAU</span><strong>${s.totals.mau}</strong></div>
</div>

<h2>Activation funnel</h2>
<p class="desc">Installs → ran a session → finished a session → came back another day. The drop-offs tell you where activation is leaking.</p>
<div class="funnel">
  <div><span>installs</span><strong>${f.installs}</strong><em>—</em></div>
  <div><span>activated</span><strong>${f.activated}</strong><em>${pctOf(f.activated, f.installs)} of installs ran ≥1 session</em></div>
  <div><span>completed one</span><strong>${f.completedOne}</strong><em>${pctOf(f.completedOne, f.installs)} of installs finished ≥1 session</em></div>
  <div><span>returning</span><strong>${f.returning}</strong><em>${pctOf(f.returning, f.installs)} of installs ran sessions on ≥2 distinct days</em></div>
</div>

<h2>Behavioral signal — are they actually using it?</h2>
<p class="desc">Counters above tell you the app launched. These tell you whether founders are <em>doing discovery</em>. Week-2 retention asks "did they come back without us nudging them?" — installs &lt;14d old aren't eligible yet. Calls/week asks the same in the present tense: anyone running fewer than 2 discovery calls a week isn't really in discovery, so the &ge;2/week share is the load-bearing number. Dismissal rate is the live-coach noise check — if it's &gt;90% we're firing too aggressively.</p>
<div class="funnel">
  <div>
    <span>week-2 retention</span>
    <strong>${pctOf(s.weekTwoRetention.retainedW2, s.weekTwoRetention.eligible)}</strong>
    <em>${s.weekTwoRetention.retainedW2} of ${s.weekTwoRetention.eligible} eligible installs ran a session in days 7–14 after install</em>
  </div>
  <div>
    <span>active installs (last 7d)</span>
    <strong>${s.callsPerWeek.activeInstalls}</strong>
    <em>${s.callsPerWeek.avgCallsPerActive.toFixed(1)} avg calls/active · ${(s.callsPerWeek.pctTwoPlus * 100).toFixed(0)}% running &ge;2/week</em>
  </div>
  <div>
    <span>nudge dismissal rate</span>
    <strong>${(s.coachEngagement.dismissalRate * 100).toFixed(0)}%</strong>
    <em>${s.coachEngagement.totalDismissed.toLocaleString()} dismissed of ${s.coachEngagement.totalNudges.toLocaleString()} fired — &gt;90% means the live layer is noise</em>
  </div>
</div>

<h2>Session duration (last 30d)</h2>
<p class="desc">How long sessions actually last. Failed audits are excluded from latency stats elsewhere on this page.</p>
<table><tr><th>n</th><th>avg sec</th><th>p50 sec</th><th>p95 sec</th></tr>
<tr><td>${s.sessionDuration.n}</td><td>${s.sessionDuration.avgSec}</td><td>${s.sessionDuration.p50Sec}</td><td>${s.sessionDuration.p95Sec}</td></tr></table>

<h2>Sessions per day (last 30d)</h2>
<p class="desc">Server-side count of <code>session_started</code> events per calendar day, UTC.</p>
<table><tr><th>day</th><th>started</th></tr>${collapsible(rowsSessions, 2, 12)}</table>

<h2>Coach engagement</h2>
<p class="desc">Are users actually getting nudged? <em>Sessions with nudges</em> measures how often the live coach found something to flag. <em>Dismissed</em> is total guidance-card dismissals across all sessions.</p>
<table>
<tr><th>completed sessions</th><th>with ≥1 nudge</th><th>%</th><th>avg nudges/session</th><th>total nudges</th><th>total dismissed</th></tr>
<tr><td>${ce.sessions}</td><td>${ce.sessionsWithNudges}</td><td>${pctOf(ce.sessionsWithNudges, ce.sessions)}</td><td>${ce.avgNudgesPerSession.toFixed(1)}</td><td>${ce.totalNudges}</td><td>${ce.totalDismissed}</td></tr>
</table>

<h2>Audio layout by OS</h2>
<p class="desc">How sessions are recorded across the install base. <em>stereo_mic_system</em> is the healthy path — mic + system audio captured separately for clean per-speaker attribution. <em>mono</em> means we fell back (most often a Bluetooth/headphone routing issue on Windows). Watch the fallback rate on Windows.</p>
<table><tr><th>os</th><th>layout</th><th>sessions</th><th>fallback rate</th></tr>${collapsible(rowsAudio, 4)}</table>

<h2>Audio layout — daily (last 14d)</h2>
<p class="desc">Time series of the same data above. Trending toward more <code>stereo_mic_system</code> on Windows means the eCommunications loopback fix is holding up in the wild.</p>
<table><tr><th>day</th><th>os</th><th>layout</th><th>sessions</th></tr>${collapsible(rowsAudioDaily, 4, 14)}</table>

<h2>Silent system channel</h2>
<p class="desc">Live stereo sessions that looked healthy (<code>stereo_mic_system</code>, no fallback) but where the system-audio channel — the other party — never carried audio, so they were missing from the transcript. This is the failure the fallback rate above can't see. <em>judged</em> = sessions that reported the signal (clients ≥ beta.51); <em>silent</em> = of those, how many lost the other side. A non-zero rate here means real calls are being half-recorded.</p>
<table><tr><th>os</th><th>judged</th><th>silent</th><th>silent rate</th></tr>${rowsSilentChannel.join('') || '<tr><td colspan="4">no data yet</td></tr>'}</table>

<h2>Audit by model</h2>
<p class="desc">Post-call methodology audit reliability per model. Latency stats include only successful runs (failed audits fail fast on auth/network and would skew p50/p95 toward zero). <strong>${s.auditRegenerations}</strong> manual regenerations recorded (users re-running the audit by hand — a proxy for the first audit not landing).</p>
<table><tr><th>model</th><th>n</th><th>success</th><th>p50 ms</th><th>p95 ms</th></tr>${collapsible(rowsAudit, 5)}</table>

<h2>Token usage by surface + model</h2>
<p class="desc">Token totals for every successful (and failed) LLM call. <em>cached</em> is the subset of prompt tokens that hit the provider's prompt cache (billed at ~10% on Anthropic, free on DeepSeek's auto context cache). Cache hit rate is the COGS lever — if cached / prompt drops, prompt-cache invalidation is happening somewhere it shouldn't. Today only the audit surface emits this; live coach + guidance plumbing comes next.</p>
<table>
<tr><th>surface</th><th>model</th><th>calls</th><th>prompt</th><th>completion</th><th>cached</th><th>cache hit %</th><th>avg ms</th></tr>
${
  s.tokenUsage.bySurfaceAndModel
    .map(
      (r) =>
        `<tr><td>${escapeHtml(r.surface)}</td><td>${escapeHtml(r.model)}</td><td>${r.n}</td><td>${r.promptTokens.toLocaleString()}</td><td>${r.completionTokens.toLocaleString()}</td><td>${r.cachedTokens.toLocaleString()}</td><td>${r.promptTokens > 0 ? `${((r.cachedTokens / r.promptTokens) * 100).toFixed(0)}%` : '—'}</td><td>${r.avgLatencyMs}</td></tr>`,
    )
    .join('') || '<tr><td colspan="8">no data</td></tr>'
}
<tr style="font-weight:500;background:#fafafa">
  <td colspan="2">total</td>
  <td>${s.tokenUsage.totals.calls}</td>
  <td>${s.tokenUsage.totals.promptTokens.toLocaleString()}</td>
  <td>${s.tokenUsage.totals.completionTokens.toLocaleString()}</td>
  <td>${s.tokenUsage.totals.cachedTokens.toLocaleString()}</td>
  <td>${s.tokenUsage.totals.promptTokens > 0 ? `${((s.tokenUsage.totals.cachedTokens / s.tokenUsage.totals.promptTokens) * 100).toFixed(0)}%` : '—'}</td>
  <td></td>
</tr>
</table>

<h2>Provider errors (top 50)</h2>
<p class="desc">Failures from upstream providers (Anthropic / Deepgram / OpenAI / DeepSeek / Google), classified into a fixed allow-list. <em>surface</em> is which feature was calling — transcribe, live coach, guidance panel, or audit.</p>
<table><tr><th>surface</th><th>code</th><th>n</th></tr>${collapsible(rowsErrors, 3)}</table>

<h2>Recent provider errors (last 100)</h2>
<p class="desc">Per-occurrence stream so you can see <em>who</em> is hitting upstream failures, not just totals. <em>user</em> is the activation email when the install is bound to one, otherwise the anonymous install prefix.</p>
<table><tr><th>when (UTC)</th><th>user</th><th>surface</th><th>code</th><th>version</th></tr>${collapsible(rowsRecentErrors, 5)}</table>

<h2>Sessions by mode</h2>
<p class="desc">Which coaching mode sessions ran in. <code>discovery</code> / <code>sales</code> / <code>fundraising</code> are the built-ins; <code>custom</code> is any user-authored mode. <code>unknown</code> = sessions from clients that predate mode tagging.</p>
<table><tr><th>mode</th><th>sessions</th></tr>${collapsible(rowsByMode, 2)}</table>

<h2>Custom modes</h2>
<p class="desc">Custom-mode lifecycle. <code>compiled</code> = a rulebook was generated from a description (preview); <code>saved</code> = persisted (new or updated); <code>shared</code> = a share link was minted; <code>imported</code> = a shared mode was subscribed to via a link. Mode names/descriptions are never sent — only the action.</p>
<table><tr><th>action</th><th>n</th></tr>${collapsible(rowsCustomModes, 2)}</table>

<h2>Audit exports</h2>
<p class="desc">Post-call export/copy actions, grouped by format. Signals whether founders actually take the audit out of the app.</p>
<table><tr><th>format</th><th>n</th></tr>${collapsible(rowsAuditExports, 2)}</table>

<h2>Collapsed report surfaces opened</h2>
<p class="desc">The digest-first report bets that the four digest blocks answer the question and most readers never expand further. This is the check. <code>deeper_report:&lt;mode&gt;</code> = the collapsed "Deeper report" body was opened on an audit of that mode; <code>ask_history</code> = the ask bar's past-questions list was opened. Only the mode slug is sent — a custom mode reports <code>custom</code>, never its name. Read against session volume in "Sessions by mode": a low ratio means the digest is carrying the report.</p>
<table><tr><th>surface</th><th>n</th></tr>${collapsible(rowsReportSurfaces, 3)}</table>

<h2>Ask usage by surface</h2>
<p class="desc">Ad-hoc "ask a question" actions, grouped by where they were fired from — <code>pill</code> (floating overlay, mid-call), <code>full</code> (main window during a live call), <code>review</code> (completed session). Token cost + success rate for these are in "Token usage by surface + model" under <code>ask</code>.</p>
<table><tr><th>origin</th><th>n</th></tr>${collapsible(rowsAskByOrigin, 3)}</table>

<h2>Session resumes by source</h2>
<p class="desc">Sessions reopened and continued as the same session, grouped by where the resume was triggered — <code>report</code> (post-call report screen) or <code>orphan</code> (a session found still "active" at launch with no live process behind it, resumed from the orphan-recovery prompt).</p>
<table><tr><th>source</th><th>n</th></tr>${collapsible(rowsSessionResumes, 2)}</table>

<h2>Other feature usage</h2>
<p class="desc"><code>followup_email_drafted</code> = post-call email drafts generated; <code>update_accepted</code> = users who clicked through to install an offered update; <code>session_mode_switched</code> = mid-call coaching-mode changes.</p>
<table><tr><th>action</th><th>n</th></tr>${collapsible(rowsFeatureUsage, 2)}</table>

<h2>Recent activations</h2>
<p class="desc">Installs bound to an email via <code>/v1/activate</code>, newest first. Sourced from the install allowlist (not telemetry), so it's present even for users who opted out of metrics. ${s.onboardingCompleted} onboarding completions recorded.</p>
<table><tr><th>activated (UTC)</th><th>email</th><th>status</th><th>install</th></tr>${collapsible(rowsActivations, 4)}</table>

<h2>Settings flipped (top 20)</h2>
<p class="desc">Which toggles users actually touch. Dotted-path key only — the value is never sent. <em>has_value</em> presence tells us whether a textarea got filled in, not what was typed.</p>
<table><tr><th>key</th><th>flips</th></tr>${collapsible(rowsSettings, 2, 12)}</table>

<h2>Recent events (last 200)</h2>
<p class="desc">Raw stream for spot-checking. <em>user</em> is the activation email when known; install IDs are truncated to 8 chars.</p>
<table><tr><th>server ts</th><th>type</th><th>user</th><th>os</th><th>version</th><th>install</th><th>attrs</th></tr>${collapsible(rowsRecent, 7, 25)}</table>

<details>
  <summary>Glossary</summary>
  <dl>
    <dt>install</dt><dd>One copy of the desktop app on one machine, identified by an anonymous UUID generated on first launch and persisted locally. Reinstalls get a new UUID.</dd>
    <dt>DAU / WAU / MAU</dt><dd>Distinct installs that sent any event in the last 1 / 7 / 30 days. Includes <code>app_launched</code>, so a user opening Nugget without running a session still counts.</dd>
    <dt>activated</dt><dd>An install that has fired ≥1 <code>session_started</code> event ever — i.e. ran the app for real, not just opened the window.</dd>
    <dt>returning</dt><dd>An install that ran sessions on ≥2 distinct calendar days. Coarse retention proxy.</dd>
    <dt>week-2 retention</dt><dd>Of installs ≥14 days old, the share that ran a session in days 7–14 after install. The "did they come back without me nudging them?" number. Younger installs aren't eligible — they haven't had the chance.</dd>
    <dt>active installs (7d) / calls per active</dt><dd>Installs with ≥1 session_started in the trailing 7 days, plus how many sessions they averaged. The &ge;2/week share is the threshold for "really doing discovery" — fewer and they're just running occasional calls.</dd>
    <dt>nudge dismissal rate</dt><dd>sum(dismissed) / sum(nudges_fired) across every completed session. &gt;90% means founders are flicking the live coach away — investigate prompt aggressiveness or false-positive rate.</dd>
    <dt>session_started.source</dt><dd><code>live</code> = real call recording; <code>file</code> = MP3/WAV replay against the same coach pipeline (used for testing and dogfooding regressions).</dd>
    <dt>audio_layout</dt><dd><code>stereo_mic_system</code> means mic + system audio were both captured, giving Deepgram clean L/R channels for per-speaker attribution. <code>mono</code> means we fell back to a single mixed stream and Deepgram is running diarisation. Watch fallback rate on Windows.</dd>
    <dt>platform_audio_fallback</dt><dd>True on a live session whenever the platform-native audio stack didn't fully succeed (cpal mic + WASAPI loopback on Windows, or the Swift helper on macOS). Equivalent to layout=mono on a live session.</dd>
    <dt>sys_channel_silent</dt><dd>Set on <code>session_ended</code> for live stereo calls (clients ≥ beta.51). True when the system-audio channel (the remote party) produced no audio for the whole call while the founder's mic did — i.e. the other side was silently dropped even though the session reported a healthy <code>stereo_mic_system</code> layout. This is the gap <code>platform_audio_fallback</code> misses: the capture <em>started</em> but never carried the far end.</dd>
    <dt>session_resumed</dt><dd>A session was reopened and continued as the <em>same</em> session (same id, transcript appended, not a new call). <code>source=report</code> is resuming from the post-call report screen; <code>source=orphan</code> is resuming a session the orphan-recovery scan found still marked "recording" at launch (app was killed mid-call). <code>elapsed_since_end_sec</code> is the gap since the prior end (0 when unknown, e.g. orphans with no clean end timestamp); <code>carried_utterances</code> is how much prior transcript was preloaded.</dd>
    <dt>nudge</dt><dd>An in-call coach flag (e.g. "leading question", "fluff answer"). The count is sent; the text never is.</dd>
    <dt>dismissed</dt><dd>Guidance cards the user explicitly closed. Signals nudge noise / false-positive rate.</dd>
    <dt>audit</dt><dd>The post-call Methodology Audit. Fires once per session after stop. <em>success</em> means the model returned valid JSON we could parse and persist.</dd>
    <dt>provider_error.surface</dt><dd>Which feature was making the model/transcription call when it failed: <code>transcribe</code> (Deepgram), <code>live_coach</code> (12s coach loop), <code>guidance</code> (right-gutter cards), <code>audit</code> (post-call analysis).</dd>
    <dt>provider_error.code</dt><dd>Mapped from upstream errors to a fixed allow-list: <code>rate_limited</code>, <code>auth_failed</code>, <code>timeout</code>, <code>network_error</code>, <code>upstream_5xx</code>, <code>parse_error</code>, <code>unknown</code>. Raw upstream messages never leave the device.</dd>
    <dt>p50 / p95</dt><dd>Median and 95th-percentile latency. p95 catches the long tail; p50 is the typical user experience.</dd>
    <dt>token usage</dt><dd>Total prompt + completion tokens consumed by LLM calls. <em>Prompt</em> = what we sent in. <em>Completion</em> = what came back. <em>Cached</em> = subset of prompt that hit the provider's prompt cache, billed at ~10% on Anthropic and free on DeepSeek. Higher cache hit % = lower COGS without quality loss.</dd>
    <dt>cache hit %</dt><dd>cached / prompt. A long, stable system prompt should hit ≥90% on subsequent calls within a session. Dropping over time means prompt-cache invalidation is happening somewhere and is worth investigating.</dd>
  </dl>
</details>
<script>
function tmToggle(btn){var t=btn.closest('table');if(t)t.classList.toggle('tm-expanded');}
</script>
</body></html>`;
}

function renderLogin(opts: { error: string | null; next: string }): string {
  const errorBlock = opts.error
    ? `<p class="error">${escapeHtml(opts.error)}</p>`
    : '';
  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Nugget — admin sign in</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 0; min-height: 100vh; display: flex; align-items: center; justify-content: center; background: #fafafa; color: #111; }
  .card { width: 380px; background: white; padding: 28px; border: 1px solid #eee; border-radius: 12px; box-shadow: 0 2px 8px rgba(0,0,0,0.04); }
  h1 { margin: 0 0 4px; font-size: 18px; }
  p { margin: 0 0 16px; color: #666; font-size: 13px; }
  label { display: block; font-size: 11px; text-transform: uppercase; letter-spacing: 0.06em; color: #666; margin-bottom: 6px; }
  input[type=password] { width: 100%; padding: 10px 12px; font: inherit; font-size: 13px; border: 1px solid #ddd; border-radius: 6px; box-sizing: border-box; }
  button { margin-top: 16px; width: 100%; padding: 10px; background: #111; color: white; font: inherit; font-weight: 500; border: 0; border-radius: 6px; cursor: pointer; }
  button:hover { background: #333; }
  .error { color: #b00; font-size: 12px; margin-top: 12px; }
</style></head>
<body>
<form class="card" method="POST" action="/admin/login">
  <h1>Nugget admin</h1>
  <p>Paste the admin token to continue. The session lasts 7 days on this device.</p>
  <label for="token">Admin token</label>
  <input id="token" name="token" type="password" autocomplete="current-password" required autofocus />
  <input type="hidden" name="next" value="${escapeHtml(opts.next)}" />
  <button type="submit">Sign in</button>
  ${errorBlock}
</form>
</body></html>`;
}

const setKeyBody = z.object({
  value: z.string().min(8).max(512),
});

const providerParam = z.object({
  provider: z.enum(ALLOWED_PROVIDERS),
});

const setModelBody = z.object({
  provider: z.string().min(1).max(64),
  model: z.string().min(1).max(128),
});

const surfaceParam = z.object({
  surface: z.enum(ALLOWED_SURFACES),
});

const installIdSchema = z.string().uuid();
const installBody = z.object({
  install_id: installIdSchema,
  note: z.string().max(280).optional(),
});
const revokeBody = z.object({
  reason: z.string().max(280).optional(),
});
const attributionBody = z.object({
  install_id: installIdSchema,
  email: z.string().email(),
  note: z.string().max(280).optional(),
});
const versionBody = z.object({
  value: z.string().regex(/^\d+\.\d+\.\d+(-[\w.]+)?$/),
});

export function createAdminRoutes(deps: AdminRouteDeps): Hono {
  const { db, adminToken, sessionSecret, providerKeys, surfaceModels, installs, minVersion, activation, backendErrors } = deps;
  const app = new Hono();

  // ── Login / logout (HTML-form friendly, public) ────────────────
  // Browsers don't have a native bearer-token prompt, so a non-
  // technical cofounder hits /admin/login, pastes the token once,
  // and gets a 7-day signed cookie. curl with the Authorization
  // header continues to work unchanged via the auth middleware
  // below.

  app.get('/login', (c) => {
    if (verifyCookieValue(getCookie(c, COOKIE_NAME), sessionSecret)) {
      return c.redirect('/admin/metrics');
    }
    const next = c.req.query('next') ?? '/admin/metrics';
    return c.html(renderLogin({ error: null, next }));
  });

  app.post('/login', async (c) => {
    const form = await c.req.parseBody();
    const provided =
      typeof form.token === 'string' ? form.token.trim() : '';
    const next =
      typeof form.next === 'string' && form.next.startsWith('/admin/')
        ? form.next
        : '/admin/metrics';

    if (!bearerEquals(provided, adminToken)) {
      return c.html(renderLogin({ error: 'Invalid token.', next }), 401);
    }

    setCookie(c, COOKIE_NAME, issueCookieValue(sessionSecret), {
      httpOnly: true,
      secure: true,
      sameSite: 'Lax',
      path: '/admin',
      maxAge: COOKIE_MAX_AGE_SEC,
    });
    return c.redirect(next);
  });

  app.get('/logout', (c) => {
    deleteCookie(c, COOKIE_NAME, { path: '/admin' });
    return c.redirect('/admin/login');
  });

  // ── Auth gate for everything else ──────────────────────────────
  // Accepts EITHER a valid signed cookie (browser) OR an
  // Authorization: Bearer <ADMIN_TOKEN> header (curl / scripts).
  // HTML routes redirect unauthenticated requests to /admin/login;
  // JSON / mutation routes return 401.

  app.use('*', async (c, next) => {
    const cookieOk = verifyCookieValue(
      getCookie(c, COOKIE_NAME),
      sessionSecret,
    );
    const header = c.req.header('Authorization') ?? '';
    const bearer = header.startsWith('Bearer ') ? header.slice(7) : null;
    const headerOk = bearerEquals(bearer, adminToken);

    if (cookieOk || headerOk) {
      await next();
      return;
    }

    const wantsHtml = c.req.method === 'GET' && (c.req.header('Accept') ?? '').includes('text/html');
    if (wantsHtml) {
      const here = c.req.path + (c.req.url.includes('?') ? `?${c.req.url.split('?')[1]}` : '');
      return c.redirect(`/admin/login?next=${encodeURIComponent(here)}`);
    }
    return c.json({ error: 'unauthorized' }, 401);
  });

  // Download links for testers. Mounted here (below the auth gate)
  // rather than as a public top-level route so the latest version and
  // installer URLs aren't world-enumerable — reachable only with the
  // admin cookie / bearer.
  app.route('/downloads', createDownloadsRoutes({ minVersion }));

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

  // ── Per-surface model assignments ──────────────────────────────
  // The desktop fetches /v1/models/config at session start and routes
  // every LLM call through /v1/proxy with the (provider, model) chosen
  // here. Editing a surface takes effect on the next session start.

  app.get('/models', (c) => {
    return c.json({
      surfaces: surfaceModels.list(),
      allowed: ALLOWED_SURFACES,
      providers: ALLOWED_PROVIDERS.filter((p) => p !== 'deepgram'),
    });
  });

  app.put('/models/:surface', zValidator('param', surfaceParam), zValidator('json', setModelBody), (c) => {
    const { surface } = c.req.valid('param');
    if (!isSurface(surface)) {
      return c.json({ error: 'unknown_surface' }, 400);
    }
    const { provider, model } = c.req.valid('json');
    if (!isProvider(provider) || provider === 'deepgram') {
      return c.json({ error: 'unsupported_provider' }, 400);
    }
    const updated = surfaceModels.set(surface, provider, model);
    return c.json(updated);
  });

  // ── Install allowlist ──────────────────────────────────────────
  // Invite-only beta: only installs an admin has explicitly added can
  // call /v1/proxy. The UI shows current installs + a form to add new
  // ones; revoking flips status without deleting the audit row.

  app.get('/installs', (c) => {
    return c.json({ installs: installs.list() });
  });

  app.put('/installs/:id', zValidator('json', installBody), (c) => {
    const id = c.req.param('id');
    if (!installIdSchema.safeParse(id).success) {
      return c.json({ error: 'invalid_install_id' }, 400);
    }
    const body = c.req.valid('json');
    if (body.install_id !== id) {
      return c.json({ error: 'install_id_mismatch' }, 400);
    }
    const entry = installs.add(id, body.note ?? null);
    return c.json(entry);
  });

  app.post('/installs/:id/revoke', zValidator('json', revokeBody), (c) => {
    const id = c.req.param('id');
    if (!installIdSchema.safeParse(id).success) {
      return c.json({ error: 'invalid_install_id' }, 400);
    }
    const { reason } = c.req.valid('json');
    const entry = installs.revoke(id, reason ?? null);
    if (!entry) return c.json({ error: 'unknown_install' }, 404);
    return c.json(entry);
  });

  app.delete('/installs/:id', (c) => {
    const id = c.req.param('id');
    if (!installIdSchema.safeParse(id).success) {
      return c.json({ error: 'invalid_install_id' }, 400);
    }
    return c.json({ removed: installs.remove(id) });
  });

  // ── Manual attribution (dashboard-only, grants NO access) ──────
  // Binds a telemetry install_id to an email when it doesn't resolve
  // to an activated allowlist row (diverged desktop install ids). The
  // metrics email joins COALESCE onto this table; the proxy gate never
  // reads it. See migrations/0013_install_attribution.sql.
  const listAttribution = (): AttributionEntry[] =>
    db
      .prepare<[], AttributionEntry>(
        `SELECT install_id, email, note, created_at, updated_at
           FROM install_attribution ORDER BY updated_at DESC`,
      )
      .all();

  const upsertAttribution = (
    id: string,
    email: string,
    note: string | null,
  ): void => {
    const now = Date.now();
    db.prepare(
      `INSERT INTO install_attribution (install_id, email, note, created_at, updated_at)
       VALUES (?, ?, ?, ?, ?)
       ON CONFLICT(install_id) DO UPDATE SET
         email = excluded.email,
         note = excluded.note,
         updated_at = excluded.updated_at`,
    ).run(id, email, note, now, now);
  };

  app.get('/attribution', (c) => {
    return c.json({ attribution: listAttribution() });
  });

  app.put('/attribution/:id', zValidator('json', attributionBody), (c) => {
    const id = c.req.param('id');
    if (!installIdSchema.safeParse(id).success) {
      return c.json({ error: 'invalid_install_id' }, 400);
    }
    const body = c.req.valid('json');
    if (body.install_id !== id) {
      return c.json({ error: 'install_id_mismatch' }, 400);
    }
    upsertAttribution(id, body.email, body.note ?? null);
    return c.json({ install_id: id, email: body.email, note: body.note ?? null });
  });

  app.delete('/attribution/:id', (c) => {
    const id = c.req.param('id');
    if (!installIdSchema.safeParse(id).success) {
      return c.json({ error: 'invalid_install_id' }, 400);
    }
    const r = db
      .prepare('DELETE FROM install_attribution WHERE install_id = ?')
      .run(id);
    return c.json({ removed: r.changes > 0 });
  });

  app.get('/installs-ui', (c) => {
    const flash = c.req.query('msg') ?? null;
    return c.html(renderInstallsForm(installs.list(), listAttribution(), flash));
  });

  app.post('/installs-ui', async (c) => {
    const form = await c.req.parseBody();
    const action = typeof form.action === 'string' ? form.action : '';
    const id = typeof form.install_id === 'string' ? form.install_id.trim() : '';
    if (!installIdSchema.safeParse(id).success) {
      return c.redirect('/admin/installs-ui?msg=invalid_id');
    }
    if (action === 'add') {
      const note = typeof form.note === 'string' ? form.note.trim() : '';
      installs.add(id, note || null);
      return c.redirect('/admin/installs-ui?msg=added');
    }
    if (action === 'revoke') {
      const reason = typeof form.note === 'string' ? form.note.trim() : '';
      installs.revoke(id, reason || null);
      return c.redirect('/admin/installs-ui?msg=revoked');
    }
    if (action === 'remove') {
      installs.remove(id);
      return c.redirect('/admin/installs-ui?msg=removed');
    }
    if (action === 'attribute') {
      const email = typeof form.email === 'string' ? form.email.trim() : '';
      if (!z.string().email().safeParse(email).success) {
        return c.redirect('/admin/installs-ui?msg=invalid_email');
      }
      const note = typeof form.note === 'string' ? form.note.trim() : '';
      upsertAttribution(id, email, note || null);
      return c.redirect('/admin/installs-ui?msg=attributed');
    }
    if (action === 'unattribute') {
      db.prepare('DELETE FROM install_attribution WHERE install_id = ?').run(id);
      return c.redirect('/admin/installs-ui?msg=unattributed');
    }
    return c.redirect('/admin/installs-ui?msg=unknown_action');
  });

  // ── Minimum-version pin (kill-switch) ─────────────────────────
  // Bumping this rotates every desktop build below the floor into
  // "please update" mode on their next proxy call.

  app.get('/version', (c) => {
    return c.json(minVersion.get());
  });

  app.put('/version', zValidator('json', versionBody), (c) => {
    const { value } = c.req.valid('json');
    return c.json(minVersion.set(value));
  });

  app.get('/version-ui', (c) => {
    const flash = c.req.query('msg') ?? null;
    return c.html(renderVersionForm(minVersion.get(), flash));
  });

  app.post('/version-ui', async (c) => {
    const form = await c.req.parseBody();
    const value = typeof form.value === 'string' ? form.value.trim() : '';
    try {
      minVersion.set(value);
      return c.redirect('/admin/version-ui?msg=saved');
    } catch {
      return c.redirect('/admin/version-ui?msg=invalid');
    }
  });

  // Live-versions report: which install is on which version, and
  // aggregate counts. Sourced from telemetry_events (one row per
  // install, latest server_ts wins) LEFT JOIN'd with install_allowlist
  // so installs that exist but haven't sent telemetry yet still show up
  // marked "never seen". Telemetry-disabled installs won't appear in
  // the per-version list — that's a known gap; the install_allowlist
  // join surfaces them as "never seen" so they're not invisible.
  app.get('/versions-live', (c) => {
    type LiveRow = {
      install_id: string;
      email: string | null;
      app_version: string | null;
      os: string | null;
      last_seen: number | null;
      note: string | null;
      status: string | null;
    };
    const rows = db
      .prepare<[], LiveRow>(
        `WITH latest AS (
           SELECT install_id,
                  app_version,
                  os,
                  server_ts,
                  ROW_NUMBER() OVER (PARTITION BY install_id ORDER BY server_ts DESC) AS rn
             FROM telemetry_events
         )
         SELECT a.install_id   AS install_id,
                a.email        AS email,
                l.app_version  AS app_version,
                l.os           AS os,
                l.server_ts    AS last_seen,
                a.note         AS note,
                a.status       AS status
           FROM install_allowlist a
           LEFT JOIN latest l
             ON l.install_id = a.install_id AND l.rn = 1
          ORDER BY (l.server_ts IS NULL) ASC, l.server_ts DESC`,
      )
      .all();
    return c.html(renderLiveVersions(rows));
  });

  // Custom modes overview. Per the v8 Terms §7.1/§8.1, Custom Mode
  // definitions are stored on our servers (unlike transcripts), and §5.3
  // reserves our right to review/remove shared modes — so admin
  // visibility for operations/moderation is covered. Metadata-forward:
  // we surface label / owner / share status / rule count, mirroring the
  // §5.3 public-preview line that exposes metadata but not full rule
  // bodies or descriptions.
  app.get('/custom-modes', (c) => {
    const rows = customModeAdminRows(db);
    const host = c.req.header('host') ?? 'api.nugget.rocks';
    return c.html(renderCustomModesPage(rows, host));
  });

  app.get('/custom-modes.json', (c) => {
    const host = c.req.header('host') ?? 'api.nugget.rocks';
    const rows = customModeAdminRows(db).map((r) => ({
      ...r,
      share_url:
        r.share_token && r.share_revoked_at === null
          ? `https://${host}/m/${r.share_token}`
          : null,
    }));
    return c.json({ modes: rows });
  });

  const retentionOpts = (c: { req: { query: (k: string) => string | undefined } }): RetentionOpts => ({
    maxWeeks: Number(c.req.query('weeks')) || RETENTION_DEFAULT_WEEKS,
    maxCohorts: Number(c.req.query('cohorts')) || RETENTION_DEFAULT_COHORTS,
    whoLimit: Math.min(
      ENGAGEMENT_WHO_MAX,
      Math.max(1, Number(c.req.query('who')) || ENGAGEMENT_WHO_DEFAULT),
    ),
  });
  app.get('/retention', (c) => c.html(renderRetentionPage(buildRetention(db, retentionOpts(c)))));
  app.get('/retention.json', (c) => c.json(buildRetention(db, retentionOpts(c))));

  // HTML form for /admin/models — same login as the metrics page,
  // posts back to itself, no JS needed.
  app.get('/models-ui', (c) => {
    return c.html(renderModelsForm(surfaceModels.list()));
  });

  app.post('/models-ui', async (c) => {
    const form = await c.req.parseBody();
    for (const surface of ALLOWED_SURFACES) {
      const provider = form[`${surface}__provider`];
      const model = form[`${surface}__model`];
      if (typeof provider === 'string' && typeof model === 'string') {
        const p = provider.trim();
        const m = model.trim();
        if (p && m && isProvider(p) && p !== 'deepgram') {
          surfaceModels.set(surface, p, m);
        }
      }
    }
    return c.redirect('/admin/models-ui?saved=1');
  });

  // HTML form for /admin/keys — same login as the metrics page.
  // Submitting a non-empty value upserts; empty leaves the existing
  // key untouched. Per-row Delete button removes a key entirely.
  app.get('/keys-ui', (c) => {
    const saved = c.req.query('saved') === '1';
    return c.html(renderKeysForm(providerKeys.list(), saved));
  });

  app.post('/keys-ui', async (c) => {
    const form = await c.req.parseBody();
    for (const provider of ALLOWED_PROVIDERS) {
      const value = form[`${provider}__value`];
      if (typeof value === 'string' && value.trim().length >= 8) {
        providerKeys.set(provider, value.trim());
      }
    }
    return c.redirect('/admin/keys-ui?saved=1');
  });

  app.post('/keys-ui/:provider/delete', zValidator('param', providerParam), (c) => {
    const { provider } = c.req.valid('param');
    providerKeys.remove(provider);
    return c.redirect('/admin/keys-ui?saved=1');
  });

  // ── Invites (per-user activation codes) ───────────────────────
  // Issuing an invite mints a one-time activation code for the email,
  // which the admin then sends to the tester (manually for now —
  // Resend wiring is a v2 follow-up). The tester pastes the code on
  // first launch; the desktop calls /v1/activate to redeem it for an
  // install_id + auth_token bound to the email.

  app.get('/invites', (c) => {
    return c.json({ invites: activation.listInvites() });
  });

  app.post(
    '/invites',
    zValidator(
      'json',
      z.object({ email: z.string().email(), note: z.string().max(200).optional() }),
    ),
    (c) => {
      const { email, note } = c.req.valid('json');
      const invite = activation.createInvite(email, note ?? null);
      return c.json(invite);
    },
  );

  app.get('/invites-ui', (c) => {
    const flash = c.req.query('msg') ?? null;
    return c.html(renderInvitesForm(activation.listInvites(), flash));
  });

  app.post('/invites-ui', async (c) => {
    const form = await c.req.parseBody();
    const email = typeof form.email === 'string' ? form.email.trim().toLowerCase() : '';
    const note = typeof form.note === 'string' ? form.note.trim() : '';
    if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(email)) {
      return c.redirect('/admin/invites-ui?msg=invalid_email');
    }
    activation.createInvite(email, note || null);
    return c.redirect('/admin/invites-ui?msg=created');
  });

  // ── Backend errors panel ──────────────────────────────────────
  app.get('/errors-ui', (c) => {
    const limitRaw = c.req.query('limit');
    const limit = Math.min(500, Math.max(10, Number(limitRaw) || 100));
    const rows = backendErrors.recent(limit);
    const emails = resolveEmails(db, rows.map((r) => r.installId));
    const dayMs = 24 * 60 * 60 * 1000;
    const counts = {
      lastHour: backendErrors.countSince(Date.now() - 60 * 60 * 1000),
      last24h: backendErrors.countSince(Date.now() - dayMs),
      last7d: backendErrors.countSince(Date.now() - 7 * dayMs),
    };
    return c.html(renderBackendErrorsPage(rows, counts, limit, emails));
  });

  app.get('/errors.json', (c) => {
    const limit = Math.min(500, Math.max(1, Number(c.req.query('limit')) || 100));
    return c.json({ errors: backendErrors.recent(limit) });
  });

  return app;
}

function renderInvitesForm(
  rows: ReturnType<ActivationService['listInvites']>,
  flash: string | null,
): string {
  const flashLine =
    flash === 'created' ? '<p class="ok">Invite created. Copy the code below and email it to the tester.</p>'
    : flash === 'invalid_email' ? '<p class="err">Email looks malformed.</p>'
    : '';

  const now = Date.now();
  const rowHtml = rows
    .map((r) => {
      const status =
        r.redeemedAt !== null
          ? `<span class="status-redeemed">redeemed</span>`
          : r.expiresAt < now
            ? `<span class="status-expired">expired</span>`
            : `<span class="status-pending">pending</span>`;
      return `<tr>
      <td>${escapeHtml(r.email)}</td>
      <td><code class="code">${escapeHtml(r.code)}</code></td>
      <td>${status}</td>
      <td>${escapeHtml(r.note ?? '')}</td>
      <td>${new Date(r.createdAt).toISOString()}</td>
      <td>${r.redeemedAt ? new Date(r.redeemedAt).toISOString() : new Date(r.expiresAt).toISOString() + ' (exp)'}</td>
    </tr>`;
    })
    .join('');

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Nugget — invites</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 1100px; }
  h1 { margin: 0 0 4px; }
  .desc { color: #666; font-size: 13px; margin-bottom: 18px; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; }
  th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid #eee; }
  th { color: #666; font-weight: 500; }
  input, button { font: inherit; padding: 4px 6px; }
  .add { margin: 12px 0 24px; padding: 14px 16px; background: #fafafa; border: 1px solid #eee; border-radius: 8px; }
  .add input[name=email] { width: 280px; }
  .add input[name=note] { width: 280px; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 8px; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
  .topbar strong { font-size: 12px; font-weight: 600; }
  .ok { color: #0a7c2f; font-size: 13px; }
  .err { color: #b00; font-size: 13px; }
  .code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; user-select: all; padding: 2px 4px; background: #f4f4f4; border-radius: 3px; }
  .status-redeemed { color: #0a7c2f; }
  .status-expired { color: #999; }
  .status-pending { color: #b88500; }
</style></head>
<body>
${renderAdminTopbar('invites', 'Beta invites')}
<p class="desc">
  Each invite mints a one-time activation code bound to an email.
  Email the code to the tester; they paste it on first launch and it
  redeems for an install_id + an OS-keychain-stored auth token.
  Codes expire after 14 days. Resend integration not yet wired —
  for now copy the code from the table and email it manually.
</p>
${flashLine}

<form class="add" method="POST" action="/admin/invites-ui">
  <strong>New invite</strong><br />
  <input name="email" type="email" placeholder="tester@example.com" required />
  <input name="note" placeholder="who is this? (optional)" />
  <button type="submit">Create invite</button>
</form>

<table>
  <tr><th>email</th><th>code</th><th>status</th><th>note</th><th>created</th><th>redeemed / expires</th></tr>
  ${rowHtml || '<tr><td colspan="6">no invites yet</td></tr>'}
</table>
</body></html>`;
}

function renderInstallsForm(
  rows: ReturnType<InstallService['list']>,
  attributions: AttributionEntry[],
  flash: string | null,
): string {
  const flashLine =
    flash === 'added' ? '<p class="ok">Install added.</p>'
    : flash === 'revoked' ? '<p class="ok">Install revoked.</p>'
    : flash === 'removed' ? '<p class="ok">Install removed.</p>'
    : flash === 'attributed' ? '<p class="ok">Attribution saved.</p>'
    : flash === 'unattributed' ? '<p class="ok">Attribution removed.</p>'
    : flash === 'invalid_email' ? '<p class="err">A valid email is required.</p>'
    : flash === 'invalid_id' ? '<p class="err">install_id must be a UUID.</p>'
    : flash === 'unknown_action' ? '<p class="err">Unknown action.</p>'
    : '';

  const attrRowHtml = attributions
    .map(
      (a) => `<tr>
      <td><code>${escapeHtml(a.install_id)}</code></td>
      <td>${escapeHtml(a.email)}</td>
      <td>${escapeHtml(a.note ?? '')}</td>
      <td>${new Date(a.updated_at).toISOString()}</td>
      <td>
        <form method="POST" action="/admin/installs-ui" style="display:inline" onsubmit="return confirm('Remove this attribution?');">
          <input type="hidden" name="install_id" value="${escapeHtml(a.install_id)}" />
          <input type="hidden" name="action" value="unattribute" />
          <button type="submit">Remove</button>
        </form>
      </td>
    </tr>`,
    )
    .join('');

  const rowHtml = rows
    .map(
      (r) => `<tr class="${r.status === 'revoked' ? 'revoked' : ''}">
      <td><code>${escapeHtml(r.installId)}</code></td>
      <td>${escapeHtml(r.status)}</td>
      <td>${escapeHtml(r.note ?? '')}</td>
      <td>${new Date(r.addedAt).toISOString()}</td>
      <td>${r.revokedAt ? new Date(r.revokedAt).toISOString() : '—'}</td>
      <td>
        <form method="POST" action="/admin/installs-ui" style="display:inline">
          <input type="hidden" name="install_id" value="${escapeHtml(r.installId)}" />
          <input type="hidden" name="action" value="${r.status === 'revoked' ? 'add' : 'revoke'}" />
          <button type="submit">${r.status === 'revoked' ? 'Re-activate' : 'Revoke'}</button>
        </form>
        <form method="POST" action="/admin/installs-ui" style="display:inline" onsubmit="return confirm('Forget this install entirely?');">
          <input type="hidden" name="install_id" value="${escapeHtml(r.installId)}" />
          <input type="hidden" name="action" value="remove" />
          <button type="submit">Remove</button>
        </form>
      </td>
    </tr>`,
    )
    .join('');

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Discovery — installs</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 1100px; }
  h1 { margin: 0 0 4px; }
  .desc { color: #666; font-size: 13px; margin-bottom: 18px; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; }
  th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid #eee; }
  th { color: #666; font-weight: 500; }
  tr.revoked td { color: #999; }
  input, button { font: inherit; padding: 4px 6px; }
  .add { margin: 12px 0 24px; padding: 14px 16px; background: #fafafa; border: 1px solid #eee; border-radius: 8px; }
  .add input[name=install_id] { width: 320px; }
  .add input[name=note] { width: 280px; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 8px; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
  .topbar strong { font-size: 12px; font-weight: 600; }
  .ok { color: #0a7c2f; font-size: 13px; }
  .err { color: #b00; font-size: 13px; }
</style></head>
<body>
${renderAdminTopbar('installs', 'Install allowlist')}
<p class="desc">
  Only installs on this list (status = <code>active</code>) can call
  <code>/v1/proxy/*</code>. New testers paste their <code>install_id</code> from
  the desktop's About dialog; you add it here. Revoking flips status to
  <code>revoked</code> and rejects future calls without losing the audit row.
</p>
${flashLine}

<form class="add" method="POST" action="/admin/installs-ui">
  <strong>Add install</strong><br />
  <input name="install_id" placeholder="UUID from desktop" required />
  <input name="note" placeholder="who is this? (optional)" />
  <input type="hidden" name="action" value="add" />
  <button type="submit">Add</button>
</form>

<table>
  <tr><th>install_id</th><th>status</th><th>note</th><th>added</th><th>revoked</th><th>actions</th></tr>
  ${rowHtml || '<tr><td colspan="6">no installs yet</td></tr>'}
</table>

<h2 style="margin-top:32px">Manual attribution</h2>
<p class="desc">
  Binds a telemetry <code>install_id</code> to an email when a tester's events
  show <code>—</code> because their desktop stamps telemetry with a different
  <code>install_id</code> than the one they activated with. This is
  dashboard-only — it resolves the <em>Recent events</em> / custom-mode owner
  columns and grants <strong>no</strong> proxy access.
</p>
${flashLine}

<form class="add" method="POST" action="/admin/installs-ui">
  <strong>Attribute install</strong><br />
  <input name="install_id" placeholder="telemetry UUID (from Recent events)" required />
  <input name="email" type="email" placeholder="email to attribute to" required />
  <input name="note" placeholder="who / why (optional)" />
  <input type="hidden" name="action" value="attribute" />
  <button type="submit">Attribute</button>
</form>

<table>
  <tr><th>install_id</th><th>email</th><th>note</th><th>updated</th><th>actions</th></tr>
  ${attrRowHtml || '<tr><td colspan="5">no manual attributions</td></tr>'}
</table>
</body></html>`;
}

// ── Retention ──────────────────────────────────────────────────────
// Cohort retention from telemetry alone: each install's first-seen
// timestamp anchors a weekly cohort, and a session_started in week N
// after that anchor counts the install as retained in week N. No new
// event types needed — purely derived from server_ts + event_type.

const WEEK_MS = 7 * 24 * 60 * 60 * 1000;
// Defaults + hard caps for the retention grid. `weeks`/`cohorts` query
// params override the defaults within these bounds so the window can be
// widened over time without a code change. The grid only renders columns
// some cohort has actually aged into (see `displayedWeeks`), so early on
// it stays small and grows naturally.
const RETENTION_DEFAULT_WEEKS = 12;
const RETENTION_MIN_DISPLAY_WEEKS = 4;
const RETENTION_HARD_MAX_WEEKS = 52;
const RETENTION_DEFAULT_COHORTS = 26;
const RETENTION_HARD_MAX_COHORTS = 200;

// ── Engagement-depth buckets ───────────────────────────────────────
// How many installs ran 1 / 2 / … live calls, and how long calls run.
// "Live call" = a session_started with source='live' (file replays are
// testing, not real discovery). Half-open ranges: a value v lands in the
// bucket where v >= lo && (hi === null || v <= hi) for counts, and
// v >= lo && (hi === null || v < hi) for durations (seconds).
const LIVE_CALL_BUCKETS: ReadonlyArray<{ label: string; lo: number; hi: number | null }> = [
  { label: '1', lo: 1, hi: 1 },
  { label: '2', lo: 2, hi: 2 },
  { label: '3', lo: 3, hi: 3 },
  { label: '4', lo: 4, hi: 4 },
  { label: '5', lo: 5, hi: 5 },
  { label: '6–10', lo: 6, hi: 10 },
  { label: '11+', lo: 11, hi: null },
];
const CALL_LENGTH_BUCKETS: ReadonlyArray<{ label: string; lo: number; hi: number | null }> = [
  { label: '<5m', lo: 0, hi: 300 },
  { label: '5–15m', lo: 300, hi: 900 },
  { label: '15–30m', lo: 900, hi: 1800 },
  { label: '30–60m', lo: 1800, hi: 3600 },
  { label: '60m+', lo: 3600, hi: null },
];
// Who's-calling table is capped so the page stays light; widen with
// ?who=<n>. Total is always reported so truncation is visible.
const ENGAGEMENT_WHO_DEFAULT = 100;
const ENGAGEMENT_WHO_MAX = 1000;

// Internal / founder accounts excluded from retention so the team's own
// dogfooding doesn't inflate the numbers. Lowercased to match the
// activation flow (which normalizes emails to lowercase). Hardcoded on
// purpose for now — small, known, pre-PMF; promote to an admin-managed
// list if it grows. Resolved to install_ids via install_allowlist at
// query time, so it only affects installs activated under these emails.
// Applied to the Retention page only (the main Metrics page still counts
// everyone).
const INTERNAL_EMAILS: readonly string[] = [
  'founder@example.com',
  'founder.personal@gmail.com',
  'cofounder.personal@gmail.com',
];

function weekStartMs(ms: number): number {
  const d = new Date(ms);
  const mondayOffset = (d.getUTCDay() + 6) % 7; // 0 = Monday
  return Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() - mondayOffset);
}

// Engagement depth: who is actually running calls, how often, how long.
// Derived from the same install universe + internal-account exclusions as
// the cohort grid above, so the two read consistently.
interface EngagementData {
  liveCallDist: {
    buckets: Array<{ label: string; installs: number }>;
    zeroCallInstalls: number; // launched but never ran a live call yet
    summary: { withCall: number; medianCalls: number; twoPlus: number; fivePlus: number };
  };
  callLengthDist: {
    buckets: Array<{ label: string; calls: number }>;
    totalCalls: number; // all session_ended (live + replay); no source tag exists
  };
  who: {
    rows: Array<{
      installId: string;
      email: string | null;
      note: string | null; // allowlist "who is this?" — labels manually-added installs that have no email
      liveCalls: number;
      totalCallSec: number;
      firstSeen: number;
      lastActive: number;
    }>;
    shown: number;
    total: number;
  };
}

interface RetentionData {
  generatedAt: number;
  maxWeeks: number; // window requested (columns computed up to here)
  displayedWeeks: number; // furthest offset any cohort has aged into
  totalInstalls: number;
  totalCohorts: number;
  shownCohorts: number;
  cohorts: Array<{ cohort: string; startMs: number; size: number; cells: Array<number | null> }>;
  headline: Array<{ week: number; retained: number; eligible: number }>;
  stickiness: { dau: number; wau: number; mau: number };
  engagement: EngagementData;
  excluded: { emails: readonly string[]; installCount: number };
}

interface RetentionOpts {
  maxWeeks: number;
  maxCohorts: number;
  whoLimit: number;
}

// Engagement depth is computed from the same exclusion set + install
// universe the cohort grid uses (passed in), so both stay consistent.
function buildEngagement(
  db: DB,
  excludedSet: Set<string>,
  firstSeen: Map<string, number>,
  whoLimit: number,
): EngagementData {
  // Live-call counts per non-excluded install — source='live' only, so
  // file-replay test sessions don't inflate the distribution.
  const liveCallCount = new Map(
    db
      .prepare<[], { id: string; n: number }>(
        `SELECT install_id AS id, COUNT(*) AS n
           FROM telemetry_events
          WHERE event_type = 'session_started'
            AND json_extract(attrs_json, '$.source') = 'live'
          GROUP BY install_id`,
      )
      .all()
      .filter((r) => !excludedSet.has(r.id))
      .map((r) => [r.id, r.n] as const),
  );

  const liveBuckets = LIVE_CALL_BUCKETS.map((b) => ({ label: b.label, installs: 0 }));
  const counts: number[] = [];
  for (const n of liveCallCount.values()) {
    if (n < 1) continue;
    counts.push(n);
    const idx = LIVE_CALL_BUCKETS.findIndex((b) => n >= b.lo && (b.hi === null || n <= b.hi));
    if (idx >= 0 && liveBuckets[idx]) liveBuckets[idx].installs++;
  }
  counts.sort((a, b) => a - b);
  const withCall = counts.length;
  const medianCalls =
    withCall === 0
      ? 0
      : withCall % 2 === 1
        ? (counts[(withCall - 1) / 2] ?? 0)
        : ((counts[withCall / 2 - 1] ?? 0) + (counts[withCall / 2] ?? 0)) / 2;

  // Installs that launched (in the universe) but never ran a live call.
  let zeroCallInstalls = 0;
  for (const id of firstSeen.keys()) {
    if (!liveCallCount.has(id)) zeroCallInstalls++;
  }

  // Call durations come off session_ended, which has no source field —
  // so this distribution is all sessions (live + replay), flagged on the
  // page. Same pass sums per-install call time for the who's-calling table.
  const durations = db
    .prepare<[], { id: string; d: number }>(
      `SELECT install_id AS id,
              CAST(json_extract(attrs_json, '$.duration_sec') AS INTEGER) AS d
         FROM telemetry_events
        WHERE event_type = 'session_ended'`,
    )
    .all()
    .filter((r) => !excludedSet.has(r.id));
  const lengthBuckets = CALL_LENGTH_BUCKETS.map((b) => ({ label: b.label, calls: 0 }));
  const totalCallSec = new Map<string, number>();
  for (const r of durations) {
    const d = r.d ?? 0;
    const idx = CALL_LENGTH_BUCKETS.findIndex((b) => d >= b.lo && (b.hi === null || d < b.hi));
    if (idx >= 0 && lengthBuckets[idx]) lengthBuckets[idx].calls++;
    totalCallSec.set(r.id, (totalCallSec.get(r.id) ?? 0) + d);
  }

  // email is set only by the activation flow; note is the manual-add
  // "who is this?" label — fall back to it so pre-activation installs
  // resolve to a name instead of a bare id.
  const idLabels = new Map(
    db
      .prepare<[], { id: string; email: string | null; note: string | null }>(
        `SELECT install_id AS id, email, note FROM install_allowlist`,
      )
      .all()
      .map((r) => [r.id, { email: r.email, note: r.note }] as const),
  );
  const lastActive = new Map(
    db
      .prepare<[], { id: string; last: number }>(
        `SELECT install_id AS id, MAX(server_ts) AS last
           FROM telemetry_events GROUP BY install_id`,
      )
      .all()
      .map((r) => [r.id, r.last] as const),
  );

  const whoAll = [...liveCallCount.entries()]
    .filter(([, n]) => n >= 1)
    .map(([id, n]) => ({
      installId: id,
      email: idLabels.get(id)?.email ?? null,
      note: idLabels.get(id)?.note ?? null,
      liveCalls: n,
      totalCallSec: totalCallSec.get(id) ?? 0,
      firstSeen: firstSeen.get(id) ?? 0,
      lastActive: lastActive.get(id) ?? 0,
    }))
    .sort(
      (a, b) =>
        b.liveCalls - a.liveCalls ||
        b.totalCallSec - a.totalCallSec ||
        (a.installId < b.installId ? -1 : 1),
    );

  return {
    liveCallDist: {
      buckets: liveBuckets,
      zeroCallInstalls,
      summary: { withCall, medianCalls, twoPlus: counts.filter((n) => n >= 2).length, fivePlus: counts.filter((n) => n >= 5).length },
    },
    callLengthDist: { buckets: lengthBuckets, totalCalls: durations.length },
    who: {
      rows: whoAll.slice(0, whoLimit),
      shown: Math.min(whoAll.length, whoLimit),
      total: whoAll.length,
    },
  };
}

function buildRetention(db: DB, opts: RetentionOpts): RetentionData {
  const now = Date.now();
  const maxWeeks = Math.min(RETENTION_HARD_MAX_WEEKS, Math.max(1, opts.maxWeeks));
  const maxCohorts = Math.min(RETENTION_HARD_MAX_COHORTS, Math.max(1, opts.maxCohorts));

  // Resolve the internal-accounts list to install_ids and drop them from
  // every part of the calculation below.
  const excludedIds = INTERNAL_EMAILS.length
    ? db
        .prepare<string[], { id: string }>(
          `SELECT install_id AS id FROM install_allowlist
            WHERE lower(email) IN (${INTERNAL_EMAILS.map(() => '?').join(',')})`,
        )
        .all(...INTERNAL_EMAILS)
        .map((r) => r.id)
    : [];
  const excludedSet = new Set(excludedIds);

  // Retention universe = installs that actually launched or ran a session.
  // Anchoring on app_launched / session_started (rather than *any* event)
  // excludes installs whose only telemetry is a metrics_opt_out or a
  // settings_changed — i.e. people we have no usage signal for — so they
  // don't sink the cohort as permanent non-retainers. Never-redeemed
  // invitees never reach here at all: no install_id means no telemetry.
  const firsts = db
    .prepare<[], { id: string; first: number }>(
      `SELECT install_id AS id, MIN(server_ts) AS first
         FROM telemetry_events
        WHERE event_type IN ('app_launched', 'session_started')
        GROUP BY install_id`,
    )
    .all()
    .filter((r) => !excludedSet.has(r.id));
  const firstSeen = new Map(firsts.map((r) => [r.id, r.first]));

  const sessions = db
    .prepare<[], { id: string; ts: number }>(
      `SELECT install_id AS id, server_ts AS ts
         FROM telemetry_events WHERE event_type = 'session_started'`,
    )
    .all();

  // install_id -> set of week-offsets in which it ran a session
  const activeWeeks = new Map<string, Set<number>>();
  for (const s of sessions) {
    const f = firstSeen.get(s.id);
    if (f == null) continue;
    const off = Math.floor((s.ts - f) / WEEK_MS);
    if (off < 0 || off > maxWeeks) continue;
    let set = activeWeeks.get(s.id);
    if (!set) {
      set = new Set();
      activeWeeks.set(s.id, set);
    }
    set.add(off);
  }

  // Group installs into cohorts by the Monday of their first-seen week.
  const cohortMap = new Map<string, { startMs: number; ids: string[] }>();
  for (const [id, f] of firstSeen) {
    const startMs = weekStartMs(f);
    const key = new Date(startMs).toISOString().slice(0, 10);
    let c = cohortMap.get(key);
    if (!c) {
      c = { startMs, ids: [] };
      cohortMap.set(key, c);
    }
    c.ids.push(id);
  }

  // Only render columns some cohort has actually aged into — keeps the
  // grid compact early on and lets it widen as cohorts mature, capped at
  // the requested window.
  let displayedWeeks = RETENTION_MIN_DISPLAY_WEEKS;
  for (const c of cohortMap.values()) {
    const matured = Math.min(maxWeeks, Math.floor((now - c.startMs) / WEEK_MS));
    if (matured > displayedWeeks) displayedWeeks = matured;
  }
  displayedWeeks = Math.min(displayedWeeks, maxWeeks);

  const allCohorts = [...cohortMap.entries()].sort((a, b) => (a[0] < b[0] ? 1 : -1));
  const totalCohorts = allCohorts.length;
  const cohorts = allCohorts.slice(0, maxCohorts).map(([cohort, c]) => {
    const maturedWeeks = Math.floor((now - c.startMs) / WEEK_MS);
    const cells: Array<number | null> = [];
    for (let w = 0; w <= displayedWeeks; w++) {
      if (w > maturedWeeks) {
        cells.push(null); // window hasn't elapsed yet
        continue;
      }
      const retained = c.ids.filter((id) => activeWeeks.get(id)?.has(w)).length;
      cells.push(c.ids.length > 0 ? retained / c.ids.length : 0);
    }
    return { cohort, startMs: c.startMs, size: c.ids.length, cells };
  });

  // Aggregate headline retention at W1 / W2 / W4 across cohorts old
  // enough to be eligible for that week.
  const headline = [1, 2, 4].map((week) => {
    let retained = 0;
    let eligible = 0;
    for (const c of cohortMap.values()) {
      if (Math.floor((now - c.startMs) / WEEK_MS) < week) continue;
      eligible += c.ids.length;
      retained += c.ids.filter((id) => activeWeeks.get(id)?.has(week)).length;
    }
    return { week, retained, eligible };
  });

  const notIn = excludedIds.length
    ? ` AND install_id NOT IN (${excludedIds.map(() => '?').join(',')})`
    : '';
  const stickStmt = db.prepare<Array<number | string>, { n: number }>(
    `SELECT COUNT(DISTINCT install_id) AS n FROM telemetry_events WHERE server_ts >= ?${notIn}`,
  );
  const activeSince = (since: number): number =>
    stickStmt.get(since, ...excludedIds)?.n ?? 0;

  return {
    generatedAt: now,
    maxWeeks,
    displayedWeeks,
    totalInstalls: firsts.length,
    totalCohorts,
    shownCohorts: cohorts.length,
    cohorts,
    headline,
    stickiness: {
      dau: activeSince(now - 24 * 60 * 60 * 1000),
      wau: activeSince(now - 7 * 24 * 60 * 60 * 1000),
      mau: activeSince(now - 30 * 24 * 60 * 60 * 1000),
    },
    engagement: buildEngagement(db, excludedSet, firstSeen, opts.whoLimit),
    excluded: { emails: INTERNAL_EMAILS, installCount: excludedIds.length },
  };
}

function renderRetentionPage(r: RetentionData): string {
  const ts = (ms: number): string => new Date(ms).toISOString();
  const pct = (a: number, b: number): string => (b > 0 ? `${((a / b) * 100).toFixed(0)}%` : '—');

  const day = (ms: number): string => new Date(ms).toISOString().slice(0, 10);

  // Heat shade for a retention fraction (0..1). Light → strong green. The
  // title gives the absolute calendar window for that cohort+offset, since
  // the Wn columns themselves are relative to each cohort's own start.
  const cellHtml = (v: number | null, startMs: number, w: number): string => {
    const winStart = startMs + w * WEEK_MS;
    const title = `${day(winStart)} – ${day(winStart + WEEK_MS - 1)}`;
    if (v === null) return `<td title="${title}" style="color:#ccc">·</td>`;
    const alpha = (0.08 + 0.62 * v).toFixed(2);
    return `<td title="${title}" style="background:rgba(16,124,47,${alpha})">${(v * 100).toFixed(0)}%</td>`;
  };

  const headCols = Array.from({ length: r.displayedWeeks + 1 }, (_, w) => `<th>W${w}</th>`).join('');
  const cohortRows = r.cohorts
    .map(
      (c) =>
        `<tr><td>${escapeHtml(c.cohort)}</td><td>${c.size}</td>${c.cells
          .map((v, w) => cellHtml(v, c.startMs, w))
          .join('')}</tr>`,
    )
    .join('');

  const truncated = r.totalCohorts - r.shownCohorts;
  const truncNote =
    truncated > 0
      ? ` Showing the ${r.shownCohorts} most recent of ${r.totalCohorts} cohorts — <a href="/admin/retention?cohorts=${r.totalCohorts}&weeks=${r.maxWeeks}">show all</a>.`
      : '';

  const stick = r.stickiness;
  const stickPct = stick.mau > 0 ? `${((stick.dau / stick.mau) * 100).toFixed(0)}%` : '—';

  // ── Engagement depth ──────────────────────────────────────────────
  const e = r.engagement;
  const sum = e.liveCallDist.summary;
  const fmtDur = (s: number): string => {
    const h = Math.floor(s / 3600);
    const m = Math.round((s % 3600) / 60);
    if (h > 0) return `${h}h ${m}m`;
    if (m > 0) return `${m}m`;
    return `${s}s`;
  };
  // Horizontal bars sized to the biggest bucket in the set.
  const barRows = (rows: Array<{ label: string; n: number }>, color: string): string => {
    const max = Math.max(1, ...rows.map((x) => x.n));
    return rows
      .map(
        (x) =>
          `<tr><td class="lbl">${escapeHtml(x.label)}</td><td class="num">${x.n}</td><td class="barcell"><span class="bar" style="width:${((x.n / max) * 100).toFixed(1)}%;background:${color}"></span></td></tr>`,
      )
      .join('');
  };
  const liveBarRows = barRows(
    e.liveCallDist.buckets.map((b) => ({ label: b.label, n: b.installs })),
    '#107c2f',
  );
  const lenBarRows = barRows(
    e.callLengthDist.buckets.map((b) => ({ label: b.label, n: b.calls })),
    '#2f6fb0',
  );
  const whoTrunc = e.who.total - e.who.shown;
  const whoNote =
    whoTrunc > 0
      ? ` Showing the top ${e.who.shown} of ${e.who.total} — <a href="/admin/retention?who=${e.who.total}">show all</a>.`
      : '';
  const whoRows = e.who.rows
    .map((w) => {
      // email (verified) → note ("who is this?") → short install-id.
      const label = w.email ?? w.note ?? `${w.installId.slice(0, 8)}…`;
      const tag = !w.email && w.note ? ' <span class="cap">(note)</span>' : '';
      return `<tr><td class="who" title="${escapeHtml(w.installId)}">${escapeHtml(label)}${tag}</td><td>${w.liveCalls}</td><td>${fmtDur(w.totalCallSec)}</td><td>${day(w.firstSeen)}</td><td>${day(w.lastActive)}</td></tr>`;
    })
    .join('');

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Retention — Nugget admin</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 1100px; }
  h1 { margin: 0 0 4px; }
  h2 { margin: 28px 0 4px; font-size: 14px; text-transform: uppercase; letter-spacing: 0.04em; color: #666; }
  .desc { color: #666; font-size: 13px; margin: 0 0 12px; line-height: 1.5; }
  .scroll { overflow-x: auto; border: 1px solid #eee; border-radius: 6px; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; }
  th, td { text-align: center; padding: 6px 8px; border-bottom: 1px solid #eee; white-space: nowrap; }
  /* Pin the cohort + size columns so they stay visible when the week
     columns scroll horizontally. */
  th:first-child, td:first-child { text-align: left; position: sticky; left: 0; background: #fff; z-index: 2; }
  th:nth-child(2), td:nth-child(2) { position: sticky; left: 96px; background: #fff; z-index: 2; }
  th:first-child { min-width: 96px; }
  th { color: #666; font-weight: 500; }
  .cards { display: grid; grid-template-columns: repeat(4, 1fr); gap: 12px; margin: 8px 0 16px; }
  .cards div { padding: 12px; border: 1px solid #eee; border-radius: 6px; }
  .cards span { display: block; font-size: 11px; color: #666; text-transform: uppercase; }
  .cards strong { font-size: 22px; }
  .cards em { display: block; font-style: normal; color: #888; font-size: 11px; margin-top: 4px; }
  .meta { color: #888; font-size: 12px; }
  h3 { margin: 14px 0 6px; font-size: 12px; text-transform: uppercase; letter-spacing: 0.03em; color: #888; font-weight: 500; }
  .cap { text-transform: none; letter-spacing: 0; color: #aaa; font-size: 10px; }
  .fine { color: #999; font-size: 11px; margin: 6px 0 0; line-height: 1.45; }
  /* Engagement histograms: two side-by-side label/count/bar tables. */
  .ehist { display: grid; grid-template-columns: 1fr 1fr; gap: 24px; align-items: start; }
  .ehist table { width: 100%; }
  .etbl td { border-bottom: 1px solid #f3f3f3; position: static; }
  .etbl .lbl { text-align: left; white-space: nowrap; width: 70px; color: #444; }
  .etbl .num { text-align: right; width: 44px; font-variant-numeric: tabular-nums; color: #111; }
  .etbl .barcell { text-align: left; padding-left: 10px; }
  .bar { display: inline-block; height: 12px; border-radius: 3px; min-width: 2px; vertical-align: middle; }
  .whotbl td, .whotbl th { position: static; }
  .whotbl td:first-child, .whotbl th:first-child { text-align: left; }
  .whotbl .who { font-variant-numeric: tabular-nums; }
  .excluded { background: #fff8e6; border: 1px solid #f0e2bd; border-radius: 6px; padding: 10px 12px; font-size: 12px; color: #6b5b1f; margin: 10px 0 4px; line-height: 1.5; }
  .excluded code { background: #fff; border: 1px solid #eadfbf; border-radius: 3px; padding: 0 4px; }
  details { margin-top: 32px; padding: 12px 16px; background: #fafafa; border: 1px solid #eee; border-radius: 8px; }
  details summary { cursor: pointer; font-weight: 500; font-size: 13px; }
  details dl { font-size: 12px; line-height: 1.5; }
  details dt { font-weight: 500; margin-top: 8px; color: #111; }
  details dd { margin: 0; color: #555; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
</style></head>
<body>
${renderAdminTopbar('retention', 'Retention')}
<div class="meta">generated ${ts(r.generatedAt)} · ${r.totalInstalls} installs (after exclusions)</div>
${
  r.excluded.emails.length
    ? `<div class="excluded"><strong>Excluded internal accounts</strong> (${r.excluded.installCount} install${r.excluded.installCount === 1 ? '' : 's'} matched): ${r.excluded.emails.map((e) => `<code>${escapeHtml(e)}</code>`).join(', ')}. These are filtered from every number on this page so team dogfooding doesn't inflate retention.</div>`
    : ''
}

<h2>Headline retention</h2>
<p class="desc">Universe = installs that redeemed an invite and launched an official build (never-redeemed invitees and metrics opt-outs aren't counted). Share of those that ran a session in week N after first launch, across all cohorts old enough to qualify. <em>Stickiness</em> = DAU/MAU — how many of the last 30 days' installs showed up in the last 24h.</p>
<div class="cards">
  <div><span>W1 retention</span><strong>${pct(r.headline[0]?.retained ?? 0, r.headline[0]?.eligible ?? 0)}</strong><em>${r.headline[0]?.retained ?? 0} of ${r.headline[0]?.eligible ?? 0} eligible</em></div>
  <div><span>W2 retention</span><strong>${pct(r.headline[1]?.retained ?? 0, r.headline[1]?.eligible ?? 0)}</strong><em>${r.headline[1]?.retained ?? 0} of ${r.headline[1]?.eligible ?? 0} eligible</em></div>
  <div><span>W4 retention</span><strong>${pct(r.headline[2]?.retained ?? 0, r.headline[2]?.eligible ?? 0)}</strong><em>${r.headline[2]?.retained ?? 0} of ${r.headline[2]?.eligible ?? 0} eligible</em></div>
  <div><span>stickiness</span><strong>${stickPct}</strong><em>DAU ${stick.dau} · WAU ${stick.wau} · MAU ${stick.mau}</em></div>
</div>

<h2>Cohort retention (session-based)</h2>
<p class="desc">Each row is the cohort of installs whose first launch landed in that week (Monday-anchored, UTC). Cells are the % of the cohort that ran a <code>session_started</code> in that week-offset (hover a cell for its absolute date window). W0 &lt; 100% means some installs launched but never ran a session that first week. <code>·</code> = the window hasn't elapsed yet. Columns auto-grow as cohorts age (currently W0–W${r.displayedWeeks}); widen with <code>?weeks=${Math.min(RETENTION_HARD_MAX_WEEKS, r.maxWeeks + 12)}</code>.${truncNote} <strong>Small-N warning:</strong> at this scale a single install swings a cohort by a lot — read the <em>size</em> column before trusting a row.</p>
<div class="scroll">
<table>
<tr><th>cohort (wk of)</th><th>size</th>${headCols}</tr>
${cohortRows || `<tr><td colspan="${r.displayedWeeks + 3}">no data</td></tr>`}
</table>
</div>

<h2>Engagement depth</h2>
<p class="desc">How many <em>live</em> calls each install has run (file-replay test sessions excluded), how long calls last, and who's actually calling. Same universe and internal-account exclusions as the grid above. <em>Live call</em> = a <code>session_started</code> with <code>source=live</code>.</p>
<div class="cards">
  <div><span>installs with a live call</span><strong>${sum.withCall}</strong><em>${e.liveCallDist.zeroCallInstalls} launched, no live call yet</em></div>
  <div><span>median live calls</span><strong>${sum.medianCalls}</strong><em>among installs with ≥1 call</em></div>
  <div><span>≥2 live calls</span><strong>${pct(sum.twoPlus, sum.withCall)}</strong><em>${sum.twoPlus} of ${sum.withCall} — repeat callers</em></div>
  <div><span>≥5 live calls</span><strong>${pct(sum.fivePlus, sum.withCall)}</strong><em>${sum.fivePlus} of ${sum.withCall} — committed</em></div>
</div>
<div class="ehist">
  <div>
    <h3>Installs by live-call count</h3>
    <table class="etbl">${liveBarRows || '<tr><td>no data</td></tr>'}</table>
  </div>
  <div>
    <h3>Calls by length <span class="cap">all sessions</span></h3>
    <table class="etbl">${lenBarRows || '<tr><td>no data</td></tr>'}</table>
    <p class="fine">Length comes off <code>session_ended</code>, which carries no source — so this counts live + replay (${e.callLengthDist.totalCalls} call${e.callLengthDist.totalCalls === 1 ? '' : 's'}). Real users rarely run replays, so it tracks live calls closely.</p>
  </div>
</div>

<h2>Who's running calls</h2>
<p class="desc">Non-excluded installs with ≥1 live call, most calls first.${whoNote} <em>Who</em> is the activation email; manually-added installs (allowlisted before email activation existed) have no email, so they fall back to their <code>note</code> ("who is this?", tagged) and then to a short install-id — hover any row for the full id. Total call time is all sessions (live + replay), same caveat as above.</p>
<div class="scroll">
<table class="whotbl">
<tr><th>who</th><th>live calls</th><th>total call time</th><th>first seen</th><th>last active</th></tr>
${whoRows || `<tr><td colspan="5">no data</td></tr>`}
</table>
</div>

<details>
  <summary>Definitions</summary>
  <dl>
    <dt>universe</dt><dd>Who's counted: installs that <strong>redeemed an invite</strong> (which is what mints an <code>install_id</code>) <strong>and launched an official release build</strong> with metrics on. Never-redeemed invitees emit no telemetry (no install_id) and are absent; dev/local builds don't emit; installs whose only event is <code>metrics_opt_out</code> are excluded so they don't read as permanent non-retainers.</dd>
    <dt>cohort</dt><dd>The set of installs whose first <code>app_launched</code>/<code>session_started</code> fell in the same week, anchored to that week's Monday (UTC). The row label is that Monday's date.</dd>
    <dt>W0 … Wn (week offset)</dt><dd>Weeks since the cohort's first launch. W0 = days 0–7, W1 = days 7–14, and so on. Relative to each cohort's own start, <em>not</em> calendar weeks — that's what makes cohorts comparable, so the columns can't be absolute dates. Hover any cell for its absolute date window.</dd>
    <dt>growth &amp; controls</dt><dd>The grid only renders columns some cohort has actually aged into, so it stays compact early and widens over time (capped at <code>weeks</code>, default ${RETENTION_DEFAULT_WEEKS}, max ${RETENTION_HARD_MAX_WEEKS}). Week columns scroll horizontally with the cohort + size columns pinned. Rows are capped at the most recent <code>cohorts</code> (default ${RETENTION_DEFAULT_COHORTS}, max ${RETENTION_HARD_MAX_COHORTS}); a "show all" link appears when truncated. Both are query params, e.g. <code>?weeks=26&amp;cohorts=52</code>.</dd>
    <dt>retention cell</dt><dd>Of the cohort, the % that ran ≥1 <code>session_started</code> (a live call or file replay — actually using it, not just opening it) during that week offset. Heat-shaded: darker green = higher.</dd>
    <dt>W0 &lt; 100%</dt><dd>Some installs launched the app but never ran a session in their first 7 days.</dd>
    <dt><code>·</code> cell</dt><dd>That week offset hasn't fully elapsed yet for that cohort, so it's left blank rather than counted as 0%.</dd>
    <dt>headline W1 / W2 / W4</dt><dd>Aggregate retention at that week across <em>all</em> cohorts old enough to be eligible (a cohort must be ≥ N weeks old to count toward WN). "Eligible" is the denominator shown under each number.</dd>
    <dt>stickiness (DAU/MAU)</dt><dd>Distinct installs active in the last 24h ÷ distinct installs active in the last 30 days. The standard "what fraction of monthly users show up on a given day" engagement ratio. "Active" here = any event, not just a session.</dd>
    <dt>DAU / WAU / MAU</dt><dd>Distinct installs that sent any event in the last 1 / 7 / 30 days (internal accounts excluded, same as everything else on this page).</dd>
    <dt>session-based</dt><dd>Retention here counts <code>session_started</code> — running a call or replay — deliberately, not <code>app_launched</code>. Opening the app is a weaker signal than doing discovery.</dd>
    <dt>live call</dt><dd>A <code>session_started</code> event with <code>source=live</code> — an actual call. Unlike the cohort grid (which counts any session), the <em>Engagement depth</em> section counts live calls only, so file-replay test sessions don't inflate per-install call counts.</dd>
    <dt>installs by live-call count</dt><dd>Distribution of non-excluded installs by their lifetime number of live calls (1, 2, 3, 4, 5, 6–10, 11+). "Launched, no live call yet" counts installs in the universe with zero live calls (e.g. only opened the app, or only ran replays).</dd>
    <dt>≥2 / ≥5 live calls</dt><dd>Share of installs-with-a-live-call that have run at least 2 (repeat callers) or 5 (committed). Denominator is installs with ≥1 live call, not all installs.</dd>
    <dt>calls by length</dt><dd>Distribution of call durations (<code>session_ended.duration_sec</code>) bucketed &lt;5m / 5–15m / 15–30m / 30–60m / 60m+. <strong>All sessions:</strong> <code>session_ended</code> has no source field, so live and replay durations can't be separated — for real users replays are rare, so it tracks live calls closely.</dd>
    <dt>who's running calls</dt><dd>Per-install leaderboard of installs with ≥1 live call, ordered by live-call count. <em>who</em> is the activation email; installs allowlisted manually (before email activation) have no email and fall back to their <code>note</code> (tagged "(note)"), then to a short install-id (hover for the full id); <em>total call time</em> sums all session durations (live + replay); <em>last active</em> is the most recent event of any kind. Capped at the top ${ENGAGEMENT_WHO_DEFAULT}; widen with <code>?who=N</code> (max ${ENGAGEMENT_WHO_MAX}).</dd>
    <dt>excluded internal accounts</dt><dd>Founder/team emails (listed in the banner up top) are resolved to install_ids via the allowlist and filtered from every number on this page, so team dogfooding doesn't inflate retention.</dd>
    <dt>small-N caveat</dt><dd>At this scale one install can swing a cohort double-digit percentage points. Always read the <em>size</em> column before trusting a row; thin cohorts are anecdote, not trend.</dd>
  </dl>
</details>
</body></html>`;
}

interface CustomModeAdminRow {
  id: string;
  label: string;
  install_id: string;
  owner_email: string | null;
  share_token: string | null;
  share_revoked_at: number | null;
  subscribed_to_mode_id: string | null;
  rule_count: number;
  created_at: number;
}

function customModeAdminRows(db: DB): CustomModeAdminRow[] {
  return db
    .prepare<[], CustomModeAdminRow>(
      `SELECT cm.id                              AS id,
              cm.label                           AS label,
              cm.install_id                      AS install_id,
              COALESCE(ia.email, attr.email)     AS owner_email,
              cm.share_token                     AS share_token,
              cm.share_revoked_at                AS share_revoked_at,
              cm.subscribed_to_mode_id           AS subscribed_to_mode_id,
              COALESCE(json_array_length(cm.payload, '$.coach_rules'), 0) AS rule_count,
              cm.created_at                      AS created_at
         FROM custom_modes cm
         LEFT JOIN install_allowlist ia ON ia.install_id = cm.install_id
         LEFT JOIN install_attribution attr ON attr.install_id = cm.install_id
        WHERE cm.deleted_at IS NULL
        ORDER BY cm.created_at DESC`,
    )
    .all();
}

function renderCustomModesPage(rows: CustomModeAdminRow[], host: string): string {
  const ts = (ms: number) => new Date(ms).toISOString().replace('T', ' ').slice(0, 19);
  const owner = (r: CustomModeAdminRow): string =>
    r.owner_email ? escapeHtml(r.owner_email) : `<code>${escapeHtml(r.install_id.slice(0, 8))}</code>`;
  const share = (r: CustomModeAdminRow): string => {
    if (r.share_token && r.share_revoked_at === null) {
      const url = `https://${escapeHtml(host)}/m/${escapeHtml(r.share_token)}`;
      return `<a href="${url}">${url}</a>`;
    }
    if (r.share_revoked_at !== null) return '<span class="muted">revoked</span>';
    return '<span class="muted">not shared</span>';
  };

  const authored = rows.filter((r) => r.subscribed_to_mode_id === null);
  const imported = rows.filter((r) => r.subscribed_to_mode_id !== null);

  const authoredRows = authored
    .map(
      (r) =>
        `<tr><td>${escapeHtml(r.label)}</td><td>${owner(r)}</td><td>${r.rule_count}</td><td>${share(r)}</td><td class="ts">${ts(r.created_at)}</td></tr>`,
    )
    .join('');
  const importedRows = imported
    .map(
      (r) =>
        `<tr><td>${escapeHtml(r.label)}</td><td>${owner(r)}</td><td>${r.rule_count}</td><td><code>${escapeHtml((r.subscribed_to_mode_id ?? '').slice(0, 10))}…</code></td><td class="ts">${ts(r.created_at)}</td></tr>`,
    )
    .join('');

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Custom modes — Nugget admin</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 1100px; }
  h1 { margin: 0 0 4px; }
  h2 { margin: 28px 0 4px; font-size: 14px; text-transform: uppercase; letter-spacing: 0.04em; color: #666; }
  .desc { color: #666; font-size: 13px; margin: 0 0 12px; line-height: 1.5; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; margin-bottom: 12px; }
  th, td { text-align: left; padding: 6px 10px; border-bottom: 1px solid #eee; }
  th { color: #666; font-weight: 500; }
  code { font-family: ui-monospace, Menlo, monospace; font-size: 12px; }
  td.ts { white-space: nowrap; color: #555; font-family: ui-monospace, Menlo, monospace; }
  .muted { color: #aaa; }
  a { color: #2563eb; text-decoration: none; }
  a:hover { text-decoration: underline; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; }
  .topbar a { font-size: 12px; color: #666; }
</style></head>
<body>
${renderAdminTopbar('custom-modes', 'Custom modes')}
<p class="desc">
  User-authored coaching modes stored server-side (Terms §7.1/§8.1). Metadata only — label, owner, rule count, share status —
  not full rule bodies or descriptions, mirroring the §5.3 public-preview boundary. <strong>Authored</strong> = created by that
  install; <strong>Imported</strong> = a subscription to someone else's shared mode (owner = the subscriber; source = the author mode id).
</p>

<h2>Authored modes (${authored.length})</h2>
<table><tr><th>label</th><th>owner</th><th>rules</th><th>share link</th><th>created (UTC)</th></tr>
${authoredRows || '<tr><td colspan="5" class="muted">none</td></tr>'}</table>

<h2>Imported modes — subscriptions (${imported.length})</h2>
<p class="desc">Each row is one user's subscription to a shared mode. To check a user's imports, find rows where <em>owner</em> is their email.</p>
<table><tr><th>label</th><th>subscriber</th><th>rules</th><th>source mode id</th><th>subscribed (UTC)</th></tr>
${importedRows || '<tr><td colspan="5" class="muted">none</td></tr>'}</table>
</body></html>`;
}

function renderLiveVersions(
  rows: ReadonlyArray<{
    install_id: string;
    email: string | null;
    app_version: string | null;
    os: string | null;
    last_seen: number | null;
    note: string | null;
    status: string | null;
  }>,
): string {
  // Aggregate version histogram from rows that have actually been seen.
  const histogram = new Map<string, number>();
  let neverSeen = 0;
  for (const r of rows) {
    if (r.app_version === null) {
      neverSeen += 1;
    } else {
      histogram.set(r.app_version, (histogram.get(r.app_version) ?? 0) + 1);
    }
  }
  const histogramRows = [...histogram.entries()]
    .sort((a, b) => (a[0] < b[0] ? 1 : -1))
    .map(
      ([v, n]) =>
        `<tr><td><code>${escapeHtml(v)}</code></td><td>${n}</td></tr>`,
    )
    .join('');

  const installRows = rows
    .map((r) => {
      const ago = r.last_seen
        ? new Date(r.last_seen).toISOString().replace('T', ' ').slice(0, 19) + ' UTC'
        : '<span style="color:#999">never seen</span>';
      const version = r.app_version
        ? `<code>${escapeHtml(r.app_version)}</code>`
        : '<span style="color:#999">—</span>';
      const os = r.os ? escapeHtml(r.os) : '<span style="color:#999">—</span>';
      const noteCell = r.note ? escapeHtml(r.note) : '<span style="color:#999">—</span>';
      const statusBadge =
        r.status === 'active' ? '<span style="color:#0a7c2f">active</span>'
        : r.status === 'revoked' ? '<span style="color:#b00">revoked</span>'
        : `<span style="color:#999">${escapeHtml(r.status ?? '?')}</span>`;
      const user = r.email
        ? escapeHtml(r.email)
        : `<code>${escapeHtml(r.install_id.slice(0, 8))}…</code>`;
      return `<tr>
        <td>${user}</td>
        <td>${noteCell}</td>
        <td>${statusBadge}</td>
        <td>${version}</td>
        <td>${os}</td>
        <td>${ago}</td>
      </tr>`;
    })
    .join('');

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Discovery — live versions</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 1100px; }
  h1 { margin: 0 0 4px; }
  .desc { color: #666; font-size: 13px; margin-bottom: 18px; line-height: 1.5; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; margin-bottom: 24px; }
  th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid #eee; }
  th { color: #666; font-weight: 500; }
  h2 { font-size: 14px; font-weight: 600; margin: 24px 0 8px; color: #333; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 8px; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
  .topbar strong { font-size: 12px; font-weight: 600; }
  code { font-size: 12px; }
</style></head>
<body>
${renderAdminTopbar('versions-live', 'Live desktop versions')}
<p class="desc">
  Per-install last-seen version, sourced from <code>telemetry_events</code>
  (latest event per install wins). Installs in the allowlist that haven't
  sent any telemetry are listed at the bottom as "never seen" — usually
  newly-invited testers who haven't launched yet, or installs that
  disabled <code>share_anonymized_metrics</code>. Telemetry only fires
  from official release builds, so local dev runs don't appear here.
</p>

<h2>Version distribution</h2>
<table>
  <tr><th>version</th><th>installs</th></tr>
  ${histogramRows || '<tr><td colspan="2"><em>no telemetry yet</em></td></tr>'}
  ${neverSeen > 0 ? `<tr><td><em>never seen</em></td><td>${neverSeen}</td></tr>` : ''}
</table>

<h2>Per-install detail</h2>
<table>
  <tr>
    <th>user</th>
    <th>note</th>
    <th>status</th>
    <th>version</th>
    <th>os</th>
    <th>last seen</th>
  </tr>
  ${installRows || '<tr><td colspan="6"><em>no installs yet</em></td></tr>'}
</table>
</body></html>`;
}

function renderVersionForm(
  current: { value: string; updatedAt: number },
  flash: string | null,
): string {
  const flashLine =
    flash === 'saved' ? '<p class="ok">Saved.</p>'
    : flash === 'invalid' ? '<p class="err">Value must be semver, e.g. 0.2.0 or 0.2.0-beta.1.</p>'
    : '';
  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Discovery — minimum version</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 700px; }
  h1 { margin: 0 0 4px; }
  .desc { color: #666; font-size: 13px; margin-bottom: 18px; line-height: 1.5; }
  input, button { font: inherit; padding: 6px 10px; }
  .form { padding: 14px 16px; background: #fafafa; border: 1px solid #eee; border-radius: 8px; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 8px; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
  .topbar strong { font-size: 12px; font-weight: 600; }
  .ok { color: #0a7c2f; font-size: 13px; }
  .err { color: #b00; font-size: 13px; }
  .meta { color: #888; font-size: 12px; margin-top: 8px; }
</style></head>
<body>
${renderAdminTopbar('version', 'Minimum desktop version')}
<p class="desc">
  The lowest desktop version the proxy will serve. Builds below this
  floor get <code>426 Upgrade Required</code> on every <code>/v1/proxy/*</code>
  call and the desktop pops the Update modal. Bumping this is the
  emergency kill-switch for a leaked or misbehaving build — use
  <em>after</em> the new release is in R2 and the updater manifest is
  pointing at it, otherwise users get stuck on "please update" with
  nothing to update to.
</p>
${flashLine}
<form class="form" method="POST" action="/admin/version-ui">
  <strong>Current floor:</strong> <code>${escapeHtml(current.value)}</code>
  <span class="meta">last set ${new Date(current.updatedAt || 0).toISOString()}</span>
  <br /><br />
  <input name="value" placeholder="0.2.0" value="${escapeHtml(current.value)}" required />
  <button type="submit">Save</button>
</form>
</body></html>`;
}

function renderModelsForm(
  current: ReturnType<SurfaceModelService['list']>,
): string {
  const proxyProviders = ALLOWED_PROVIDERS.filter((p) => p !== 'deepgram');
  const byKey = new Map(current.map((a) => [a.surface, a]));
  const rows = ALLOWED_SURFACES.map((surface) => {
    const a = byKey.get(surface);
    const provider = a?.provider ?? '';
    const model = a?.model ?? '';
    const providerOptions = proxyProviders
      .map(
        (p) =>
          `<option value="${escapeHtml(p)}"${p === provider ? ' selected' : ''}>${escapeHtml(p)}</option>`,
      )
      .join('');
    return `<tr>
      <td><code>${escapeHtml(surface)}</code></td>
      <td><select name="${escapeHtml(surface)}__provider">${providerOptions}</select></td>
      <td><input name="${escapeHtml(surface)}__model" value="${escapeHtml(model)}" size="32" /></td>
      <td>${a ? new Date(a.updatedAt).toISOString() : '—'}</td>
    </tr>`;
  }).join('');

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Nugget — model assignments</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 900px; }
  h1 { margin: 0 0 4px; }
  .desc { color: #666; font-size: 13px; margin-bottom: 18px; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; }
  th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid #eee; }
  th { color: #666; font-weight: 500; }
  select, input { font: inherit; padding: 4px 6px; }
  button { margin-top: 16px; padding: 8px 14px; background: #111; color: white; border: 0; border-radius: 6px; font: inherit; cursor: pointer; }
  button:hover { background: #333; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 8px; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
  .topbar strong { font-size: 12px; font-weight: 600; }
  .saved { color: #0a7c2f; font-size: 12px; margin-top: 6px; }
</style></head>
<body>
${renderAdminTopbar('models', 'Model assignments')}
<p class="desc">
  Each surface picks a (provider, model) pair. The desktop reads this at
  session start and routes every LLM call through the backend proxy —
  desktop never sees provider keys. Surface meanings:
  <strong>live</strong> = 12s coach loop;
  <strong>guidance</strong> = 15s side-panel cards;
  <strong>audit</strong> = post-call methodology audit;
  <strong>ask</strong> = user-driven session Q&amp;A.
  Plan suggestions and follow-up email drafts piggyback on <code>live</code>.
</p>
<form method="POST" action="/admin/models-ui">
<table>
  <tr><th>surface</th><th>provider</th><th>model</th><th>last updated</th></tr>
  ${rows}
</table>
<button type="submit">Save</button>
</form>
</body></html>`;
}

function renderKeysForm(
  current: ReturnType<ProviderKeyService['list']>,
  saved: boolean,
): string {
  const byKey = new Map(current.map((k) => [k.provider, k]));
  const rows = ALLOWED_PROVIDERS.map((provider) => {
    const k = byKey.get(provider);
    const status = k
      ? `<span style="color:#0a7c2f">set</span> · created ${new Date(k.createdAt).toISOString().slice(0, 10)}${
          k.rotatedAt ? ` · rotated ${new Date(k.rotatedAt).toISOString().slice(0, 10)}` : ''
        }${k.lastUsedAt ? ` · last used ${new Date(k.lastUsedAt).toISOString().slice(0, 10)}` : ' · never used'}`
      : `<span style="color:#a00">not set</span>`;
    const deleteForm = k
      ? `<form method="POST" action="/admin/keys-ui/${escapeHtml(provider)}/delete" style="display:inline" onsubmit="return confirm('Delete the ${provider} key?')"><button type="submit" class="del">Delete</button></form>`
      : '';
    return `<tr>
      <td><code>${escapeHtml(provider)}</code></td>
      <td>${status}</td>
      <td><input name="${escapeHtml(provider)}__value" type="password" autocomplete="new-password" size="40" placeholder="paste new key (leave blank to keep)" /></td>
      <td>${deleteForm}</td>
    </tr>`;
  }).join('');

  return `<!doctype html>
<html><head><meta charset="utf-8"><title>Nugget — provider keys</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 980px; }
  h1 { margin: 0 0 4px; }
  .desc { color: #666; font-size: 13px; margin-bottom: 18px; }
  table { border-collapse: collapse; width: 100%; font-size: 13px; }
  th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid #eee; vertical-align: middle; }
  th { color: #666; font-weight: 500; }
  input { font: inherit; padding: 4px 6px; }
  button { padding: 8px 14px; background: #111; color: white; border: 0; border-radius: 6px; font: inherit; cursor: pointer; }
  button:hover { background: #333; }
  button.del { background: #b00020; padding: 4px 10px; font-size: 12px; }
  button.del:hover { background: #8a0019; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 8px; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
  .topbar strong { font-size: 12px; font-weight: 600; }
  .saved { color: #0a7c2f; font-size: 12px; margin: 8px 0 0; }
  .save-row { margin-top: 16px; }
</style></head>
<body>
${renderAdminTopbar('keys', 'Provider keys')}
<p class="desc">
  Server-held LLM and transcription keys, encrypted with AES-GCM and revealed only in-process by the proxy.
  Pasting a new value rotates the key (old ciphertext is overwritten). Leaving a field blank keeps the existing key untouched.
  Deletes are permanent — there is no soft-delete.
</p>
${saved ? '<p class="saved">Saved.</p>' : ''}
<form method="POST" action="/admin/keys-ui">
<table>
  <tr><th>provider</th><th>status</th><th>set / rotate</th><th>danger</th></tr>
  ${rows}
</table>
<div class="save-row"><button type="submit">Save changes</button></div>
</form>
</body></html>`;
}

function renderBackendErrorsPage(
  rows: ReturnType<BackendErrorService['recent']>,
  counts: { lastHour: number; last24h: number; last7d: number },
  limit: number,
  emails: Map<string, string>,
): string {
  const ts = (ms: number) => new Date(ms).toISOString().replace('T', ' ').slice(0, 19);
  const rowHtml = rows
    .map((r) => {
      const stack = r.errStack ? `<details><summary>stack</summary><pre>${escapeHtml(r.errStack)}</pre></details>` : '';
      const email = r.installId ? emails.get(r.installId) : undefined;
      const user = email
        ? escapeHtml(email)
        : r.installId
          ? `<code>${escapeHtml(r.installId.slice(0, 8))}</code>`
          : '<span class="muted">—</span>';
      return `
      <tr>
        <td class="ts">${ts(r.serverTs)}</td>
        <td><code>${escapeHtml(r.method)}</code></td>
        <td><code>${escapeHtml(r.path)}</code></td>
        <td>${r.status}</td>
        <td><code>${escapeHtml(r.errClass)}</code></td>
        <td class="msg">${escapeHtml(r.errMessage)}${stack}</td>
        <td>${user}</td>
      </tr>`;
    })
    .join('');

  return `<!doctype html>
<html><head><meta charset="utf-8" />
<title>Backend errors — Nugget admin</title>
<style>
  body { font-family: -apple-system, ui-sans-serif, system-ui; margin: 24px; color: #111; max-width: 1300px; }
  h1 { margin: 0 0 4px; }
  .desc { color: #666; font-size: 13px; margin-bottom: 18px; }
  .totals { display: flex; gap: 16px; margin: 12px 0 24px; }
  .totals div { background: #fafafa; border: 1px solid #eee; border-radius: 8px; padding: 12px 16px; min-width: 120px; }
  .totals span { display: block; font-size: 11px; color: #666; text-transform: uppercase; }
  .totals strong { font-size: 22px; }
  table { border-collapse: collapse; width: 100%; font-size: 12px; }
  th, td { text-align: left; padding: 6px 10px; border-bottom: 1px solid #eee; vertical-align: top; }
  th { color: #666; font-weight: 500; }
  td.ts { white-space: nowrap; color: #555; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  td.msg { max-width: 600px; word-break: break-word; }
  td.msg pre { font-size: 11px; background: #fafafa; border: 1px solid #eee; border-radius: 4px; padding: 8px; white-space: pre-wrap; word-break: break-word; max-height: 240px; overflow: auto; margin: 6px 0 0; }
  .muted { color: #aaa; }
  details summary { cursor: pointer; font-size: 11px; color: #666; }
  details[open] summary { color: #111; }
  .topbar { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 8px; }
  .topbar a { font-size: 12px; color: #666; text-decoration: none; }
  .topbar a:hover { color: #111; text-decoration: underline; }
  .topbar strong { font-size: 12px; font-weight: 600; }
  .pageinfo { color: #888; font-size: 12px; margin-top: 12px; }
</style></head>
<body>
${renderAdminTopbar('errors', 'Backend errors')}
<p class="desc">
  Unhandled exceptions caught by Hono's <code>app.onError</code> middleware, persisted to SQLite so they survive Fly's stdout log rotation.
  Newest first. Bounded at the most recent 10,000 rows; older entries get trimmed on insert.
  Stack traces are capped at 4,000 characters; messages at 500. Request bodies are never recorded.
</p>
<div class="totals">
  <div><span>last hour</span><strong>${counts.lastHour.toLocaleString()}</strong></div>
  <div><span>last 24h</span><strong>${counts.last24h.toLocaleString()}</strong></div>
  <div><span>last 7d</span><strong>${counts.last7d.toLocaleString()}</strong></div>
</div>
<table>
  <tr><th>when (UTC)</th><th>method</th><th>path</th><th>status</th><th>class</th><th>message</th><th>user</th></tr>
  ${rowHtml || '<tr><td colspan="7" class="muted">no errors recorded yet</td></tr>'}
</table>
<p class="pageinfo">Showing the ${rows.length} most recent of up to ${limit}. <a href="/admin/errors-ui?limit=500">load 500</a> · <a href="/admin/errors.json">JSON</a></p>
</body></html>`;
}

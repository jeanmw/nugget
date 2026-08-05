import { describe, it, expect } from 'vitest';
import { randomBytes, randomUUID } from 'node:crypto';
import { Hono } from 'hono';
import { openDb } from '../db/index.js';
import { runMigrations } from '../db/migrate.js';
import { createLogger } from '../logger.js';
import {
  createGoogleTokenService,
  type GoogleTokenService,
} from '../services/google_token.service.js';
import * as google from '../lib/google_oauth.js';
import {
  createGoogleCallbackRoute,
  createGoogleIntegrationRoutes,
  type GoogleIntegrationConfig,
} from '../routes/integrations_google.js';
import type { InstallAuthVariables } from '../lib/install_auth.js';

const KEY = Buffer.from(randomBytes(32));
const SECRET = randomBytes(48).toString('base64');
const TEST_INSTALL = randomUUID();

const cfg: GoogleIntegrationConfig = {
  clientId: 'test-client-id',
  clientSecret: 'test-client-secret',
  redirectUrl: 'https://api.example.com/v1/integrations/google/callback',
  stateSecret: SECRET,
};

const log = createLogger('test');

function memService(): GoogleTokenService {
  const db = openDb({ url: ':memory:' });
  runMigrations(db);
  return createGoogleTokenService({ db, masterKey: KEY });
}

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'content-type': 'application/json' },
  });
}

function idTokenFor(email: string): string {
  const payload = Buffer.from(JSON.stringify({ email })).toString('base64url');
  return `header.${payload}.sig`;
}

// ── Token service ──────────────────────────────────────────────────

describe('GoogleTokenService', () => {
  it('store → reveal round trip, with connection metadata', () => {
    const svc = memService();
    const id = randomUUID();
    expect(svc.reveal(id)).toBeNull();
    expect(svc.connection(id)).toEqual({ connected: false, email: null, scope: null });

    svc.store(id, 'refresh-abc', { scope: 'calendar', email: 'x@y.com' });
    expect(svc.reveal(id)).toBe('refresh-abc');
    expect(svc.connection(id)).toEqual({ connected: true, email: 'x@y.com', scope: 'calendar' });
  });

  it('preserves email/scope on a refresh-style re-store with no meta', () => {
    const svc = memService();
    const id = randomUUID();
    svc.store(id, 'r1', { email: 'a@b.com', scope: 's' });
    svc.store(id, 'r2');
    expect(svc.reveal(id)).toBe('r2');
    expect(svc.connection(id).email).toBe('a@b.com');
  });

  it('remove, listInstallIds, removeAll', () => {
    const svc = memService();
    const a = randomUUID();
    const b = randomUUID();
    svc.store(a, 'ra');
    svc.store(b, 'rb');
    expect(svc.listInstallIds().sort()).toEqual([a, b].sort());
    expect(svc.remove(a)).toBe(true);
    expect(svc.reveal(a)).toBeNull();
    expect(svc.removeAll()).toBe(1);
    expect(svc.listInstallIds()).toEqual([]);
  });

  it('rejects an empty token', () => {
    const svc = memService();
    expect(() => svc.store(randomUUID(), '   ')).toThrow();
  });
});

// ── OAuth helper ───────────────────────────────────────────────────

describe('google_oauth helpers', () => {
  it('signState / verifyState round trip, rejects tamper + wrong secret', async () => {
    const s = await google.signState({ secret: SECRET, installId: 'inst-1', ttlSeconds: 60 });
    expect(await google.verifyState({ secret: SECRET, token: s })).toBe('inst-1');
    expect(await google.verifyState({ secret: SECRET, token: `${s}x` })).toBeNull();
    expect(
      await google.verifyState({ secret: randomBytes(48).toString('base64'), token: s }),
    ).toBeNull();
  });

  it('buildAuthUrl carries the required consent params', () => {
    const url = new URL(
      google.buildAuthUrl({ clientId: 'cid', redirectUrl: 'https://r/cb', state: 'st' }),
    );
    expect(url.searchParams.get('client_id')).toBe('cid');
    expect(url.searchParams.get('redirect_uri')).toBe('https://r/cb');
    expect(url.searchParams.get('access_type')).toBe('offline');
    expect(url.searchParams.get('prompt')).toBe('consent');
    expect(url.searchParams.get('state')).toBe('st');
    expect(url.searchParams.get('scope')).toContain('calendar.events.readonly');
  });

  it('decodeIdTokenEmail extracts the claim and tolerates garbage', () => {
    expect(google.decodeIdTokenEmail(idTokenFor('z@z.com'))).toBe('z@z.com');
    expect(google.decodeIdTokenEmail(null)).toBeNull();
    expect(google.decodeIdTokenEmail('garbage')).toBeNull();
  });

  it('exchangeCode parses the token response', async () => {
    const fetchImpl: typeof fetch = async () =>
      jsonResponse(200, {
        access_token: 'at',
        refresh_token: 'rt',
        id_token: 'it',
        scope: 'sc',
        expires_in: 3600,
      });
    const tok = await google.exchangeCode(
      { clientId: 'c', clientSecret: 's', redirectUrl: 'r', code: 'code' },
      fetchImpl,
    );
    expect(tok.refresh_token).toBe('rt');
    expect(tok.access_token).toBe('at');
  });

  it('refreshAccessToken surfaces invalid_grant on a revoked token', async () => {
    const fetchImpl: typeof fetch = async () => jsonResponse(400, { error: 'invalid_grant' });
    await expect(
      google.refreshAccessToken({ clientId: 'c', clientSecret: 's', refreshToken: 'r' }, fetchImpl),
    ).rejects.toMatchObject({ kind: 'invalid_grant' });
  });

  it('fetchUpcomingEvents filters all-day, declined, and cancelled', async () => {
    const now = Date.now();
    const iso = (ms: number): string => new Date(ms).toISOString();
    const items = [
      {
        id: 'ok',
        summary: 'Real call',
        start: { dateTime: iso(now + 120_000) },
        end: { dateTime: iso(now + 1_800_000) },
        hangoutLink: 'https://meet.google.com/abc',
        attendees: [
          { self: true, email: 'me@founder.co', responseStatus: 'accepted' },
          { email: 'Jane@Acme.com', responseStatus: 'accepted' },
          { resource: true, email: 'room-4@resource.calendar.google.com' },
        ],
      },
      { id: 'allday', summary: 'Holiday', start: { date: '2026-07-03' }, end: { date: '2026-07-04' } },
      {
        id: 'declined',
        summary: 'Nope',
        start: { dateTime: iso(now + 300_000) },
        end: { dateTime: iso(now + 600_000) },
        attendees: [{ self: true, responseStatus: 'declined' }],
      },
      {
        id: 'cancelled',
        summary: 'Gone',
        status: 'cancelled',
        start: { dateTime: iso(now + 300_000) },
        end: { dateTime: iso(now + 600_000) },
      },
    ];
    const fetchImpl: typeof fetch = async () => jsonResponse(200, { items });
    const events = await google.fetchUpcomingEvents(
      { accessToken: 'at', timeMin: iso(now), timeMax: iso(now + 3_600_000) },
      fetchImpl,
    );
    expect(events.map((e) => e.id)).toEqual(['ok']);
    expect(events[0]?.join_url).toBe('https://meet.google.com/abc');
    expect(events[0]?.title).toBe('Real call');
    // Self and room/resource entries are excluded; emails normalize to lowercase.
    expect(events[0]?.attendee_emails).toEqual(['jane@acme.com']);
  });
});

// ── Install-authed routes ──────────────────────────────────────────

function authedApp(tokens: GoogleTokenService, fetchImpl: typeof fetch): Hono {
  const app = new Hono<{ Variables: InstallAuthVariables }>();
  app.use('*', async (c, next) => {
    c.set('installId', TEST_INSTALL);
    await next();
  });
  app.route('/', createGoogleIntegrationRoutes({ tokens, config: cfg, log, fetchImpl }));
  return app;
}

describe('google integration routes', () => {
  it('POST /start returns an auth_url whose state binds this install', async () => {
    const app = authedApp(memService(), async () => jsonResponse(200, {}));
    const res = await app.request('/start', { method: 'POST' });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { auth_url: string };
    const state = new URL(body.auth_url).searchParams.get('state');
    expect(await google.verifyState({ secret: SECRET, token: state ?? '' })).toBe(TEST_INSTALL);
  });

  it('GET /status reflects connection state', async () => {
    const tokens = memService();
    const app = authedApp(tokens, async () => jsonResponse(200, {}));
    let res = await app.request('/status');
    expect(await res.json()).toEqual({ connected: false, email: null });
    tokens.store(TEST_INSTALL, 'r', { email: 'me@x.com', scope: 's' });
    res = await app.request('/status');
    expect(await res.json()).toEqual({ connected: true, email: 'me@x.com' });
  });

  it('GET /events refreshes then returns filtered events', async () => {
    const tokens = memService();
    tokens.store(TEST_INSTALL, 'refresh-token');
    const now = Date.now();
    const fetchImpl: typeof fetch = async (input) => {
      const url = String(input);
      if (url.includes('oauth2.googleapis.com/token')) return jsonResponse(200, { access_token: 'at' });
      if (url.includes('calendar/v3')) {
        return jsonResponse(200, {
          items: [
            {
              id: 'e1',
              summary: 'Call',
              start: { dateTime: new Date(now + 60_000).toISOString() },
              end: { dateTime: new Date(now + 660_000).toISOString() },
            },
          ],
        });
      }
      return jsonResponse(200, {});
    };
    const app = authedApp(tokens, fetchImpl);
    const res = await app.request('/events?window_minutes=15');
    const body = (await res.json()) as { connected: boolean; events: Array<{ id: string }> };
    expect(body.connected).toBe(true);
    expect(body.events.map((e) => e.id)).toEqual(['e1']);
  });

  it('GET /events disconnects when the token is revoked upstream', async () => {
    const tokens = memService();
    tokens.store(TEST_INSTALL, 'refresh-token');
    const fetchImpl: typeof fetch = async () => jsonResponse(400, { error: 'invalid_grant' });
    const app = authedApp(tokens, fetchImpl);
    const res = await app.request('/events');
    expect(await res.json()).toEqual({ connected: false, events: [] });
    expect(tokens.reveal(TEST_INSTALL)).toBeNull();
  });

  it('POST /disconnect revokes at Google and removes the row', async () => {
    const tokens = memService();
    tokens.store(TEST_INSTALL, 'refresh-token');
    let revoked = false;
    const fetchImpl: typeof fetch = async (input) => {
      if (String(input).includes('/revoke')) {
        revoked = true;
        return new Response('', { status: 200 });
      }
      return jsonResponse(200, {});
    };
    const app = authedApp(tokens, fetchImpl);
    const res = await app.request('/disconnect', { method: 'POST' });
    expect(await res.json()).toEqual({ ok: true });
    expect(revoked).toBe(true);
    expect(tokens.reveal(TEST_INSTALL)).toBeNull();
  });
});

// ── Unauthenticated OAuth callback ─────────────────────────────────

describe('google callback route', () => {
  function callbackApp(tokens: GoogleTokenService, fetchImpl: typeof fetch): Hono {
    const app = new Hono();
    app.route('/', createGoogleCallbackRoute({ tokens, config: cfg, log, fetchImpl }));
    return app;
  }

  it('exchanges the code, stores the token, records the email', async () => {
    const tokens = memService();
    const state = await google.signState({ secret: SECRET, installId: TEST_INSTALL, ttlSeconds: 600 });
    const fetchImpl: typeof fetch = async () =>
      jsonResponse(200, {
        access_token: 'at',
        refresh_token: 'rt',
        id_token: idTokenFor('cb@x.com'),
        scope: 'sc',
      });
    const app = callbackApp(tokens, fetchImpl);
    const res = await app.request(
      `/v1/integrations/google/callback?code=abc&state=${encodeURIComponent(state)}`,
    );
    expect(res.status).toBe(200);
    expect(tokens.reveal(TEST_INSTALL)).toBe('rt');
    expect(tokens.connection(TEST_INSTALL).email).toBe('cb@x.com');
  });

  it('rejects a bad state without storing anything', async () => {
    const tokens = memService();
    const app = callbackApp(tokens, async () => jsonResponse(200, {}));
    const res = await app.request('/v1/integrations/google/callback?code=abc&state=garbage');
    expect(res.status).toBe(400);
    expect(tokens.listInstallIds()).toEqual([]);
  });
});

import { Hono } from 'hono';
import type { Logger } from '../logger.js';
import type { InstallAuthVariables } from '../lib/install_auth.js';
import type { GoogleTokenService } from '../services/google_token.service.js';
import * as google from '../lib/google_oauth.js';
import { GoogleOAuthError } from '../lib/google_oauth.js';

// Google Calendar OAuth routes. Two pieces mounted separately in app.ts:
//   1. createGoogleCallbackRoute — the UNAUTHENTICATED redirect target
//      Google hits after consent (no X-Install-Id / bearer). Mount BEFORE
//      the install-auth group, like the share-token preview route.
//   2. createGoogleIntegrationRoutes — install-authed start/status/events/
//      disconnect, added to the existing installAuthed group.
// Both are only mounted when the integration is fully configured; config
// validation guarantees client id + secret + token key are all-or-none.

export interface GoogleIntegrationConfig {
  clientId: string;
  clientSecret: string;
  redirectUrl: string;
  /// SESSION_SECRET — signs the short-lived `state` binding install_id.
  stateSecret: string;
}

export interface GoogleIntegrationRouteDeps {
  tokens: GoogleTokenService;
  config: GoogleIntegrationConfig;
  log: Logger;
  /// Injectable for tests. Production uses globalThis.fetch.
  fetchImpl?: typeof fetch;
}

const STATE_TTL_SECONDS = 600;
const DEFAULT_WINDOW_MINUTES = 15;
// Up to 7 days so the desktop "Upcoming" list can show the week ahead; the
// poller still requests a short window for reminders.
const MAX_WINDOW_MINUTES = 7 * 24 * 60;

function resultPage(title: string, body: string): string {
  return `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${title}</title><style>body{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;background:#0b0b0f;color:#e7e7ea;display:flex;min-height:100vh;align-items:center;justify-content:center;margin:0}.card{max-width:420px;padding:2rem;text-align:center}h1{font-size:1.25rem;margin:0 0 .5rem}p{color:#a1a1aa;line-height:1.5}</style></head><body><div class="card"><h1>${title}</h1><p>${body}</p></div></body></html>`;
}

function clampWindowMinutes(raw: string | undefined): number {
  const n = raw ? Number.parseInt(raw, 10) : Number.NaN;
  if (Number.isNaN(n)) return DEFAULT_WINDOW_MINUTES;
  return Math.max(1, Math.min(MAX_WINDOW_MINUTES, n));
}

export function createGoogleCallbackRoute(deps: GoogleIntegrationRouteDeps): Hono {
  const { tokens, config, log } = deps;
  const fetchImpl = deps.fetchImpl ?? globalThis.fetch;
  const app = new Hono();

  app.get('/v1/integrations/google/callback', async (c) => {
    if (c.req.query('error')) {
      return c.html(
        resultPage('Connection cancelled', 'You can close this tab and return to Nugget.'),
        200,
      );
    }
    const code = c.req.query('code');
    const state = c.req.query('state');
    if (!code || !state) {
      return c.html(
        resultPage(
          'Something went wrong',
          'Missing authorization code. Please try connecting again from Nugget.',
        ),
        400,
      );
    }
    const installId = await google.verifyState({ secret: config.stateSecret, token: state });
    if (!installId) {
      return c.html(
        resultPage(
          'Link expired',
          'This sign-in link expired. Please try connecting again from Nugget.',
        ),
        400,
      );
    }
    try {
      const tok = await google.exchangeCode(
        {
          clientId: config.clientId,
          clientSecret: config.clientSecret,
          redirectUrl: config.redirectUrl,
          code,
        },
        fetchImpl,
      );
      if (!tok.refresh_token) {
        log.warn({ installId }, 'google exchange returned no refresh_token');
        return c.html(
          resultPage(
            'Almost there',
            "Google didn't return a refresh token. Remove Nugget from your Google account's connected apps, then connect again.",
          ),
          400,
        );
      }
      const email = google.decodeIdTokenEmail(tok.id_token);
      tokens.store(installId, tok.refresh_token, { scope: tok.scope, email });
      log.info({ installId }, 'google calendar connected');
      return c.html(
        resultPage(
          '✓ Connected',
          'Google Calendar is connected. You can close this tab and return to Nugget.',
        ),
        200,
      );
    } catch (e) {
      log.error({ installId, err: String(e) }, 'google code exchange failed');
      return c.html(
        resultPage(
          'Something went wrong',
          "We couldn't complete the connection. Please try again from Nugget.",
        ),
        502,
      );
    }
  });

  return app;
}

export function createGoogleIntegrationRoutes(
  deps: GoogleIntegrationRouteDeps,
): Hono<{ Variables: InstallAuthVariables }> {
  const { tokens, config, log } = deps;
  const fetchImpl = deps.fetchImpl ?? globalThis.fetch;
  const app = new Hono<{ Variables: InstallAuthVariables }>();

  app.post('/start', async (c) => {
    const installId = c.get('installId');
    const state = await google.signState({
      secret: config.stateSecret,
      installId,
      ttlSeconds: STATE_TTL_SECONDS,
    });
    const authUrl = google.buildAuthUrl({
      clientId: config.clientId,
      redirectUrl: config.redirectUrl,
      state,
    });
    return c.json({ auth_url: authUrl });
  });

  app.get('/status', (c) => {
    const conn = tokens.connection(c.get('installId'));
    return c.json({ connected: conn.connected, email: conn.email });
  });

  app.get('/events', async (c) => {
    const installId = c.get('installId');
    const refresh = tokens.reveal(installId);
    if (!refresh) return c.json({ connected: false, events: [] });
    const windowMinutes = clampWindowMinutes(c.req.query('window_minutes'));
    try {
      const { access_token } = await google.refreshAccessToken(
        { clientId: config.clientId, clientSecret: config.clientSecret, refreshToken: refresh },
        fetchImpl,
      );
      const now = Date.now();
      const events = await google.fetchUpcomingEvents(
        {
          accessToken: access_token,
          timeMin: new Date(now).toISOString(),
          timeMax: new Date(now + windowMinutes * 60_000).toISOString(),
        },
        fetchImpl,
      );
      return c.json({ connected: true, events });
    } catch (e) {
      if (e instanceof GoogleOAuthError && e.kind === 'invalid_grant') {
        // Token revoked/expired upstream — drop it so the desktop reflects
        // "disconnected" and the user can reconnect.
        tokens.remove(installId);
        log.warn({ installId }, 'google token invalid_grant — marking disconnected');
        return c.json({ connected: false, events: [] });
      }
      log.error({ installId, err: String(e) }, 'google events fetch failed');
      return c.json({ error: 'calendar_fetch_failed' }, 502);
    }
  });

  app.post('/disconnect', async (c) => {
    const installId = c.get('installId');
    const refresh = tokens.reveal(installId);
    if (refresh) {
      // Best-effort revoke at Google; never throws, and we delete the row
      // regardless so the user can always disconnect locally.
      await google.revokeToken(refresh, fetchImpl);
    }
    tokens.remove(installId);
    log.info({ installId }, 'google calendar disconnected');
    return c.json({ ok: true });
  });

  return app;
}

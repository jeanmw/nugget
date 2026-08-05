// Stateless Google OAuth + Calendar helpers for the desktop calendar
// integration. No DB, no secrets of its own — callers pass client
// credentials + an injectable `fetchImpl` (test seam, mirrors modes.ts).
//
// Scopes: calendar.events.readonly is the sensitive one (drives OAuth
// verification); openid+email are basic scopes we add only to display which
// Google account is connected. We store the refresh token; access tokens are
// minted on demand and never persisted. Calendar event bodies are mapped to a
// minimal shape and never stored.

import { SignJWT, jwtVerify } from 'jose';

const AUTH_ENDPOINT = 'https://accounts.google.com/o/oauth2/v2/auth';
const TOKEN_ENDPOINT = 'https://oauth2.googleapis.com/token';
const REVOKE_ENDPOINT = 'https://oauth2.googleapis.com/revoke';
const CALENDAR_EVENTS_ENDPOINT =
  'https://www.googleapis.com/calendar/v3/calendars/primary/events';

export const CALENDAR_SCOPE =
  'https://www.googleapis.com/auth/calendar.events.readonly';
const SCOPES = ['openid', 'email', CALENDAR_SCOPE];

const STATE_ISSUER = 'nugget-gcal';
const STATE_AUDIENCE = 'nugget-gcal-state';

export class GoogleOAuthError extends Error {
  constructor(
    public kind: 'invalid_grant' | 'http' | 'parse',
    message: string,
    public status?: number,
  ) {
    super(message);
    this.name = 'GoogleOAuthError';
  }
}

export interface CalendarEvent {
  id: string;
  title: string;
  start_ts: number; // epoch ms
  end_ts: number; // epoch ms
  join_url: string | null;
  /** Human attendee emails (self and room/resource entries excluded). Proxied
   *  through like the rest of the event — never stored server-side. The
   *  desktop uses these to key cross-call context by counterpart domain. */
  attendee_emails: string[];
}

// ── Signed `state` (CSRF binding to install_id, no server-side table) ──

export async function signState(args: {
  secret: string;
  installId: string;
  ttlSeconds: number;
}): Promise<string> {
  return new SignJWT({})
    .setProtectedHeader({ alg: 'HS256' })
    .setSubject(args.installId)
    .setIssuer(STATE_ISSUER)
    .setAudience(STATE_AUDIENCE)
    .setIssuedAt()
    .setExpirationTime(Math.floor(Date.now() / 1000) + args.ttlSeconds)
    .sign(new TextEncoder().encode(args.secret));
}

export async function verifyState(args: {
  secret: string;
  token: string;
}): Promise<string | null> {
  try {
    const { payload } = await jwtVerify(
      args.token,
      new TextEncoder().encode(args.secret),
      { issuer: STATE_ISSUER, audience: STATE_AUDIENCE },
    );
    return typeof payload.sub === 'string' ? payload.sub : null;
  } catch {
    return null;
  }
}

// ── Consent URL ──

export function buildAuthUrl(args: {
  clientId: string;
  redirectUrl: string;
  state: string;
}): string {
  const params = new URLSearchParams({
    client_id: args.clientId,
    redirect_uri: args.redirectUrl,
    response_type: 'code',
    scope: SCOPES.join(' '),
    access_type: 'offline',
    // Force the consent screen so Google re-issues a refresh token even if
    // the user granted before (otherwise a re-connect yields no refresh
    // token and the connection can't be refreshed).
    prompt: 'consent',
    include_granted_scopes: 'true',
    state: args.state,
  });
  return `${AUTH_ENDPOINT}?${params.toString()}`;
}

// ── Token exchange / refresh / revoke ──

export interface TokenResponse {
  access_token: string;
  refresh_token: string | null;
  expires_in: number | null;
  scope: string | null;
  id_token: string | null;
}

async function postToken(
  body: URLSearchParams,
  fetchImpl: typeof fetch,
): Promise<Record<string, unknown>> {
  let res: Response;
  try {
    res = await fetchImpl(TOKEN_ENDPOINT, {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: body.toString(),
    });
  } catch (e) {
    throw new GoogleOAuthError('http', `token endpoint unreachable: ${String(e)}`);
  }
  const json = (await res.json().catch(() => null)) as Record<string, unknown> | null;
  if (!res.ok) {
    const err = json && typeof json.error === 'string' ? json.error : `http_${res.status}`;
    if (err === 'invalid_grant') {
      throw new GoogleOAuthError('invalid_grant', 'refresh token revoked or expired', res.status);
    }
    throw new GoogleOAuthError('http', `token endpoint error: ${err}`, res.status);
  }
  if (!json) throw new GoogleOAuthError('parse', 'token endpoint returned non-JSON');
  return json;
}

export async function exchangeCode(
  args: { clientId: string; clientSecret: string; redirectUrl: string; code: string },
  fetchImpl: typeof fetch = globalThis.fetch,
): Promise<TokenResponse> {
  const json = await postToken(
    new URLSearchParams({
      grant_type: 'authorization_code',
      code: args.code,
      client_id: args.clientId,
      client_secret: args.clientSecret,
      redirect_uri: args.redirectUrl,
    }),
    fetchImpl,
  );
  return {
    access_token: String(json.access_token ?? ''),
    refresh_token: typeof json.refresh_token === 'string' ? json.refresh_token : null,
    expires_in: typeof json.expires_in === 'number' ? json.expires_in : null,
    scope: typeof json.scope === 'string' ? json.scope : null,
    id_token: typeof json.id_token === 'string' ? json.id_token : null,
  };
}

export async function refreshAccessToken(
  args: { clientId: string; clientSecret: string; refreshToken: string },
  fetchImpl: typeof fetch = globalThis.fetch,
): Promise<{ access_token: string; expires_in: number | null }> {
  const json = await postToken(
    new URLSearchParams({
      grant_type: 'refresh_token',
      refresh_token: args.refreshToken,
      client_id: args.clientId,
      client_secret: args.clientSecret,
    }),
    fetchImpl,
  );
  const access = typeof json.access_token === 'string' ? json.access_token : '';
  if (!access) throw new GoogleOAuthError('parse', 'refresh returned no access_token');
  return { access_token: access, expires_in: typeof json.expires_in === 'number' ? json.expires_in : null };
}

/// Best-effort revoke at Google. Never throws — the caller deletes the row
/// regardless so a Google-side hiccup can't leave the user unable to disconnect.
export async function revokeToken(
  token: string,
  fetchImpl: typeof fetch = globalThis.fetch,
): Promise<boolean> {
  try {
    const res = await fetchImpl(REVOKE_ENDPOINT, {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams({ token }).toString(),
    });
    return res.ok;
  } catch {
    return false;
  }
}

/// Extract the email claim from an id_token for display. Not verified — it
/// came directly from Google's token endpoint over TLS and is display-only.
export function decodeIdTokenEmail(idToken: string | null | undefined): string | null {
  if (!idToken) return null;
  const parts = idToken.split('.');
  if (parts.length < 2 || !parts[1]) return null;
  try {
    const payload = JSON.parse(Buffer.from(parts[1], 'base64url').toString('utf8')) as {
      email?: unknown;
    };
    return typeof payload.email === 'string' ? payload.email : null;
  } catch {
    return null;
  }
}

// ── Calendar events ──

interface GoogleApiEvent {
  id?: string;
  summary?: string;
  status?: string;
  start?: { dateTime?: string; date?: string };
  end?: { dateTime?: string; date?: string };
  hangoutLink?: string;
  conferenceData?: { entryPoints?: Array<{ entryPointType?: string; uri?: string }> };
  attendees?: Array<{
    self?: boolean;
    responseStatus?: string;
    email?: string;
    resource?: boolean;
  }>;
}

function extractJoinUrl(ev: GoogleApiEvent): string | null {
  if (ev.hangoutLink) return ev.hangoutLink;
  const video = ev.conferenceData?.entryPoints?.find((e) => e.entryPointType === 'video');
  return video?.uri ?? null;
}

/// Fetch upcoming events on the primary calendar in [timeMin, timeMax],
/// filtered to timed (non-all-day) events the user hasn't declined and that
/// aren't cancelled. Returns a minimal shape; nothing is stored.
export async function fetchUpcomingEvents(
  args: { accessToken: string; timeMin: string; timeMax: string; maxResults?: number },
  fetchImpl: typeof fetch = globalThis.fetch,
): Promise<CalendarEvent[]> {
  const url = new URL(CALENDAR_EVENTS_ENDPOINT);
  url.searchParams.set('timeMin', args.timeMin);
  url.searchParams.set('timeMax', args.timeMax);
  url.searchParams.set('singleEvents', 'true');
  url.searchParams.set('orderBy', 'startTime');
  url.searchParams.set('maxResults', String(args.maxResults ?? 50));

  let res: Response;
  try {
    res = await fetchImpl(url.toString(), {
      headers: { authorization: `Bearer ${args.accessToken}` },
    });
  } catch (e) {
    throw new GoogleOAuthError('http', `calendar endpoint unreachable: ${String(e)}`);
  }
  if (!res.ok) {
    throw new GoogleOAuthError('http', `calendar endpoint error`, res.status);
  }
  const json = (await res.json().catch(() => null)) as { items?: GoogleApiEvent[] } | null;
  if (!json) throw new GoogleOAuthError('parse', 'calendar endpoint returned non-JSON');

  const out: CalendarEvent[] = [];
  for (const ev of json.items ?? []) {
    if (!ev.id) continue;
    if (ev.status === 'cancelled') continue;
    const startDt = ev.start?.dateTime;
    const endDt = ev.end?.dateTime;
    if (!startDt) continue; // all-day (date-only) — skip
    const self = ev.attendees?.find((a) => a.self);
    if (self?.responseStatus === 'declined') continue;
    const start_ts = Date.parse(startDt);
    if (Number.isNaN(start_ts)) continue;
    const end_ts = endDt ? Date.parse(endDt) : start_ts;
    const attendee_emails = (ev.attendees ?? [])
      .filter((a) => !a.self && !a.resource && typeof a.email === 'string' && a.email.includes('@'))
      .map((a) => (a.email as string).trim().toLowerCase())
      .slice(0, 25);
    out.push({
      id: ev.id,
      title: ev.summary?.trim() || 'Untitled event',
      start_ts,
      end_ts: Number.isNaN(end_ts) ? start_ts : end_ts,
      join_url: extractJoinUrl(ev),
      attendee_emails,
    });
  }
  return out;
}

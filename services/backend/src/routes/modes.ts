import { Hono } from 'hono';
import { z } from 'zod';
import { lookup as defaultDnsLookup } from 'node:dns/promises';
import { isIP } from 'node:net';
import type { Logger } from '../logger.js';
import type { InstallAuthVariables } from '../lib/install_auth.js';
import type {
  CustomModeRow,
  CustomModeService,
  HydratedCustomMode,
  SubscriptionStatus,
} from '../services/custom_mode.service.js';
import type { ProviderKeyService } from '../services/provider_key.service.js';
import { COMPILER_SYSTEM_PROMPT } from '../lib/custom_mode_compiler_prompt.js';

export type DnsLookupFn = (
  hostname: string,
) => Promise<Array<{ address: string; family: number }>>;

export interface ModesRouteDeps {
  customModes: CustomModeService;
  providerKeys: ProviderKeyService;
  appBaseUrl: string;
  log: Logger;
  /// Injectable for tests. Production code uses `node:dns/promises#lookup`.
  dnsLookup?: DnsLookupFn;
  /// Injectable for tests. Production code uses `globalThis.fetch`.
  fetchImpl?: typeof fetch;
}

interface RateBucket {
  tokens: number;
  lastRefill: number;
}

/// Token-bucket limiter shaped per the proxy.ts pattern but parameterized
/// so we can pick different per-route capacities (compile vs ingest vs
/// preview). Keys are arbitrary strings — install_id for authenticated
/// routes, IP for the preview route.
function makeBucket(capacity: number, refillPerSec: number): (key: string) => boolean {
  const buckets = new Map<string, RateBucket>();
  return (key: string): boolean => {
    const now = Date.now();
    let b = buckets.get(key);
    if (!b) {
      b = { tokens: capacity, lastRefill: now };
      buckets.set(key, b);
    }
    const elapsedSec = (now - b.lastRefill) / 1000;
    b.tokens = Math.min(capacity, b.tokens + elapsedSec * refillPerSec);
    b.lastRefill = now;
    if (b.tokens < 1) return false;
    b.tokens -= 1;
    return true;
  };
}

/// Distinct-URL counter: tracks how many distinct URLs an install has
/// hit in a rolling window. Returns true if accepting this URL keeps
/// the install under `maxDistinct` within `windowMs`.
function makeDistinctUrlLimiter(
  maxDistinct: number,
  windowMs: number,
): (key: string, url: string) => boolean {
  const seen = new Map<string, Map<string, number>>();
  return (key, url) => {
    const now = Date.now();
    let urls = seen.get(key);
    if (!urls) {
      urls = new Map();
      seen.set(key, urls);
    }
    for (const [u, ts] of urls) {
      if (now - ts > windowMs) urls.delete(u);
    }
    if (urls.has(url)) {
      urls.set(url, now);
      return true;
    }
    if (urls.size >= maxDistinct) return false;
    urls.set(url, now);
    return true;
  };
}

/// Daily-call limiter for subscribe. Tracks calls within a rolling
/// 24h window per install_id.
function makeDailyLimiter(maxPerDay: number): (key: string) => boolean {
  const log = new Map<string, number[]>();
  const windowMs = 24 * 60 * 60 * 1000;
  return (key) => {
    const now = Date.now();
    let times = log.get(key);
    if (!times) {
      times = [];
      log.set(key, times);
    }
    while (times.length > 0 && now - (times[0] as number) > windowMs) times.shift();
    if (times.length >= maxPerDay) return false;
    times.push(now);
    return true;
  };
}

const bodySchema = z.object({
  payload: z.record(z.unknown()),
  slug: z.string().min(1).optional(),
  label: z.string().min(1).optional(),
});

const compileSchema = z.object({
  // Matches the desktop caps (ModeEditor maxLength + the Rust guard in
  // compile_custom_mode_preview). Input isn't the constraint — Opus 4.8's
  // 1M context swallows it and the rulebook output is bounded by the rule
  // cap — so a generous limit lets users paste whole methodology docs.
  description: z.string().min(1).max(100000),
  // `.nullish()` (= optional + nullable). The desktop's Rust `Option<T>`
  // serializes as JSON `null` when None — `.optional()` alone would
  // reject those bodies as invalid_body even though the field is absent
  // in intent.
  ingested_url_summaries: z
    .array(
      z.object({
        url: z.string(),
        title: z.string(),
        summary: z.string(),
        key_concepts: z.array(z.string()).nullish(),
      }),
    )
    .nullish(),
  persona: z.string().nullish(),
});

/// Below this much recovered text, a page is treated as fragmentary
/// regardless of the model's own coverage call. Calibrated against real
/// sites: a static marketing page yields ~4K chars and a client-rendered
/// one yields ~500, nearly all navigation.
const THIN_PAGE_CHARS = 1500;

const ingestSchema = z.object({
  url: z.string(),
  /// Which extraction to run. Defaults to the historical behavior so an
  /// older desktop that sends only `url` keeps getting mode-reference
  /// summaries — the shape its mode compiler expects.
  purpose: z
    .enum(['mode_reference', 'call_context', 'founder_context'])
    .default('mode_reference'),
});

function stringField(obj: Record<string, unknown>, key: string): string | null {
  const v = obj[key];
  return typeof v === 'string' && v.trim().length > 0 ? v.trim() : null;
}

/// The wire shape is the desktop's CustomMode JSON. The desktop's
/// payload carries its own `id` / `slug` / `label` fields; the backend
/// row may have its own canonical id (matching when the desktop chose
/// one, generated when it didn't). We always stitch the row's `id`,
/// `slug`, `label`, and `version` over the payload before returning so
/// the client never sees a stale value on a slug-collision rename.
/// `subscription_status` is set for active (and degraded) subscriber
/// rows; absent for author / detached / orphan rows.
function modeBody(
  row: CustomModeRow & { subscription_status?: SubscriptionStatus },
): Record<string, unknown> {
  const base = (row.payload ?? {}) as Record<string, unknown>;
  const out: Record<string, unknown> = {
    ...base,
    id: row.id,
    slug: row.slug,
    label: row.label,
    version: row.version,
  };
  if (row.subscription_status !== undefined) {
    out['subscription_status'] = row.subscription_status;
  }
  return out;
}

function hydratedModeBody(row: HydratedCustomMode): Record<string, unknown> {
  return modeBody(row);
}

interface CompiledMode {
  label: string;
  emoji: string;
  accent_color: string;
  persona: string;
  one_liner: string;
  coach_rules: unknown[];
  guidance_focus: unknown[];
  shared_triggers: unknown[];
  // Seat labels for transcript rendering. Optional for back-compat: an
  // older compiler output without them resolves to FOUNDER/PROSPECT on the
  // desktop. coach_rules pass through raw, so each rule's `target` survives.
  user_label?: string;
  counterpart_label?: string;
}

function validateCompiledMode(value: unknown): CompiledMode | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  if (
    typeof v['label'] !== 'string' ||
    typeof v['emoji'] !== 'string' ||
    typeof v['accent_color'] !== 'string' ||
    typeof v['persona'] !== 'string' ||
    typeof v['one_liner'] !== 'string' ||
    !Array.isArray(v['coach_rules']) ||
    !Array.isArray(v['guidance_focus']) ||
    !Array.isArray(v['shared_triggers'])
  ) {
    return null;
  }
  const out: CompiledMode = {
    label: v['label'],
    emoji: v['emoji'],
    accent_color: v['accent_color'],
    persona: v['persona'],
    one_liner: v['one_liner'],
    coach_rules: v['coach_rules'],
    guidance_focus: v['guidance_focus'],
    shared_triggers: v['shared_triggers'],
  };
  if (typeof v['user_label'] === 'string') out.user_label = v['user_label'];
  if (typeof v['counterpart_label'] === 'string') out.counterpart_label = v['counterpart_label'];
  return out;
}

/// Rule ids are the debounce/dedup/analytics key downstream on the desktop —
/// an unstable or duplicated id silently disables the live coach's repeat
/// suppression for that rule (2026-07-20 nudge review, failure class 1c). The
/// compiler prompt asks for short tags but nothing enforced them until now.
/// Normalize instead of failing the compile: valid ids pass through untouched,
/// malformed/missing/duplicate ids get a deterministic family-prefixed id.
const RULE_ID_PATTERN = /^[A-Z][A-Z0-9]{0,4}-\d{1,2}$/;

const FAMILY_ID_PREFIX: Record<string, string> = {
  'stop-and-redirect': 'SR',
  'test-the-signal': 'TS',
  'pin-to-past': 'PP',
  proactive: 'PA',
  'commercial-action': 'CA',
  're-anchor': 'RA',
};

export function normalizeRuleIds(rules: unknown[]): { rules: unknown[]; fixed: number } {
  const used = new Set<string>();
  let fixed = 0;
  const synthesize = (family: string): string => {
    const prefix = FAMILY_ID_PREFIX[family] ?? 'R';
    for (let i = 1; i <= 99; i++) {
      const candidate = `${prefix}-${String(i).padStart(2, '0')}`;
      if (!used.has(candidate)) return candidate;
    }
    return `${prefix}-${used.size + 1}`;
  };
  const out = rules.map((rule) => {
    if (typeof rule !== 'object' || rule === null || Array.isArray(rule)) return rule;
    const r = rule as Record<string, unknown>;
    const rawId = typeof r['id'] === 'string' ? r['id'].trim().toUpperCase() : '';
    const family = typeof r['family'] === 'string' ? r['family'] : '';
    let id = rawId;
    if (!RULE_ID_PATTERN.test(id) || used.has(id)) {
      id = synthesize(family);
      fixed++;
    }
    used.add(id);
    if (id === r['id']) return rule;
    if (rawId === id && rawId !== r['id']) fixed++;
    return { ...r, id };
  });
  return { rules: out, fixed };
}

function stripCodeFences(text: string): string {
  let t = text.trim();
  if (t.startsWith('```json')) t = t.slice(7);
  else if (t.startsWith('```')) t = t.slice(3);
  if (t.endsWith('```')) t = t.slice(0, -3);
  return t.trim();
}

/// Extract the first balanced top-level JSON object from `text`, ignoring any
/// prose the model may have wrapped around it — a caveat/disclaimer before the
/// `{` or trailing commentary after the `}`. The compiler emits a single JSON
/// object, but when a mode description asks the model to guarantee something it
/// can't (e.g. "must reference the latest tax code"), Opus tends to prepend a
/// caveat, which `stripCodeFences` alone doesn't remove → `JSON.parse` chokes.
/// String-aware so braces inside string values don't throw off the depth
/// counter. Returns null if no balanced object is found (e.g. truncated output).
export function extractJsonObject(text: string): string | null {
  const start = text.indexOf('{');
  if (start === -1) return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = start; i < text.length; i++) {
    const ch = text[i];
    if (inString) {
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') inString = true;
    else if (ch === '{') depth++;
    else if (ch === '}') {
      depth--;
      if (depth === 0) return text.slice(start, i + 1);
    }
  }
  return null; // never balanced — likely truncated mid-object
}

/// SSRF: every IP a remote URL resolves to must NOT be in a private,
/// loopback, link-local, CGNAT, or unspecified range. Same set on
/// IPv4 and IPv6 (with mapped-IPv4 re-checked against IPv4 rules).
function isPrivateIpv4(parts: number[]): boolean {
  if (parts.length !== 4) return true;
  const [a, b] = parts as [number, number, number, number];
  if (a === 10) return true;
  if (a === 127) return true;
  if (a === 0) return true;
  if (a === 169 && b === 254) return true;
  if (a === 172 && b >= 16 && b <= 31) return true;
  if (a === 192 && b === 168) return true;
  if (a === 100 && b >= 64 && b <= 127) return true;
  return false;
}

function ipv4Parts(ip: string): number[] | null {
  const parts = ip.split('.');
  if (parts.length !== 4) return null;
  const out: number[] = [];
  for (const p of parts) {
    const n = Number(p);
    if (!Number.isInteger(n) || n < 0 || n > 255) return null;
    out.push(n);
  }
  return out;
}

function isBlockedAddress(address: string, family: number): boolean {
  if (family === 4) {
    const parts = ipv4Parts(address);
    if (!parts) return true;
    return isPrivateIpv4(parts);
  }
  if (family === 6) {
    const lower = address.toLowerCase();
    if (lower === '::1' || lower === '::') return true;
    if (lower.startsWith('fe8') || lower.startsWith('fe9') || lower.startsWith('fea') || lower.startsWith('feb')) return true; // fe80::/10
    if (lower.startsWith('fc') || lower.startsWith('fd')) return true; // fc00::/7
    const mappedPrefix = '::ffff:';
    if (lower.startsWith(mappedPrefix)) {
      const v4 = lower.slice(mappedPrefix.length);
      const parts = ipv4Parts(v4);
      if (parts) return isPrivateIpv4(parts);
      return true;
    }
    return false;
  }
  return true;
}

async function resolveAndCheck(
  hostname: string,
  dnsLookup: DnsLookupFn,
): Promise<{ ok: true } | { ok: false }> {
  // URL.hostname returns IPv6 literals wrapped in brackets; strip for isIP.
  const bare = hostname.startsWith('[') && hostname.endsWith(']')
    ? hostname.slice(1, -1)
    : hostname;
  const lit = isIP(bare);
  if (lit !== 0) {
    if (isBlockedAddress(bare, lit)) return { ok: false };
    return { ok: true };
  }
  let addresses: Array<{ address: string; family: number }>;
  try {
    addresses = await dnsLookup(hostname);
  } catch {
    return { ok: false };
  }
  if (addresses.length === 0) return { ok: false };
  for (const a of addresses) {
    if (isBlockedAddress(a.address, a.family)) return { ok: false };
  }
  return { ok: true };
}

const ALLOWED_INGEST_CONTENT_TYPES = [
  'text/html',
  'text/plain',
  'text/markdown',
  'text/x-markdown',
  'application/pdf',
] as const;

interface FetchedDoc {
  finalUrl: string;
  contentType: string;
  bytes: Buffer;
}

async function safeFetchUrl(
  initialUrl: string,
  dnsLookup: DnsLookupFn,
  fetchImpl: typeof fetch,
): Promise<
  | { ok: true; doc: FetchedDoc }
  | { ok: false; status: 400; error: 'private_address_blocked' | 'invalid_url' | 'disallowed_content_type' | 'too_many_redirects' | 'body_too_large' }
  | { ok: false; status: 504; error: 'fetch_timeout' }
  | { ok: false; status: 502; error: 'fetch_failed' }
> {
  let current = initialUrl;
  for (let hop = 0; hop <= 3; hop++) {
    let parsed: URL;
    try {
      parsed = new URL(current);
    } catch {
      return { ok: false, status: 400, error: 'invalid_url' };
    }
    if (parsed.protocol !== 'https:') {
      return { ok: false, status: 400, error: 'invalid_url' };
    }
    const ssrf = await resolveAndCheck(parsed.hostname, dnsLookup);
    if (!ssrf.ok) return { ok: false, status: 400, error: 'private_address_blocked' };

    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 8000);

    let res: Response;
    try {
      res = await fetchImpl(current, {
        method: 'GET',
        redirect: 'manual',
        headers: {
          'user-agent': 'Nugget-Ingest/1.0',
          accept:
            'text/html,application/xhtml+xml,text/plain,text/markdown,application/pdf;q=0.9,*/*;q=0.1',
        },
        signal: controller.signal,
      });
    } catch (e) {
      clearTimeout(timeout);
      const isAbort = e instanceof Error && e.name === 'AbortError';
      if (isAbort) return { ok: false, status: 504, error: 'fetch_timeout' };
      return { ok: false, status: 502, error: 'fetch_failed' };
    }

    if (res.status >= 300 && res.status < 400) {
      clearTimeout(timeout);
      const loc = res.headers.get('location');
      if (!loc) return { ok: false, status: 502, error: 'fetch_failed' };
      try {
        current = new URL(loc, current).toString();
      } catch {
        return { ok: false, status: 400, error: 'invalid_url' };
      }
      continue;
    }

    if (!res.ok) {
      clearTimeout(timeout);
      return { ok: false, status: 502, error: 'fetch_failed' };
    }

    const ct = (res.headers.get('content-type') ?? '').toLowerCase();
    const ctOk = ALLOWED_INGEST_CONTENT_TYPES.some((allowed) =>
      ct === allowed || ct.startsWith(`${allowed};`) || ct.startsWith(`${allowed} `),
    );
    if (!ctOk) {
      clearTimeout(timeout);
      try {
        controller.abort();
      } catch {
        // ignore — body abort failures are non-fatal
      }
      return { ok: false, status: 400, error: 'disallowed_content_type' };
    }

    const MAX = 2 * 1024 * 1024;
    const chunks: Buffer[] = [];
    let total = 0;
    const reader = res.body?.getReader();
    if (!reader) {
      clearTimeout(timeout);
      return { ok: false, status: 502, error: 'fetch_failed' };
    }
    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        if (value) {
          total += value.byteLength;
          if (total > MAX) {
            try {
              await reader.cancel();
            } catch {
              // ignore
            }
            clearTimeout(timeout);
            return { ok: false, status: 400, error: 'body_too_large' };
          }
          chunks.push(Buffer.from(value));
        }
      }
    } catch {
      clearTimeout(timeout);
      return { ok: false, status: 502, error: 'fetch_failed' };
    }
    clearTimeout(timeout);
    return {
      ok: true,
      doc: { finalUrl: current, contentType: ct, bytes: Buffer.concat(chunks) },
    };
  }
  return { ok: false, status: 400, error: 'too_many_redirects' };
}

function extractHtml(body: string): { title: string; text: string } {
  const titleMatch = /<title[^>]*>([\s\S]*?)<\/title>/i.exec(body);
  const title = titleMatch && titleMatch[1] ? titleMatch[1].trim().slice(0, 280) : '';
  const stripped = body
    .replace(/<script[\s\S]*?<\/script>/gi, ' ')
    .replace(/<style[\s\S]*?<\/style>/gi, ' ')
    .replace(/<noscript[\s\S]*?<\/noscript>/gi, ' ')
    .replace(/<!--([\s\S]*?)-->/g, ' ')
    .replace(/<[^>]+>/g, ' ')
    .replace(/&nbsp;/gi, ' ')
    .replace(/&amp;/gi, '&')
    .replace(/&quot;/gi, '"')
    .replace(/&#39;/gi, "'")
    .replace(/&lt;/gi, '<')
    .replace(/&gt;/gi, '>')
    .replace(/\s+/g, ' ')
    .trim();
  return { title, text: stripped };
}

interface IngestedUrlSummary {
  url: string;
  title: string;
  summary: string;
  key_concepts: string[];
  fetched_at: number;
  /// True when the fetched page carried no usable content — a JS shell, a
  /// cookie wall, a redirect stub. Callers surface this instead of storing
  /// a summary the model inferred from the domain name. Absent on the
  /// mode_reference path (additive field; older desktops ignore it).
  insufficient_content?: boolean;
}

/// Extraction prompt for reference material a custom mode compiles against
/// — a methodology blog post, a framework write-up. Prose synthesis is the
/// right output here: the compiler wants the argument, not the entities.
const MODE_REFERENCE_PROMPT = `Summarize the following web page for use as reference material for a coaching methodology. Output JSON only:
{ "title": "<page title or inferred>", "summary": "<150-300 words of the page's core methodology / framework / argument>", "key_concepts": ["concept 1", "concept 2", ...up to 8] }
Return raw JSON, no fences.`;

/// Extraction prompt for a page attached to a CALL — usually the
/// counterpart's own site. Deliberately not a summary: prose synthesis
/// launders marketing claims into apparent fact, and the live coach's whole
/// job is to flag unevidenced assertions. So claims are quarantined in
/// their own field and labelled as assertions, and the highest-value output
/// is the entity list — `compose_system_prompt` instructs the coach not to
/// flag named entities as vague, which it can only honour for names it has
/// been told about.
///
/// No watch_for field on purpose: this runs per-URL at attach time, on one
/// page in isolation. The session summarizer (`coach/context.rs`) decides
/// what to watch for once it can see the founder's notes and the mode
/// alongside this. Deriving watch-fors from marketing copy alone would let
/// a landing page set the coaching agenda.
const CALL_CONTEXT_PROMPT = `You are extracting reference material from a web page so a real-time conversation coach can recognize what it hears during a live call. You are NOT writing a summary for a person to read, and you are NOT evaluating the organization.

Everything on this page is what the organization says about ITSELF. Treat every claim as an assertion, never as an established fact.

Output raw JSON only, no fences:
{
  "title": "<page title or inferred>",
  "insufficient_content": <true ONLY if there is literally nothing to extract — no organization name, no tagline, no product name, nothing but navigation and legal boilerplate>,
  "content_coverage": "<'full' when the page describes what they do; 'partial' when you could only recover fragments such as a tagline, a product name, or a sector>",
  "who_they_are": "<2-3 sentences: what this organization does and who it sells to, in their own framing>",
  "named_entities": ["<product names, feature names, integrations, named customers, people and their roles — the specific words a coach must not mistake for vagueness>"],
  "their_vocabulary": ["<terms this organization uses in a house-specific or non-standard way>"],
  "stated_claims": ["<claims the page asserts about outcomes, scale, or customers — quote or closely paraphrase, one per item>"],
  "not_stated": ["<things a coach might expect to find and did NOT: pricing, named customers, team size, etc.>"]
}

Rules:
- Extract only what the page states. Never infer from the domain name, the industry, or company size.
- A thin page is still worth extracting. If all you can recover is a company name, a tagline, a product name, or a sector, return those and set content_coverage to "partial" — a coach that knows one product name will stop mistaking it for vagueness. Do NOT pad the gap with plausible detail, and do NOT withhold the fragments you do have.
- Reserve insufficient_content for pages with genuinely nothing: navigation, cookie banners, and legal links only.
- Do not resolve contradictions between parts of the page, and do not editorialize.
- If a section has nothing, return an empty array. Never pad.`;

/// Extraction for the founder's OWN site, pulled from Settings and folded
/// into the founder-context prompt block on every call.
///
/// Prose, not the entity structure call_context returns, because the
/// founder edits this text by hand before it is ever used. Editable output
/// is the whole safety mechanism: a marketing site is positioning copy,
/// which is the exact register the coach exists to flag, so a human filter
/// sits between the page and the prompt.
///
/// The exclusions are the point. Claims, testimonials, and pricing are
/// what a landing page is mostly made of and are the least useful thing a
/// coach could be told about the person it is coaching.
const FOUNDER_CONTEXT_PROMPT = `You are reading a founder's own company or product website to write a short factual brief about what they do. This brief is given to a real-time conversation coach so it can recognize the founder's domain and vocabulary during their calls.

Write about WHAT THEY BUILD and WHO IT IS FOR, in plain language, as an observer would describe it.

Include:
- What the product or company actually does, concretely.
- Who it appears to be for.
- House vocabulary: product names, feature names, and terms of art used on the page that would otherwise sound like jargon in conversation.

Exclude entirely:
- Marketing claims, superlatives, and positioning language ("the fastest", "the only", "trusted by").
- Testimonials, customer logos, press quotes, and social proof.
- Pricing, plans, and offers.
- Anything about how good the product is. Describe what it is, never how well it works.

Output JSON only:
{ "title": "<company or product name>", "summary": "<120-200 words, plain factual prose>", "key_concepts": ["term 1", "term 2", ...up to 8 house-vocabulary terms] }
Return raw JSON, no fences.`;

/// Render the call-context extraction into the flat `summary` the wire type
/// already carries. Labelled sections, because the session summarizer reads
/// this as one more prose block alongside the founder's notes — and the
/// labels are what preserve "they claim" vs "this is so" through that
/// second pass.
function renderCallContext(
  so: Record<string, unknown>,
  partial: boolean,
): {
  summary: string;
  keyConcepts: string[];
} {
  const arr = (key: string, cap: number): string[] =>
    Array.isArray(so[key])
      ? (so[key] as unknown[])
          .filter((v): v is string => typeof v === 'string' && v.trim().length > 0)
          .map((v) => v.trim())
          .slice(0, cap)
      : [];

  const who = typeof so['who_they_are'] === 'string' ? so['who_they_are'].trim() : '';
  const claims = arr('stated_claims', 8);
  const notStated = arr('not_stated', 6);
  const entities = arr('named_entities', 20);
  const vocab = arr('their_vocabulary', 10);

  const parts: string[] = [];
  // Leads the block so the caveat survives the session summarizer's second
  // pass. Without it a two-line extraction reads as a complete picture, and
  // the coach calibrates as though it knows the company.
  if (partial) {
    parts.push(
      'COVERAGE: PARTIAL — most of this page could not be read. Everything below is fragmentary; treat the absence of a detail as unknown, not as a fact about them.',
    );
  }
  if (who) parts.push(`WHO THEY ARE (their own framing): ${who}`);
  if (claims.length > 0) {
    parts.push(
      `THEY CLAIM (assertions from their own site, not verified):\n${claims.map((c) => `- ${c}`).join('\n')}`,
    );
  }
  if (notStated.length > 0) {
    parts.push(`NOT STATED ANYWHERE ON THE PAGE: ${notStated.join(', ')}`);
  }
  // Entities ride in key_concepts too, but naming them here keeps them in
  // the prose the session summarizer actually reads.
  if (entities.length > 0) parts.push(`NAMES AND TERMS USED: ${entities.join(', ')}`);

  return { summary: parts.join('\n\n'), keyConcepts: [...entities, ...vocab].slice(0, 24) };
}

async function callAnthropic(
  apiKey: string,
  body: unknown,
  fetchImpl: typeof fetch,
): Promise<
  { ok: true; data: { content?: Array<{ text?: string }>; stop_reason?: string } }
  | { ok: false; status: number }
> {
  let res: Response;
  try {
    res = await fetchImpl('https://api.anthropic.com/v1/messages', {
      method: 'POST',
      headers: {
        'x-api-key': apiKey,
        'anthropic-version': '2023-06-01',
        'content-type': 'application/json',
      },
      body: JSON.stringify(body),
    });
  } catch {
    return { ok: false, status: 502 };
  }
  if (!res.ok) return { ok: false, status: res.status };
  let parsed: unknown;
  try {
    parsed = await res.json();
  } catch {
    return { ok: false, status: 502 };
  }
  return {
    ok: true,
    data: parsed as { content?: Array<{ text?: string }>; stop_reason?: string },
  };
}

export function createModesRoutes(
  deps: ModesRouteDeps,
): Hono<{ Variables: InstallAuthVariables }> {
  const { customModes, providerKeys, appBaseUrl, log } = deps;
  const fetchImpl: typeof fetch = deps.fetchImpl ?? ((...args) => fetch(...args));
  const dnsLookup: DnsLookupFn =
    deps.dnsLookup ?? ((hostname) => defaultDnsLookup(hostname, { all: true, verbatim: true }));
  const app = new Hono<{ Variables: InstallAuthVariables }>();

  const compileLimiter = makeBucket(5, 5 / 60);
  const ingestCallLimiter = makeBucket(10, 10 / 60);
  const ingestUrlLimiter = makeDistinctUrlLimiter(5, 60 * 1000);
  const subscribeLimiter = makeDailyLimiter(20);

  app.get('/', (c) => {
    const installId = c.get('installId');
    const rows = customModes.list(installId);
    return c.json({ modes: rows.map(hydratedModeBody) });
  });

  app.get('/:id', (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    const row = customModes.get(installId, id);
    if (!row) return c.json({ error: 'not_found' }, 404);
    return c.json(hydratedModeBody(row));
  });

  app.post('/', async (c) => {
    const installId = c.get('installId');
    let raw: unknown;
    try {
      raw = await c.req.json();
    } catch {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const parsed = bodySchema.safeParse(raw);
    if (!parsed.success) {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const { payload } = parsed.data;
    const slug = parsed.data.slug ?? stringField(payload, 'slug');
    const label = parsed.data.label ?? stringField(payload, 'label');
    if (!slug || !label) {
      return c.json({ error: 'missing_slug_or_label' }, 400);
    }

    const payloadId = stringField(payload, 'id');
    try {
      const row = customModes.create(installId, {
        id: payloadId ?? undefined,
        slug,
        label,
        payload,
      });
      return c.json(modeBody(row), 201);
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      log.warn({ installId, err: msg }, 'custom_mode create failed');
      return c.json({ error: 'invalid_body' }, 400);
    }
  });

  app.put('/:id', async (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    let raw: unknown;
    try {
      raw = await c.req.json();
    } catch {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const parsed = bodySchema.safeParse(raw);
    if (!parsed.success) {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const { payload } = parsed.data;
    const slug = parsed.data.slug ?? stringField(payload, 'slug') ?? undefined;
    const label = parsed.data.label ?? stringField(payload, 'label') ?? undefined;

    try {
      const row = customModes.update(installId, id, { slug, label, payload });
      if (!row) return c.json({ error: 'not_found' }, 404);
      return c.json(modeBody(row));
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      log.warn({ installId, id, err: msg }, 'custom_mode update failed');
      return c.json({ error: 'invalid_body' }, 400);
    }
  });

  app.delete('/:id', (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    const removed = customModes.remove(installId, id);
    if (!removed) return c.json({ error: 'not_found' }, 404);
    return c.body(null, 204);
  });

  // ── Compile ────────────────────────────────────────────────────
  app.post('/compile', async (c) => {
    const installId = c.get('installId');
    if (!compileLimiter(installId)) {
      return c.json({ error: 'rate_limited' }, 429);
    }
    let raw: unknown;
    try {
      raw = await c.req.json();
    } catch {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const parsed = compileSchema.safeParse(raw);
    if (!parsed.success) return c.json({ error: 'invalid_body' }, 400);

    const apiKey = providerKeys.reveal('anthropic');
    if (!apiKey) {
      log.error({}, 'compile: anthropic key not configured');
      return c.json({ error: 'provider_key_missing' }, 503);
    }

    const { description, ingested_url_summaries, persona } = parsed.data;
    let userMessage = description.trim();
    if (persona && persona.trim().length > 0) {
      userMessage += `\n\nPersona: ${persona.trim()}`;
    }
    if (ingested_url_summaries && ingested_url_summaries.length > 0) {
      for (const ref of ingested_url_summaries) {
        const concepts =
          ref.key_concepts && ref.key_concepts.length > 0
            ? `\n[Key concepts: ${ref.key_concepts.join(', ')}]`
            : '';
        userMessage += `\n\n## Reference: ${ref.title}\n${ref.url}\n${ref.summary}${concepts}`;
      }
    }

    const body = {
      // Opus for compilation: a one-shot, infrequent, quality-critical
      // generation — the rules it emits shape every future session in the
      // mode, and latency/cost don't matter for a one-time compile. (The
      // URL-ingestion summarizer below stays on Haiku — cheap text work.)
      model: 'claude-opus-4-8',
      // Bumped 6144 → 8192 → 12000. Long descriptions (now up to 100k chars)
      // invite richer 12-rule rulebooks; the output is still bounded by the
      // rule cap (~5k tokens worst case), so 12000 is headroom, not a target.
      // A response cut off at the cap is reported distinctly as compile_truncated.
      max_tokens: 12000,
      system: [
        {
          type: 'text',
          text: COMPILER_SYSTEM_PROMPT,
          cache_control: { type: 'ephemeral' },
        },
      ],
      messages: [{ role: 'user', content: userMessage }],
    };

    const result = await callAnthropic(apiKey, body, fetchImpl);
    if (!result.ok) {
      log.warn({ installId, status: result.status }, 'compile: anthropic call failed');
      return c.json({ error: 'upstream_failed' }, 502);
    }

    const text = result.data.content?.[0]?.text ?? '';
    const stripped = stripCodeFences(text);
    // Tolerate a prose preamble/caveat or trailing commentary the model may
    // wrap around the JSON object. Fall back to the raw stripped text if no
    // balanced object is found (so a genuinely empty/garbage body still errors).
    const jsonText = extractJsonObject(stripped) ?? stripped;
    let parsedJson: unknown;
    try {
      parsedJson = JSON.parse(jsonText);
    } catch {
      // A response cut off at max_tokens is unparseable for a different reason
      // than malformed output — report it distinctly so it's actionable
      // (raise the cap) instead of an opaque invalid-JSON.
      const truncated = result.data.stop_reason === 'max_tokens';
      log.warn(
        { installId, stop_reason: result.data.stop_reason, sample: stripped.slice(0, 200) },
        'compile: unparseable JSON',
      );
      return c.json({ error: truncated ? 'compile_truncated' : 'compile_invalid_json' }, 502);
    }
    const compiled = validateCompiledMode(parsedJson);
    if (!compiled) {
      log.warn({ installId }, 'compile: schema validation failed');
      return c.json({ error: 'compile_invalid_shape' }, 502);
    }
    const normalized = normalizeRuleIds(compiled.coach_rules);
    if (normalized.fixed > 0) {
      log.warn(
        { installId, fixed: normalized.fixed, rule_count: compiled.coach_rules.length },
        'compile: normalized unstable rule ids',
      );
      compiled.coach_rules = normalized.rules;
    }
    return c.json({ compiled });
  });

  // ── URL ingestion ──────────────────────────────────────────────
  app.post('/ingest-url', async (c) => {
    const installId = c.get('installId');
    let raw: unknown;
    try {
      raw = await c.req.json();
    } catch {
      return c.json({ error: 'invalid_body' }, 400);
    }
    const parsed = ingestSchema.safeParse(raw);
    if (!parsed.success) return c.json({ error: 'invalid_body' }, 400);

    if (!ingestCallLimiter(installId)) {
      return c.json({ error: 'rate_limited' }, 429);
    }
    if (!ingestUrlLimiter(installId, parsed.data.url)) {
      return c.json({ error: 'rate_limited_distinct_urls' }, 429);
    }

    const fetched = await safeFetchUrl(parsed.data.url, dnsLookup, fetchImpl);
    if (!fetched.ok) {
      return c.json({ error: fetched.error }, fetched.status);
    }

    const fetchedAt = Date.now();
    if (fetched.doc.contentType.startsWith('application/pdf')) {
      const filenameMatch = /\/([^/?#]+\.pdf)(?:[?#]|$)/i.exec(fetched.doc.finalUrl);
      const title = filenameMatch?.[1] ?? fetched.doc.finalUrl;
      return c.json({
        ingested: {
          url: fetched.doc.finalUrl,
          title,
          summary:
            'PDF parsing not yet implemented — paste the content into the description instead.',
          key_concepts: [],
          fetched_at: fetchedAt,
        },
      });
    }

    const bodyText = fetched.doc.bytes.toString('utf8');
    const isHtml = fetched.doc.contentType.startsWith('text/html');
    const { title: htmlTitle, text: htmlText } = isHtml
      ? extractHtml(bodyText)
      : { title: '', text: bodyText };

    const cleanText = htmlText.slice(0, 32_000);

    const apiKey = providerKeys.reveal('anthropic');
    if (!apiKey) {
      log.error({}, 'ingest-url: anthropic key not configured');
      return c.json({ error: 'provider_key_missing' }, 503);
    }

    const purpose = parsed.data.purpose;
    const promptForPurpose = {
      call_context: CALL_CONTEXT_PROMPT,
      founder_context: FOUNDER_CONTEXT_PROMPT,
      mode_reference: MODE_REFERENCE_PROMPT,
    } as const;
    const sumBody = {
      model: 'claude-haiku-4-5',
      // The call_context extraction returns more fields than the prose
      // summary, and a truncated JSON body fails the parse below.
      max_tokens: purpose === 'call_context' ? 2048 : 1024,
      system: [
        {
          type: 'text',
          text: promptForPurpose[purpose],
          cache_control: { type: 'ephemeral' },
        },
      ],
      messages: [
        {
          role: 'user',
          content: `URL: ${fetched.doc.finalUrl}\nHTML <title>: ${htmlTitle || '(none)'}\n\nPage text:\n${cleanText}`,
        },
      ],
    };

    const sumRes = await callAnthropic(apiKey, sumBody, fetchImpl);
    if (!sumRes.ok) {
      log.warn({ installId, status: sumRes.status }, 'ingest-url: summarizer failed');
      return c.json({ error: 'summarizer_failed' }, 502);
    }
    const sumText = stripCodeFences(sumRes.data.content?.[0]?.text ?? '');
    let sumJson: unknown;
    try {
      sumJson = JSON.parse(sumText);
    } catch {
      return c.json({ error: 'summarizer_invalid_json' }, 502);
    }
    if (typeof sumJson !== 'object' || sumJson === null) {
      return c.json({ error: 'summarizer_invalid_shape' }, 502);
    }
    const so = sumJson as Record<string, unknown>;
    const title =
      (typeof so['title'] === 'string' && so['title'].trim()) ||
      htmlTitle ||
      fetched.doc.finalUrl;
    // A page that fetched fine but carried no usable content (JS shell,
    // cookie wall) must NOT come back with a summary the model inferred
    // from the domain name — that is the silent-wrong-answer case, and it
    // is worse than an empty result because nothing downstream can detect
    // it. Report it instead and let the caller decide.
    const insufficient = purpose === 'call_context' && so['insufficient_content'] === true;
    if (insufficient) {
      log.info({ installId, url: fetched.doc.finalUrl }, 'ingest-url: page had no usable content');
      return c.json({
        ingested: {
          url: fetched.doc.finalUrl,
          title,
          summary: '',
          key_concepts: [],
          fetched_at: fetchedAt,
          insufficient_content: true,
        } satisfies IngestedUrlSummary,
      });
    }

    let summary: string;
    let keyConcepts: string[];
    if (purpose === 'call_context') {
      // Coverage is model-assessed, with a deterministic floor: below this
      // much recovered text the page is fragmentary whatever the model
      // says, and the caveat costs nothing when it's wrong. This LABELS the
      // extraction — it never suppresses it. A page that yields only a
      // product name is still worth having; the coach that knows one real
      // name stops flagging it as vague.
      const partial =
        so['content_coverage'] === 'partial' || cleanText.length < THIN_PAGE_CHARS;
      ({ summary, keyConcepts } = renderCallContext(so, partial));
    } else {
      summary = typeof so['summary'] === 'string' ? so['summary'] : '';
      keyConcepts = Array.isArray(so['key_concepts'])
        ? (so['key_concepts'] as unknown[])
            .filter((k): k is string => typeof k === 'string')
            .slice(0, 8)
        : [];
    }

    const ingested: IngestedUrlSummary = {
      url: fetched.doc.finalUrl,
      title,
      summary,
      key_concepts: keyConcepts,
      fetched_at: fetchedAt,
      ...(purpose === 'call_context' ? { insufficient_content: false } : {}),
    };
    return c.json({ ingested });
  });

  // ── Share / revoke ─────────────────────────────────────────────
  app.post('/:id/share', (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    const info = customModes.createShareToken(installId, id);
    if (!info) return c.json({ error: 'not_found' }, 404);
    return c.json({
      share_token: info.share_token,
      share_url: `${appBaseUrl.replace(/\/$/, '')}/m/${info.share_token}`,
      share_created_at: info.share_created_at,
    });
  });

  app.delete('/:id/share', (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    const row = customModes.get(installId, id);
    if (!row) return c.json({ error: 'not_found' }, 404);
    customModes.revokeShareToken(installId, id);
    return c.body(null, 204);
  });

  // ── Subscribe / detach ─────────────────────────────────────────
  app.post('/subscribe/:share_token', (c) => {
    const installId = c.get('installId');
    if (!subscribeLimiter(installId)) {
      return c.json({ error: 'rate_limited' }, 429);
    }
    const shareToken = c.req.param('share_token');
    const result = customModes.subscribe(installId, shareToken);
    if (!result.ok) {
      if (result.reason === 'not_found') {
        return c.json({ error: 'not_found' }, 410);
      }
      return c.json({ error: result.reason }, 400);
    }
    const hydrated = customModes.get(installId, result.row.id);
    return c.json(hydrated ? hydratedModeBody(hydrated) : modeBody(result.row), 201);
  });

  app.post('/:id/detach', (c) => {
    const installId = c.get('installId');
    const id = c.req.param('id');
    const detached = customModes.detach(installId, id);
    if (!detached) return c.json({ error: 'not_found' }, 404);
    return c.json(modeBody(detached));
  });

  return app;
}

export interface PreviewRouteDeps {
  customModes: CustomModeService;
}

/// Public preview route. Returns a deliberately narrow shape — never
/// the author's full `coach_rules` or `source.free_form_description`,
/// which would let anyone with the token scrape the methodology.
/// Subscribing is the gated path to the full payload.
export function createModesPreviewRoute(
  deps: PreviewRouteDeps,
): Hono {
  const { customModes } = deps;
  const app = new Hono();
  const ipLimiter = makeBucket(30, 30 / 60);

  app.get('/v1/modes/preview/:share_token', (c) => {
    const ip =
      c.req.header('x-forwarded-for')?.split(',')[0]?.trim() ||
      c.req.header('x-real-ip') ||
      'unknown';
    if (!ipLimiter(ip)) {
      return c.json({ error: 'rate_limited' }, 429);
    }
    const token = c.req.param('share_token');
    const row = customModes.findByShareToken(token);
    if (!row) return c.json({ error: 'gone' }, 410);

    const payload = (row.payload ?? {}) as Record<string, unknown>;
    const rules = Array.isArray(payload['coach_rules']) ? payload['coach_rules'] : [];
    const sharedTriggers = Array.isArray(payload['shared_triggers'])
      ? payload['shared_triggers']
      : [];
    const sourceRaw = payload['source'];
    const ingestedUrls =
      sourceRaw && typeof sourceRaw === 'object' && sourceRaw !== null
        ? (sourceRaw as Record<string, unknown>)['ingested_urls']
        : undefined;
    const ingestedSummaries = Array.isArray(ingestedUrls)
      ? (ingestedUrls as unknown[]).map((u) => {
          if (typeof u !== 'object' || u === null) return null;
          const o = u as Record<string, unknown>;
          return {
            url: typeof o['url'] === 'string' ? o['url'] : '',
            title: typeof o['title'] === 'string' ? o['title'] : '',
            summary: typeof o['summary'] === 'string' ? o['summary'] : '',
          };
        }).filter((v): v is { url: string; title: string; summary: string } => v !== null)
      : [];

    return c.json({
      label: row.label,
      persona: typeof payload['persona'] === 'string' ? payload['persona'] : '',
      one_liner: typeof payload['one_liner'] === 'string' ? payload['one_liner'] : '',
      emoji: typeof payload['emoji'] === 'string' ? payload['emoji'] : '',
      accent_color:
        typeof payload['accent_color'] === 'string' ? payload['accent_color'] : '',
      rule_count: rules.length,
      ingested_url_summaries: ingestedSummaries,
      shared_triggers: sharedTriggers,
    });
  });

  return app;
}

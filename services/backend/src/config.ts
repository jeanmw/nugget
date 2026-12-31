import { config as loadDotenv } from 'dotenv';
import { z } from 'zod';

loadDotenv();

const ConfigSchema = z.object({
  PORT: z.coerce.number().int().positive().default(8787),
  // Network interface to listen on. Unset in development means loopback
  // only, which is what makes local mode (see isLocalMode) safe.
  BIND_HOST: z.string().optional(),
  // Convenience for local use: stored as the anthropic provider key at boot.
  ANTHROPIC_API_KEY: z.string().optional(),
  DATABASE_URL: z.string().min(1).default('./data/discovery.db'),
  SESSION_SECRET: z
    .string()
    .min(32, 'SESSION_SECRET must be at least 32 characters. Generate one with: node -e "console.log(require(\'crypto\').randomBytes(48).toString(\'base64\'))"'),
  ARTIFACT_ENCRYPTION_KEY: z
    .string()
    .min(1, 'ARTIFACT_ENCRYPTION_KEY is required. Generate a base64 32-byte key with: node -e "console.log(require(\'crypto\').randomBytes(32).toString(\'base64\'))"'),
  ADMIN_TOKEN: z
    .string()
    .min(24, 'ADMIN_TOKEN must be at least 24 characters. Generate one with: node -e "console.log(require(\'crypto\').randomBytes(32).toString(\'base64url\'))"'),
  // When set (≥32 chars), the proxy enforces an HMAC-signed envelope
  // on every /v1/proxy/* call. Same secret is baked into desktop
  // builds via NUGGET_PROXY_SECRET at compile time. When unset,
  // proxy calls are accepted unsigned (dev + dogfood mode).
  NUGGET_PROXY_SECRET: z.string().min(32).optional(),
  // Dedicated Deepgram key the /v1/deepgram/token endpoint mints
  // short-lived grant tokens from. Must be a Member-or-higher key (the
  // grant endpoint rejects Default/usage-only keys). Kept separate from
  // the provider_keys 'deepgram' key that the legacy /deepgram/key
  // endpoint serves, so the granting key never leaves the backend even
  // mid-rollout. Optional — when unset, /token returns 503 and nothing
  // else is affected.
  DEEPGRAM_GRANT_KEY: z.string().optional(),
  SPEECHMATICS_API_KEY: z.string().optional(),
  RESEND_API_KEY: z.string().optional(),
  // Google Calendar OAuth (optional integration). CLIENT_ID +
  // CLIENT_SECRET + TOKEN_ENCRYPTION_KEY must ALL be set for the
  // /v1/integrations/google/* routes to activate; unset → routes return
  // 501 not_configured and the feature is simply off (local dev boots
  // without them). REDIRECT_URL defaults to local; override when deployed.
  GOOGLE_OAUTH_CLIENT_ID: z.string().optional(),
  GOOGLE_OAUTH_CLIENT_SECRET: z.string().optional(),
  GOOGLE_OAUTH_REDIRECT_URL: z
    .string()
    .url()
    .default('http://localhost:8787/v1/integrations/google/callback'),
  // Dedicated base64 32-byte key encrypting stored Google refresh tokens,
  // kept SEPARATE from ARTIFACT_ENCRYPTION_KEY (key separation — an
  // artifact-key compromise must not also expose calendar access).
  GOOGLE_TOKEN_ENCRYPTION_KEY: z.string().optional(),
  FROM_EMAIL: z.string().email().default('invites@nugget.example'),
  APP_BASE_URL: z.string().url().default('http://localhost:1420'),
  WEB_BASE_URL: z.string().url().default('http://localhost:8787'),
  MAGIC_LINK_TTL_MINUTES: z.coerce.number().int().positive().default(15),
  INVITE_TOKEN_TTL_HOURS: z.coerce.number().int().positive().default(168),
  NODE_ENV: z.enum(['development', 'production', 'test']).default('development'),
});

export type Config = z.infer<typeof ConfigSchema>;

/// One person running the backend for themselves on their own machine. No
/// activation is needed, because only that machine can reach the server.
export function isLocalMode(cfg: Config): boolean {
  return cfg.NODE_ENV === 'development' && !cfg.BIND_HOST;
}

export function loadConfig(): Config {
  const parsed = ConfigSchema.safeParse(process.env);
  if (!parsed.success) {
    const issues = parsed.error.issues
      .map((i) => `  - ${i.path.join('.') || '(root)'}: ${i.message}`)
      .join('\n');
    throw new Error(`Invalid backend configuration:\n${issues}`);
  }

  const cfg = parsed.data;

  const keyBytes = Buffer.from(cfg.ARTIFACT_ENCRYPTION_KEY, 'base64');
  if (keyBytes.length !== 32) {
    throw new Error(
      `ARTIFACT_ENCRYPTION_KEY must decode to exactly 32 bytes (got ${keyBytes.length}). Generate with: node -e "console.log(require('crypto').randomBytes(32).toString('base64'))"`,
    );
  }

  if (cfg.GOOGLE_TOKEN_ENCRYPTION_KEY) {
    const gk = Buffer.from(cfg.GOOGLE_TOKEN_ENCRYPTION_KEY, 'base64');
    if (gk.length !== 32) {
      throw new Error(
        `GOOGLE_TOKEN_ENCRYPTION_KEY must decode to exactly 32 bytes (got ${gk.length}). Generate with: node -e "console.log(require('crypto').randomBytes(32).toString('base64'))"`,
      );
    }
  }

  // Fail fast on a half-configured Google integration rather than
  // silently 501-ing at request time.
  const googleParts = [
    cfg.GOOGLE_OAUTH_CLIENT_ID,
    cfg.GOOGLE_OAUTH_CLIENT_SECRET,
    cfg.GOOGLE_TOKEN_ENCRYPTION_KEY,
  ].filter(Boolean).length;
  if (googleParts > 0 && googleParts < 3) {
    throw new Error(
      'Google Calendar integration is partially configured: set all of GOOGLE_OAUTH_CLIENT_ID, GOOGLE_OAUTH_CLIENT_SECRET, and GOOGLE_TOKEN_ENCRYPTION_KEY, or none.',
    );
  }

  return cfg;
}

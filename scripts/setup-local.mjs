#!/usr/bin/env node
// One-time bootstrap for running the full stack locally.
//
//   pnpm setup:local
//
// Generates required secrets, writes them into:
//   - services/backend/.env       (backend boot config)
//   - apps/desktop/.env.local     (desktop dev config; loaded by `pnpm dev:local`)
//
// Idempotent: re-running with both files in place does nothing destructive,
// it just prints next-steps again.

import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const BACKEND_ENV       = resolve(ROOT, 'services/backend/.env');
const BACKEND_EXAMPLE   = resolve(ROOT, 'services/backend/.env.example');
const DESKTOP_ENV_LOCAL = resolve(ROOT, 'apps/desktop/.env.local');
const DESKTOP_EXAMPLE   = resolve(ROOT, 'apps/desktop/.env.local.example');

const C = {
  dim:    (s) => `\x1b[2m${s}\x1b[0m`,
  green:  (s) => `\x1b[32m${s}\x1b[0m`,
  yellow: (s) => `\x1b[33m${s}\x1b[0m`,
  cyan:   (s) => `\x1b[36m${s}\x1b[0m`,
  bold:   (s) => `\x1b[1m${s}\x1b[0m`,
};

function log(line = '')      { process.stdout.write(line + '\n'); }
function header(line)        { log('\n' + C.bold(C.cyan(line))); }

function generateSecrets() {
  return {
    SESSION_SECRET:           randomBytes(48).toString('base64'),
    ARTIFACT_ENCRYPTION_KEY:  randomBytes(32).toString('base64'),
    ADMIN_TOKEN:              randomBytes(32).toString('base64url'),
  };
}

// Substitute generated values into the example file's `KEY=` lines.
// Appends any missing keys at the end (handles a stale .env.example).
function fillTemplate(templateText, secrets) {
  let text = templateText;
  const filled = new Set();
  for (const [key, value] of Object.entries(secrets)) {
    const re = new RegExp(`^${key}=.*$`, 'm');
    if (re.test(text)) {
      text = text.replace(re, `${key}=${value}`);
      filled.add(key);
    }
  }
  const missing = Object.entries(secrets).filter(([k]) => !filled.has(k));
  if (missing.length) {
    text += '\n\n# Added by `pnpm setup:local`\n';
    for (const [key, value] of missing) text += `${key}=${value}\n`;
  }
  return text;
}

function ensureBackendEnv() {
  if (existsSync(BACKEND_ENV)) {
    log(C.dim('• services/backend/.env already exists — leaving it alone.'));
    // Try to pull ADMIN_TOKEN out so we can print it for the next-steps section.
    const existing = readFileSync(BACKEND_ENV, 'utf-8');
    const match = existing.match(/^ADMIN_TOKEN=(.+)$/m);
    return { adminToken: match?.[1]?.trim() ?? null, created: false };
  }
  if (!existsSync(BACKEND_EXAMPLE)) {
    log(C.yellow(`! ${BACKEND_EXAMPLE} not found — can't bootstrap backend env.`));
    process.exit(1);
  }
  const secrets = generateSecrets();
  const template = readFileSync(BACKEND_EXAMPLE, 'utf-8');
  const filled = fillTemplate(template, secrets);
  mkdirSync(dirname(BACKEND_ENV), { recursive: true });
  writeFileSync(BACKEND_ENV, filled, { mode: 0o600 });
  log(C.green('✓ Wrote services/backend/.env with generated secrets.'));
  return { adminToken: secrets.ADMIN_TOKEN, created: true };
}

function ensureDesktopEnvLocal() {
  if (existsSync(DESKTOP_ENV_LOCAL)) {
    log(C.dim('• apps/desktop/.env.local already exists — leaving it alone.'));
    return false;
  }
  if (!existsSync(DESKTOP_EXAMPLE)) {
    log(C.yellow(`! ${DESKTOP_EXAMPLE} not found — can't bootstrap desktop env.`));
    process.exit(1);
  }
  const template = readFileSync(DESKTOP_EXAMPLE, 'utf-8');
  writeFileSync(DESKTOP_ENV_LOCAL, template, { mode: 0o600 });
  log(C.green('✓ Wrote apps/desktop/.env.local (pointed at http://localhost:8787).'));
  return true;
}

function printNextSteps({ adminToken, anythingCreated }) {
  header('Next steps');

  log('1. Add your two API keys at the top of services/backend/.env:');
  log('     ANTHROPIC_API_KEY   from https://console.anthropic.com/');
  log('     DEEPGRAM_GRANT_KEY  from https://console.deepgram.com/ (Member role or higher)');
  log('');
  log('2. Start the backend in one terminal:');
  log(C.cyan('     pnpm backend:dev'));
  log('');
  log('3. In a second terminal, build an app to install:');
  log(C.cyan('     pnpm build:local'));
  log('   or run it with live reload:');
  log(C.cyan('     pnpm dev:local'));
  log('');
  if (adminToken) {
    log(C.dim('Optional admin UI: http://localhost:8787/admin/login'));
    log(C.dim(`  token: ${adminToken} (saved in services/backend/.env)`));
    log('');
  }

  if (anythingCreated) {
    log(C.dim('More detail: docs/DEVELOPMENT.md → Running the app'));
  } else {
    log(C.dim('Looks like you\'re already set up. Just `pnpm backend:dev` + `pnpm dev:local`.'));
  }
}

header('Nugget local setup');
const { adminToken, created: backendCreated } = ensureBackendEnv();
const desktopCreated = ensureDesktopEnvLocal();
printNextSteps({ adminToken, anythingCreated: backendCreated || desktopCreated });

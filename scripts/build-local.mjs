#!/usr/bin/env node
// Builds an installable app that talks to your own backend.
//
//   pnpm build:local
//
// Why not `pnpm build`: that is the official release path. It needs the
// project's updater signing key. This build does not, and it reads the
// backend address from apps/desktop/.env.local.

import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const ENV_LOCAL = resolve(ROOT, 'apps/desktop/.env.local');

if (!existsSync(ENV_LOCAL)) {
  console.error('Missing apps/desktop/.env.local. Run `pnpm setup:local` once to create it.');
  process.exit(1);
}

for (const raw of readFileSync(ENV_LOCAL, 'utf-8').split('\n')) {
  const line = raw.trim();
  if (!line || line.startsWith('#')) continue;
  const eq = line.indexOf('=');
  if (eq === -1) continue;
  const key = line.slice(0, eq).trim();
  const value = line.slice(eq + 1).trim().replace(/^["']|["']$/g, '');
  if (process.env[key] === undefined) process.env[key] = value;
}

if (!process.env.NUGGET_TELEMETRY_URL) {
  console.error('NUGGET_TELEMETRY_URL is not set in apps/desktop/.env.local, so the app would have no backend of yours to use.');
  process.exit(1);
}

// A file rather than inline JSON: Windows shells mangle the quotes.
const configDir = mkdtempSync(join(tmpdir(), 'nugget-build-'));
const configPath = join(configDir, 'tauri.local.json');
writeFileSync(
  configPath,
  JSON.stringify({
    bundle: { createUpdaterArtifacts: false },
    plugins: { updater: { endpoints: [] } },
  }),
);

const bundle = process.platform === 'darwin' ? 'app' : 'nsis';
const child = spawn(
  'pnpm',
  ['--filter', '@nugget/desktop', 'build', '--bundles', bundle, '--config', `"${configPath}"`],
  { stdio: 'inherit', env: process.env, shell: true, cwd: ROOT },
);

child.on('exit', (code, signal) => {
  rmSync(configDir, { recursive: true, force: true });
  if (signal) process.kill(process.pid, signal);
  else process.exit(code ?? 0);
});

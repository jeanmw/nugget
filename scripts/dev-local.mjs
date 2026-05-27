#!/usr/bin/env node
// Runs `tauri dev` with env vars from apps/desktop/.env.local in scope.
//
//   pnpm dev:local
//
// Why this exists: NUGGET_TELEMETRY_URL is read by Rust at COMPILE time, so it
// has to be present in the process env before cargo runs. .env.local is the
// canonical local config. We load it here, spawn pnpm's filtered dev command,
// and pass the inherited env through.

import { spawn } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const ENV_LOCAL = resolve(ROOT, 'apps/desktop/.env.local');

if (!existsSync(ENV_LOCAL)) {
  console.error(`\x1b[33mMissing\x1b[0m apps/desktop/.env.local`);
  console.error(`Run \x1b[36mpnpm setup:local\x1b[0m once to create it.`);
  process.exit(1);
}

// Parse simple KEY=VALUE lines (skip blanks + comments, strip surrounding quotes).
for (const raw of readFileSync(ENV_LOCAL, 'utf-8').split('\n')) {
  const line = raw.trim();
  if (!line || line.startsWith('#')) continue;
  const eq = line.indexOf('=');
  if (eq === -1) continue;
  const key = line.slice(0, eq).trim();
  const value = line.slice(eq + 1).trim().replace(/^["']|["']$/g, '');
  // Don't override values already in the process env — lets people one-off
  // overrides: `NUGGET_PROXY_SECRET=... pnpm dev:local`
  if (process.env[key] === undefined) process.env[key] = value;
}

const child = spawn('pnpm', ['--filter', '@nugget/desktop', 'dev'], {
  stdio: 'inherit',
  env: process.env,
  shell: true,
  cwd: ROOT,
});

child.on('exit', (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  else process.exit(code ?? 0);
});

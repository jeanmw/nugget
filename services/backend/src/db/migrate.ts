import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { DB } from './index.js';
import { openDb } from './index.js';
import { loadConfig } from '../config.js';

const __dirname = dirname(fileURLToPath(import.meta.url));

function migrationsDir(): string {
  // Source layout: src/db/migrate.ts  → ../../migrations
  // Built layout:  dist/db/migrate.js → ../../migrations
  return resolve(__dirname, '..', '..', 'migrations');
}

export function runMigrations(db: DB): { applied: string[] } {
  db.exec(`
    CREATE TABLE IF NOT EXISTS _migrations (
      name TEXT PRIMARY KEY,
      applied_at INTEGER NOT NULL
    );
  `);

  const dir = migrationsDir();
  const files = readdirSync(dir)
    .filter((f) => f.endsWith('.sql'))
    .sort();

  const applied: string[] = [];
  const already = new Set<string>(
    db.prepare('SELECT name FROM _migrations').all().map((r) => (r as { name: string }).name),
  );

  const record = db.prepare('INSERT INTO _migrations (name, applied_at) VALUES (?, ?)');

  for (const file of files) {
    if (already.has(file)) continue;
    const sql = readFileSync(join(dir, file), 'utf8');
    const tx = db.transaction(() => {
      db.exec(sql);
      record.run(file, Date.now());
    });
    tx();
    applied.push(file);
  }

  return { applied };
}

async function main(): Promise<void> {
  const cfg = loadConfig();
  const db = openDb({ url: cfg.DATABASE_URL });
  const { applied } = runMigrations(db);
  if (applied.length === 0) {
    // eslint-disable-next-line no-console
    console.warn('[migrate] no pending migrations');
  } else {
    // eslint-disable-next-line no-console
    console.warn(`[migrate] applied: ${applied.join(', ')}`);
  }
  db.close();
}

// Run only when invoked directly, not when imported.
const invokedDirectly =
  process.argv[1] !== undefined &&
  fileURLToPath(import.meta.url) === resolve(process.argv[1]);
if (invokedDirectly) {
  main().catch((err) => {
    // eslint-disable-next-line no-console
    console.error('[migrate] failed:', err);
    process.exit(1);
  });
}

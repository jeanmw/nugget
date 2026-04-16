import Database from 'better-sqlite3';
import { mkdirSync } from 'node:fs';
import { dirname, isAbsolute, resolve } from 'node:path';

export type DB = Database.Database;

export interface OpenDbOptions {
  url: string;
  readonly?: boolean;
}

export function openDb(opts: OpenDbOptions): DB {
  const { url, readonly = false } = opts;

  const isMemory = url === ':memory:';
  let filePath = url;
  if (!isMemory) {
    filePath = isAbsolute(url) ? url : resolve(process.cwd(), url);
    mkdirSync(dirname(filePath), { recursive: true });
  }

  const db = new Database(filePath, { readonly });
  if (!isMemory) {
    db.pragma('journal_mode = WAL');
  }
  db.pragma('foreign_keys = ON');
  db.pragma('synchronous = NORMAL');
  return db;
}

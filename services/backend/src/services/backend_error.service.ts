import type { DB } from '../db/index.js';
import { generateId } from '../lib/crypto.js';

export interface BackendErrorRecord {
  id: string;
  serverTs: number;
  method: string;
  path: string;
  status: number;
  errClass: string;
  errMessage: string;
  errStack: string | null;
  installId: string | null;
}

export interface RecordErrorInput {
  method: string;
  path: string;
  status: number;
  err: unknown;
  installId?: string | null;
}

export interface BackendErrorService {
  record(input: RecordErrorInput): void;
  recent(limit: number): BackendErrorRecord[];
  countSince(sinceMs: number): number;
}

const MAX_MESSAGE_LEN = 500;
const MAX_STACK_LEN = 4_000;
/// Retention cap. With ~1 error/min we'd hit this in ~7 days; a sustained
/// outage with 100/min would still take ~70 minutes to fill. The trim runs
/// inline on insert (cheap on SQLite with the index) so the table stays
/// bounded without a cron.
const MAX_ROWS = 10_000;

export function createBackendErrorService(db: DB): BackendErrorService {
  const insert = db.prepare(
    `INSERT INTO backend_errors
       (id, server_ts, method, path, status, err_class, err_message, err_stack, install_id)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
  );

  const trim = db.prepare(
    `DELETE FROM backend_errors
     WHERE id IN (
       SELECT id FROM backend_errors
       ORDER BY server_ts ASC
       LIMIT MAX(0, (SELECT COUNT(*) FROM backend_errors) - ?)
     )`,
  );

  const selectRecent = db.prepare(
    `SELECT id, server_ts, method, path, status, err_class, err_message, err_stack, install_id
     FROM backend_errors
     ORDER BY server_ts DESC
     LIMIT ?`,
  );

  const countSince = db.prepare(
    `SELECT COUNT(*) AS n FROM backend_errors WHERE server_ts >= ?`,
  );

  return {
    record({ method, path, status, err, installId }) {
      const e = err as { name?: string; message?: string; stack?: string; constructor?: { name?: string } } | null;
      const errClass = e?.name || e?.constructor?.name || 'Error';
      const rawMessage = typeof e?.message === 'string' ? e.message : String(err ?? '');
      const errMessage = rawMessage.slice(0, MAX_MESSAGE_LEN);
      const errStack = typeof e?.stack === 'string' ? e.stack.slice(0, MAX_STACK_LEN) : null;

      try {
        insert.run(
          generateId('err'),
          Date.now(),
          method,
          path,
          status,
          errClass,
          errMessage,
          errStack,
          installId ?? null,
        );
        trim.run(MAX_ROWS);
      } catch {
        // Never throw from the error recorder — the request is already
        // failing and we don't want to mask the original error or trip
        // a recursive onError loop.
      }
    },

    recent(limit) {
      const rows = selectRecent.all(limit) as Array<{
        id: string;
        server_ts: number;
        method: string;
        path: string;
        status: number;
        err_class: string;
        err_message: string;
        err_stack: string | null;
        install_id: string | null;
      }>;
      return rows.map((r) => ({
        id: r.id,
        serverTs: r.server_ts,
        method: r.method,
        path: r.path,
        status: r.status,
        errClass: r.err_class,
        errMessage: r.err_message,
        errStack: r.err_stack,
        installId: r.install_id,
      }));
    },

    countSince(sinceMs) {
      const row = countSince.get(sinceMs) as { n: number } | undefined;
      return row?.n ?? 0;
    },
  };
}

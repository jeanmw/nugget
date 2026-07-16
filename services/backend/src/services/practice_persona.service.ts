import { randomUUID } from 'node:crypto';
import type { DB } from '../db/index.js';

export interface PracticePersonaRow {
  id: string;
  install_id: string;
  label: string;
  payload: unknown;
  version: number;
  created_at: number;
  updated_at: number;
}

interface RawRow {
  id: string;
  install_id: string;
  label: string;
  payload: string;
  version: number;
  created_at: number;
  updated_at: number;
  deleted_at: number | null;
}

export interface CreatePracticePersonaInput {
  id?: string;
  label: string;
  payload: unknown;
}

export interface UpdatePracticePersonaInput {
  label?: string;
  payload?: unknown;
}

export interface PracticePersonaService {
  list(installId: string): PracticePersonaRow[];
  get(installId: string, id: string): PracticePersonaRow | null;
  create(installId: string, input: CreatePracticePersonaInput): PracticePersonaRow;
  update(
    installId: string,
    id: string,
    input: UpdatePracticePersonaInput,
  ): PracticePersonaRow | null;
  remove(installId: string, id: string): boolean;

  /// Soft-deleted personas still within the restore window, newest
  /// first. Backs the "recently deleted" restore affordance.
  listDeleted(installId: string): PracticePersonaRow[];

  /// Undo a soft-delete within the restore window. Returns the restored
  /// row, or null if it's unknown, not owned, or aged out.
  restore(installId: string, id: string): PracticePersonaRow | null;
}

/// How long a deleted persona can be brought back. Matches nothing else
/// in particular — long enough that "oops" is always recoverable.
const RESTORE_WINDOW_MS = 30 * 24 * 60 * 60 * 1000;

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return (
    typeof value === 'object' &&
    value !== null &&
    !Array.isArray(value) &&
    Object.getPrototypeOf(value) === Object.prototype
  );
}

function assertJsonObject(payload: unknown): void {
  if (!isPlainObject(payload)) {
    throw new Error('payload must be a JSON object');
  }
}

function parsePayload(id: string, raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    throw new Error(`practice_persona row ${id} has invalid JSON payload`);
  }
}

function rowToPersona(row: RawRow): PracticePersonaRow {
  return {
    id: row.id,
    install_id: row.install_id,
    label: row.label,
    payload: parsePayload(row.id, row.payload),
    version: row.version,
    created_at: row.created_at,
    updated_at: row.updated_at,
  };
}

export function createPracticePersonaService(db: DB): PracticePersonaService {
  function fetchActive(installId: string, id: string): RawRow | undefined {
    return db
      .prepare<[string, string], RawRow>(
        `SELECT * FROM practice_personas
          WHERE id = ? AND install_id = ? AND deleted_at IS NULL`,
      )
      .get(id, installId);
  }

  return {
    list(installId) {
      const raws = db
        .prepare<[string], RawRow>(
          `SELECT * FROM practice_personas
            WHERE install_id = ? AND deleted_at IS NULL
            ORDER BY created_at ASC`,
        )
        .all(installId);
      return raws.map(rowToPersona);
    },

    get(installId, id) {
      const row = fetchActive(installId, id);
      return row ? rowToPersona(row) : null;
    },

    create(installId, input) {
      assertJsonObject(input.payload);
      const label = input.label.trim();
      if (label.length === 0) throw new Error('label cannot be empty');

      const id = input.id ?? `pp_${randomUUID().replace(/-/g, '')}`;
      const now = Date.now();

      db.prepare(
        `INSERT INTO practice_personas
           (id, install_id, label, payload, version, created_at, updated_at)
         VALUES (?, ?, ?, ?, 1, ?, ?)`,
      ).run(id, installId, label, JSON.stringify(input.payload), now, now);

      const fresh = fetchActive(installId, id);
      if (!fresh) throw new Error('practice_persona vanished after insert');
      return rowToPersona(fresh);
    },

    update(installId, id, input) {
      const current = fetchActive(installId, id);
      if (!current) return null;

      const nextLabel = input.label !== undefined ? input.label.trim() : current.label;
      if (nextLabel.length === 0) throw new Error('label cannot be empty');

      let nextPayloadJson = current.payload;
      if (input.payload !== undefined) {
        assertJsonObject(input.payload);
        nextPayloadJson = JSON.stringify(input.payload);
      }

      const now = Date.now();
      db.prepare(
        `UPDATE practice_personas
            SET label = ?,
                payload = ?,
                version = version + 1,
                updated_at = ?
          WHERE id = ? AND install_id = ?`,
      ).run(nextLabel, nextPayloadJson, now, id, installId);

      const fresh = fetchActive(installId, id);
      return fresh ? rowToPersona(fresh) : null;
    },

    remove(installId, id) {
      const result = db
        .prepare(
          `UPDATE practice_personas
              SET deleted_at = ?
            WHERE id = ? AND install_id = ? AND deleted_at IS NULL`,
        )
        .run(Date.now(), id, installId);
      return result.changes > 0;
    },

    listDeleted(installId) {
      const cutoff = Date.now() - RESTORE_WINDOW_MS;
      const raws = db
        .prepare<[string, number], RawRow>(
          `SELECT * FROM practice_personas
            WHERE install_id = ? AND deleted_at IS NOT NULL AND deleted_at > ?
            ORDER BY deleted_at DESC`,
        )
        .all(installId, cutoff);
      return raws.map(rowToPersona);
    },

    restore(installId, id) {
      const cutoff = Date.now() - RESTORE_WINDOW_MS;
      const now = Date.now();
      db.prepare(
        `UPDATE practice_personas
            SET deleted_at = NULL, updated_at = ?
          WHERE id = ? AND install_id = ? AND deleted_at IS NOT NULL AND deleted_at > ?`,
      ).run(now, id, installId, cutoff);
      return fetchActive(installId, id) ? rowToPersona(fetchActive(installId, id)!) : null;
    },
  };
}

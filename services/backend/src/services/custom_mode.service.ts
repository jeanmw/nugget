import { randomUUID } from 'node:crypto';
import type { DB } from '../db/index.js';

export interface CustomModeRow {
  id: string;
  install_id: string;
  slug: string;
  label: string;
  payload: unknown;
  version: number;
  created_at: number;
  updated_at: number;
}

interface RawRow {
  id: string;
  install_id: string;
  slug: string;
  label: string;
  payload: string;
  version: number;
  created_at: number;
  updated_at: number;
}

export interface CreateCustomModeInput {
  id?: string;
  slug: string;
  label: string;
  payload: unknown;
}

export interface UpdateCustomModeInput {
  label?: string;
  slug?: string;
  payload?: unknown;
}

export interface CustomModeService {
  list(installId: string): CustomModeRow[];
  get(installId: string, id: string): CustomModeRow | null;
  create(installId: string, input: CreateCustomModeInput): CustomModeRow;
  update(installId: string, id: string, input: UpdateCustomModeInput): CustomModeRow | null;
  remove(installId: string, id: string): boolean;
}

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

function rowToCustomMode(row: RawRow): CustomModeRow {
  let payload: unknown;
  try {
    payload = JSON.parse(row.payload);
  } catch {
    // A malformed payload row would be a corruption; surface it loudly
    // rather than letting the caller see opaque garbage.
    throw new Error(`custom_mode row ${row.id} has invalid JSON payload`);
  }
  return {
    id: row.id,
    install_id: row.install_id,
    slug: row.slug,
    label: row.label,
    payload,
    version: row.version,
    created_at: row.created_at,
    updated_at: row.updated_at,
  };
}

export function createCustomModeService(db: DB): CustomModeService {
  function slugTaken(installId: string, slug: string, excludeId: string | null): boolean {
    const row = db
      .prepare<[string, string, string], { c: number }>(
        `SELECT COUNT(*) AS c FROM custom_modes
          WHERE install_id = ? AND slug = ? AND deleted_at IS NULL AND id <> ?`,
      )
      .get(installId, slug, excludeId ?? '');
    return (row?.c ?? 0) > 0;
  }

  function uniqueSlug(installId: string, desired: string, excludeId: string | null): string {
    if (!slugTaken(installId, desired, excludeId)) return desired;
    for (let n = 2; n < 10_000; n++) {
      const candidate = `${desired}-${n}`;
      if (!slugTaken(installId, candidate, excludeId)) return candidate;
    }
    throw new Error('uniqueSlug: counter exhausted');
  }

  function fetchActive(installId: string, id: string): RawRow | undefined {
    return db
      .prepare<[string, string], RawRow>(
        `SELECT * FROM custom_modes
          WHERE id = ? AND install_id = ? AND deleted_at IS NULL`,
      )
      .get(id, installId);
  }

  return {
    list(installId) {
      return db
        .prepare<[string], RawRow>(
          `SELECT * FROM custom_modes
            WHERE install_id = ? AND deleted_at IS NULL
            ORDER BY created_at ASC`,
        )
        .all(installId)
        .map(rowToCustomMode);
    },

    get(installId, id) {
      const row = fetchActive(installId, id);
      return row ? rowToCustomMode(row) : null;
    },

    create(installId, input) {
      assertJsonObject(input.payload);
      const rawSlug = input.slug.trim();
      const label = input.label.trim();
      if (rawSlug.length === 0) throw new Error('slug cannot be empty');
      if (label.length === 0) throw new Error('label cannot be empty');

      const id = input.id ?? `cm_${randomUUID().replace(/-/g, '')}`;
      const slug = uniqueSlug(installId, rawSlug, null);
      const now = Date.now();
      const serialized = JSON.stringify(input.payload);

      db.prepare(
        `INSERT INTO custom_modes
           (id, install_id, slug, label, payload, version, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 1, ?, ?)`,
      ).run(id, installId, slug, label, serialized, now, now);

      const fresh = fetchActive(installId, id);
      if (!fresh) throw new Error('custom_mode vanished after insert');
      return rowToCustomMode(fresh);
    },

    update(installId, id, input) {
      const current = fetchActive(installId, id);
      if (!current) return null;

      const nextLabel = input.label !== undefined ? input.label.trim() : current.label;
      if (nextLabel.length === 0) throw new Error('label cannot be empty');

      let nextSlug = current.slug;
      if (input.slug !== undefined) {
        const desired = input.slug.trim();
        if (desired.length === 0) throw new Error('slug cannot be empty');
        nextSlug = desired === current.slug ? current.slug : uniqueSlug(installId, desired, id);
      }

      let nextPayloadJson = current.payload;
      if (input.payload !== undefined) {
        assertJsonObject(input.payload);
        nextPayloadJson = JSON.stringify(input.payload);
      }

      const now = Date.now();
      db.prepare(
        `UPDATE custom_modes
            SET label = ?,
                slug = ?,
                payload = ?,
                version = version + 1,
                updated_at = ?
          WHERE id = ? AND install_id = ?`,
      ).run(nextLabel, nextSlug, nextPayloadJson, now, id, installId);

      const fresh = fetchActive(installId, id);
      return fresh ? rowToCustomMode(fresh) : null;
    },

    remove(installId, id) {
      const result = db
        .prepare(
          `UPDATE custom_modes
              SET deleted_at = ?
            WHERE id = ? AND install_id = ? AND deleted_at IS NULL`,
        )
        .run(Date.now(), id, installId);
      return result.changes > 0;
    },
  };
}

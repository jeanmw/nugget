import { randomBytes, randomUUID } from 'node:crypto';
import type { DB } from '../db/index.js';

export type SubscriptionStatus = 'active' | 'revoked' | 'author_deleted' | 'orphan';

export interface CustomModeRow {
  id: string;
  install_id: string;
  slug: string;
  label: string;
  payload: unknown;
  version: number;
  created_at: number;
  updated_at: number;
  share_token: string | null;
  share_created_at: number | null;
  share_revoked_at: number | null;
  subscribed_to_mode_id: string | null;
  subscribed_at: number | null;
  detached_at: number | null;
}

export interface HydratedCustomMode extends CustomModeRow {
  subscription_status?: SubscriptionStatus;
  effective_payload: unknown;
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
  share_token: string | null;
  share_created_at: number | null;
  share_revoked_at: number | null;
  subscribed_to_mode_id: string | null;
  subscribed_at: number | null;
  detached_at: number | null;
  deleted_at: number | null;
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

export interface ShareTokenInfo {
  share_token: string;
  share_created_at: number;
}

export interface CustomModeService {
  list(installId: string): HydratedCustomMode[];
  get(installId: string, id: string): HydratedCustomMode | null;
  create(installId: string, input: CreateCustomModeInput): CustomModeRow;
  update(installId: string, id: string, input: UpdateCustomModeInput): CustomModeRow | null;
  remove(installId: string, id: string): boolean;

  /// Mint or return the existing share token for an author-owned mode.
  /// Returns null when the row is missing, soft-deleted, not owned by
  /// `installId`, or is itself a subscriber row.
  createShareToken(installId: string, id: string): ShareTokenInfo | null;

  /// Mark an existing share token as revoked. Idempotent: returns true
  /// if there was an active share to revoke, false otherwise. The
  /// `share_token` value is preserved so we can distinguish "never
  /// shared" from "was shared, now revoked".
  revokeShareToken(installId: string, id: string): boolean;

  /// Look up the author row that owns this share token. Returns null
  /// if the token is unknown, revoked, or the row is soft-deleted.
  findByShareToken(shareToken: string): CustomModeRow | null;

  /// Subscribe `installId` to the author's mode identified by share
  /// token. Idempotent — if a non-detached, non-deleted subscription
  /// already exists, returns it unchanged.
  subscribe(
    installId: string,
    shareToken: string,
  ):
    | { ok: true; row: CustomModeRow }
    | { ok: false; reason: 'not_found' | 'cannot_subscribe_to_own_mode' };

  /// Detach the caller's subscription, snapshotting the author's
  /// current payload (or keeping the cached one if the author is no
  /// longer reachable). Returns null when the row is missing, not
  /// owned by `installId`, not a subscription, or already detached.
  detach(installId: string, id: string): CustomModeRow | null;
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

function parsePayload(id: string, raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    throw new Error(`custom_mode row ${id} has invalid JSON payload`);
  }
}

function rowToCustomMode(row: RawRow): CustomModeRow {
  return {
    id: row.id,
    install_id: row.install_id,
    slug: row.slug,
    label: row.label,
    payload: parsePayload(row.id, row.payload),
    version: row.version,
    created_at: row.created_at,
    updated_at: row.updated_at,
    share_token: row.share_token,
    share_created_at: row.share_created_at,
    share_revoked_at: row.share_revoked_at,
    subscribed_to_mode_id: row.subscribed_to_mode_id,
    subscribed_at: row.subscribed_at,
    detached_at: row.detached_at,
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

  function fetchAuthorById(id: string): RawRow | undefined {
    return db
      .prepare<[string], RawRow>(`SELECT * FROM custom_modes WHERE id = ?`)
      .get(id);
  }

  function hydrate(row: CustomModeRow): HydratedCustomMode {
    if (row.subscribed_to_mode_id === null || row.detached_at !== null) {
      return { ...row, effective_payload: row.payload };
    }

    const author = fetchAuthorById(row.subscribed_to_mode_id);

    if (!author) {
      return {
        ...row,
        effective_payload: row.payload,
        subscription_status: 'orphan',
      };
    }
    if (author.deleted_at !== null) {
      return {
        ...row,
        effective_payload: row.payload,
        subscription_status: 'author_deleted',
      };
    }
    if (author.share_revoked_at !== null) {
      return {
        ...row,
        effective_payload: row.payload,
        subscription_status: 'revoked',
      };
    }

    const upstreamPayload = parsePayload(author.id, author.payload);
    // Side-effect: cache the latest upstream payload onto the subscriber
    // row. Keeps the subscription functional after the author later
    // revokes/deletes (subscriber falls back to the cached snapshot).
    if (author.payload !== row.payload || author.label !== row.label) {
      const now = Date.now();
      db.prepare(
        `UPDATE custom_modes
            SET payload = ?, label = ?, updated_at = ?
          WHERE id = ?`,
      ).run(author.payload, author.label, now, row.id);
    }
    return {
      ...row,
      label: author.label,
      payload: upstreamPayload,
      effective_payload: upstreamPayload,
      subscription_status: 'active',
    };
  }

  return {
    list(installId) {
      const raws = db
        .prepare<[string], RawRow>(
          `SELECT * FROM custom_modes
            WHERE install_id = ? AND deleted_at IS NULL
            ORDER BY created_at ASC`,
        )
        .all(installId);
      return raws.map((r) => hydrate(rowToCustomMode(r)));
    },

    get(installId, id) {
      const row = fetchActive(installId, id);
      return row ? hydrate(rowToCustomMode(row)) : null;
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

    createShareToken(installId, id) {
      const row = fetchActive(installId, id);
      if (!row) return null;
      if (row.subscribed_to_mode_id !== null) return null;

      if (row.share_token && row.share_revoked_at === null) {
        return {
          share_token: row.share_token,
          share_created_at: row.share_created_at ?? row.created_at,
        };
      }

      const token = randomBytes(16).toString('base64url');
      const now = Date.now();
      db.prepare(
        `UPDATE custom_modes
            SET share_token = ?, share_created_at = ?, share_revoked_at = NULL
          WHERE id = ? AND install_id = ?`,
      ).run(token, now, id, installId);

      return { share_token: token, share_created_at: now };
    },

    revokeShareToken(installId, id) {
      const row = fetchActive(installId, id);
      if (!row || row.share_token === null || row.share_revoked_at !== null) return false;
      db.prepare(
        `UPDATE custom_modes
            SET share_revoked_at = ?
          WHERE id = ? AND install_id = ?`,
      ).run(Date.now(), id, installId);
      return true;
    },

    findByShareToken(shareToken) {
      const row = db
        .prepare<[string], RawRow>(
          `SELECT * FROM custom_modes
            WHERE share_token = ?
              AND share_revoked_at IS NULL
              AND deleted_at IS NULL`,
        )
        .get(shareToken);
      return row ? rowToCustomMode(row) : null;
    },

    subscribe(installId, shareToken) {
      const author = db
        .prepare<[string], RawRow>(
          `SELECT * FROM custom_modes
            WHERE share_token = ?
              AND share_revoked_at IS NULL
              AND deleted_at IS NULL`,
        )
        .get(shareToken);
      if (!author) return { ok: false, reason: 'not_found' };
      if (author.install_id === installId) {
        return { ok: false, reason: 'cannot_subscribe_to_own_mode' };
      }

      const existing = db
        .prepare<[string, string], RawRow>(
          `SELECT * FROM custom_modes
            WHERE install_id = ?
              AND subscribed_to_mode_id = ?
              AND detached_at IS NULL
              AND deleted_at IS NULL`,
        )
        .get(installId, author.id);
      if (existing) return { ok: true, row: rowToCustomMode(existing) };

      const authorPayload = parsePayload(author.id, author.payload);
      const payloadObj = isPlainObject(authorPayload) ? authorPayload : {};
      const desiredSlug =
        (typeof payloadObj['slug'] === 'string' && payloadObj['slug'].trim()) || author.slug;
      const slug = uniqueSlug(installId, desiredSlug.trim(), null);

      const id = `cm_${randomUUID().replace(/-/g, '')}`;
      const now = Date.now();

      db.prepare(
        `INSERT INTO custom_modes
           (id, install_id, slug, label, payload,
            subscribed_to_mode_id, subscribed_at,
            version, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, ?)`,
      ).run(id, installId, slug, author.label, author.payload, author.id, now, now, now);

      const fresh = fetchActive(installId, id);
      if (!fresh) throw new Error('custom_mode vanished after subscribe insert');
      return { ok: true, row: rowToCustomMode(fresh) };
    },

    detach(installId, id) {
      const current = fetchActive(installId, id);
      if (!current) return null;
      if (current.subscribed_to_mode_id === null || current.detached_at !== null) return null;

      let payloadJson = current.payload;
      let label = current.label;
      const author = fetchAuthorById(current.subscribed_to_mode_id);
      if (
        author &&
        author.deleted_at === null &&
        author.share_revoked_at === null
      ) {
        payloadJson = author.payload;
        label = author.label;
      }

      const now = Date.now();
      db.prepare(
        `UPDATE custom_modes
            SET detached_at = ?,
                subscribed_to_mode_id = NULL,
                payload = ?,
                label = ?,
                version = version + 1,
                updated_at = ?
          WHERE id = ? AND install_id = ?`,
      ).run(now, payloadJson, label, now, id, installId);

      const fresh = fetchActive(installId, id);
      return fresh ? rowToCustomMode(fresh) : null;
    },
  };
}

import type { DB } from '../db/index.js';

export type InstallStatus = 'active' | 'revoked';

export interface InstallAllowlistRow {
  install_id: string;
  status: InstallStatus;
  note: string | null;
  added_at: number;
  revoked_at: number | null;
}

export interface InstallEntry {
  installId: string;
  status: InstallStatus;
  note: string | null;
  addedAt: number;
  revokedAt: number | null;
}

export interface InstallService {
  /// Returns true when the install is on the allowlist with status =
  /// 'active'. Unknown installs and explicitly-revoked installs both
  /// return false. The proxy uses this as the gate.
  isAllowed(installId: string): boolean;

  /// True when no installs have ever been added — the proxy treats
  /// this as "allowlist disabled" and admits every well-formed
  /// install_id. Once the admin adds the first install, the gate
  /// flips to enforcing. Lets us deploy the gate code without
  /// locking out existing dogfood traffic.
  isEmpty(): boolean;

  /// Add (or re-activate) an install. Idempotent — re-adding an already
  /// active install just refreshes the note.
  add(installId: string, note: string | null): InstallEntry;

  /// Mark an install as revoked. Reason text is stored in `note`. The
  /// row stays in the table so we can audit revocations.
  revoke(installId: string, reason: string | null): InstallEntry | null;

  /// All entries, newest activity first.
  list(): InstallEntry[];

  /// Forget an install entirely. Use only for admin-side cleanup of
  /// test rows; revoke() is the right call for real-user revocation.
  remove(installId: string): boolean;
}

function rowToEntry(r: InstallAllowlistRow): InstallEntry {
  return {
    installId: r.install_id,
    status: r.status,
    note: r.note,
    addedAt: r.added_at,
    revokedAt: r.revoked_at,
  };
}

export function createInstallService(db: DB): InstallService {
  const allowedQuery = db.prepare<[string], { c: number }>(
    `SELECT COUNT(*) AS c FROM install_allowlist
     WHERE install_id = ? AND status = 'active'`,
  );
  const totalQuery = db.prepare<[], { c: number }>(
    `SELECT COUNT(*) AS c FROM install_allowlist`,
  );

  return {
    isAllowed(installId) {
      if (!installId) return false;
      const row = allowedQuery.get(installId);
      return (row?.c ?? 0) > 0;
    },

    isEmpty() {
      return (totalQuery.get()?.c ?? 0) === 0;
    },

    add(installId, note) {
      const now = Date.now();
      db.prepare(
        `INSERT INTO install_allowlist (install_id, status, note, added_at)
         VALUES (?, 'active', ?, ?)
         ON CONFLICT(install_id) DO UPDATE SET
           status = 'active',
           note = excluded.note,
           revoked_at = NULL`,
      ).run(installId, note ?? null, now);

      const fresh = db
        .prepare<[string], InstallAllowlistRow>(
          'SELECT * FROM install_allowlist WHERE install_id = ?',
        )
        .get(installId);
      if (!fresh) throw new Error('install vanished after upsert');
      return rowToEntry(fresh);
    },

    revoke(installId, reason) {
      const now = Date.now();
      const result = db
        .prepare(
          `UPDATE install_allowlist
              SET status = 'revoked',
                  revoked_at = ?,
                  note = COALESCE(?, note)
            WHERE install_id = ?`,
        )
        .run(now, reason, installId);
      if (result.changes === 0) return null;
      const fresh = db
        .prepare<[string], InstallAllowlistRow>(
          'SELECT * FROM install_allowlist WHERE install_id = ?',
        )
        .get(installId);
      return fresh ? rowToEntry(fresh) : null;
    },

    list() {
      return db
        .prepare<[], InstallAllowlistRow>(
          `SELECT * FROM install_allowlist
           ORDER BY COALESCE(revoked_at, added_at) DESC`,
        )
        .all()
        .map(rowToEntry);
    },

    remove(installId) {
      const r = db
        .prepare('DELETE FROM install_allowlist WHERE install_id = ?')
        .run(installId);
      return r.changes > 0;
    },
  };
}

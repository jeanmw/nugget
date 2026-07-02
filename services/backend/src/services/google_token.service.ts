import type { DB } from '../db/index.js';
import { open as sodiumOpen, seal } from '../lib/crypto.js';

/// Per-install Google OAuth refresh-token store for the Calendar
/// integration. Mirrors provider_key.service.ts (encrypt-at-rest via
/// seal/open) but keyed by install_id and using a DEDICATED master key
/// (GOOGLE_TOKEN_ENCRYPTION_KEY) so an artifact-key compromise can't also
/// expose calendar access. Only the refresh token is persisted; access
/// tokens are minted on demand upstream and never stored here. The
/// plaintext refresh token is never returned over HTTP — routes reveal it
/// in-process to mint an access token, exactly like the proxy reads
/// provider keys.

export interface GoogleTokenRow {
  install_id: string;
  nonce: Buffer;
  ciphertext: Buffer;
  scope: string | null;
  google_email: string | null;
  created_at: number;
  updated_at: number | null;
}

export interface GoogleConnection {
  connected: boolean;
  email: string | null;
  scope: string | null;
}

export interface GoogleTokenServiceDeps {
  db: DB;
  /// The dedicated GOOGLE_TOKEN_ENCRYPTION_KEY (32 bytes), NOT the shared
  /// artifact master key.
  masterKey: Buffer;
}

export interface GoogleTokenService {
  /// Insert or replace the encrypted refresh token for an install. Scope
  /// and email are carried through for the status surface; existing values
  /// are preserved when a caller omits them (a token refresh doesn't
  /// re-supply the granted email).
  store(
    installId: string,
    refreshToken: string,
    meta?: { scope?: string | null; email?: string | null },
  ): void;

  /// Decrypt and return the refresh token for an install, or null when not
  /// connected. In-process only — there is no HTTP route that exposes this.
  reveal(installId: string): string | null;

  /// Non-secret connection state for the status endpoint.
  connection(installId: string): GoogleConnection;

  /// Forget one install's token (used on disconnect, after revoking at
  /// Google). Idempotent.
  remove(installId: string): boolean;

  /// Every connected install_id — used by the admin revoke-all kill-switch
  /// to iterate + revoke upstream before deleting.
  listInstallIds(): string[];

  /// Forget every stored token. Returns the number removed.
  removeAll(): number;
}

export function createGoogleTokenService(
  deps: GoogleTokenServiceDeps,
): GoogleTokenService {
  const { db, masterKey } = deps;

  return {
    store(installId, refreshToken, meta) {
      const trimmed = refreshToken.trim();
      if (trimmed.length === 0) {
        throw new Error('google refresh token cannot be empty');
      }
      const sealed = seal(Buffer.from(trimmed, 'utf8'), masterKey);
      const now = Date.now();
      const existing = db
        .prepare<[string], GoogleTokenRow>(
          'SELECT * FROM google_oauth_tokens WHERE install_id = ?',
        )
        .get(installId);

      if (existing) {
        db.prepare(
          `UPDATE google_oauth_tokens
              SET nonce = ?, ciphertext = ?, scope = ?, google_email = ?, updated_at = ?
            WHERE install_id = ?`,
        ).run(
          sealed.nonce,
          sealed.ciphertext,
          meta?.scope ?? existing.scope ?? null,
          meta?.email ?? existing.google_email ?? null,
          now,
          installId,
        );
      } else {
        db.prepare(
          `INSERT INTO google_oauth_tokens
             (install_id, nonce, ciphertext, scope, google_email, created_at)
           VALUES (?, ?, ?, ?, ?, ?)`,
        ).run(
          installId,
          sealed.nonce,
          sealed.ciphertext,
          meta?.scope ?? null,
          meta?.email ?? null,
          now,
        );
      }
    },

    reveal(installId) {
      const row = db
        .prepare<[string], GoogleTokenRow>(
          'SELECT * FROM google_oauth_tokens WHERE install_id = ?',
        )
        .get(installId);
      if (!row) return null;
      return sodiumOpen(
        { nonce: row.nonce, ciphertext: row.ciphertext },
        masterKey,
      ).toString('utf8');
    },

    connection(installId) {
      const row = db
        .prepare<
          [string],
          { google_email: string | null; scope: string | null }
        >('SELECT google_email, scope FROM google_oauth_tokens WHERE install_id = ?')
        .get(installId);
      if (!row) return { connected: false, email: null, scope: null };
      return { connected: true, email: row.google_email, scope: row.scope };
    },

    remove(installId) {
      const result = db
        .prepare('DELETE FROM google_oauth_tokens WHERE install_id = ?')
        .run(installId);
      return result.changes > 0;
    },

    listInstallIds() {
      return db
        .prepare<[], { install_id: string }>(
          'SELECT install_id FROM google_oauth_tokens ORDER BY created_at ASC',
        )
        .all()
        .map((r) => r.install_id);
    },

    removeAll() {
      const result = db.prepare('DELETE FROM google_oauth_tokens').run();
      return result.changes;
    },
  };
}

import { createHash, randomBytes, randomUUID, timingSafeEqual } from 'node:crypto';
import type { DB } from '../db/index.js';

/// 24-char base32-style code (Crockford alphabet, no I/L/O/U so it's
/// hand-typeable). Formatted with hyphens for legibility — the
/// canonical stored form keeps them so admins can paste either way.
const CODE_ALPHABET = 'ABCDEFGHJKMNPQRSTVWXYZ23456789';
const CODE_GROUPS = 6;
const CODE_GROUP_LEN = 4;

const CODE_TTL_MS = 14 * 24 * 60 * 60 * 1000; // 14 days
const MAX_REDEMPTION_ATTEMPTS = 5;

export interface ActivationCodeRow {
  code: string;
  email: string;
  created_at: number;
  expires_at: number;
  redeemed_at: number | null;
  redeemed_install_id: string | null;
  attempts: number;
  note: string | null;
}

export interface InviteEntry {
  code: string;
  email: string;
  createdAt: number;
  expiresAt: number;
  redeemedAt: number | null;
  redeemedInstallId: string | null;
  note: string | null;
}

export interface ActivationResult {
  installId: string;
  authToken: string;
}

export type RedeemError =
  | 'unknown_code'
  | 'already_redeemed'
  | 'expired'
  | 'too_many_attempts';

export interface ActivationService {
  createInvite(email: string, note: string | null): InviteEntry;
  listInvites(): InviteEntry[];
  redeem(
    email: string,
    code: string,
  ): { ok: true; result: ActivationResult } | { ok: false; reason: RedeemError };
  /// Returns the install_id behind a Bearer auth token, or null if the
  /// token is unknown / revoked / belongs to a non-active install.
  resolveAuthToken(token: string): string | null;
  revokeToken(installId: string, reason: string | null): boolean;
}

function generateCode(): string {
  const bytes = randomBytes(CODE_GROUPS * CODE_GROUP_LEN);
  const out: string[] = [];
  for (let g = 0; g < CODE_GROUPS; g++) {
    let group = '';
    for (let i = 0; i < CODE_GROUP_LEN; i++) {
      const byte = bytes[g * CODE_GROUP_LEN + i] ?? 0;
      group += CODE_ALPHABET[byte % CODE_ALPHABET.length];
    }
    out.push(group);
  }
  return out.join('-');
}

/// Strip hyphens, uppercase, and reformat. Lets admins paste codes
/// back in any of: "abcd-efgh", "ABCDEFGH", "abcd efgh".
export function normalizeCode(input: string): string {
  const stripped = input.toUpperCase().replace(/[^A-Z0-9]/g, '');
  if (stripped.length !== CODE_GROUPS * CODE_GROUP_LEN) return stripped;
  const out: string[] = [];
  for (let g = 0; g < CODE_GROUPS; g++) {
    out.push(stripped.slice(g * CODE_GROUP_LEN, (g + 1) * CODE_GROUP_LEN));
  }
  return out.join('-');
}

function hashToken(token: string): string {
  return createHash('sha256').update(token, 'utf8').digest('hex');
}

function rowToInvite(r: ActivationCodeRow): InviteEntry {
  return {
    code: r.code,
    email: r.email,
    createdAt: r.created_at,
    expiresAt: r.expires_at,
    redeemedAt: r.redeemed_at,
    redeemedInstallId: r.redeemed_install_id,
    note: r.note,
  };
}

export function createActivationService(db: DB): ActivationService {
  return {
    createInvite(email, note) {
      const normalized = email.trim().toLowerCase();
      if (!normalized.includes('@')) {
        throw new Error('createInvite: email looks malformed');
      }
      const now = Date.now();
      const code = generateCode();
      db.prepare(
        `INSERT INTO activation_codes
           (code, email, created_at, expires_at, redeemed_at, redeemed_install_id, attempts, note)
         VALUES (?, ?, ?, ?, NULL, NULL, 0, ?)`,
      ).run(code, normalized, now, now + CODE_TTL_MS, note ?? null);
      const row = db
        .prepare<[string], ActivationCodeRow>(
          'SELECT * FROM activation_codes WHERE code = ?',
        )
        .get(code);
      if (!row) throw new Error('invite vanished after insert');
      return rowToInvite(row);
    },

    listInvites() {
      return db
        .prepare<[], ActivationCodeRow>(
          `SELECT * FROM activation_codes
             ORDER BY COALESCE(redeemed_at, created_at) DESC`,
        )
        .all()
        .map(rowToInvite);
    },

    redeem(email, code) {
      const normEmail = email.trim().toLowerCase();
      const normCode = normalizeCode(code);
      const row = db
        .prepare<[string], ActivationCodeRow>(
          'SELECT * FROM activation_codes WHERE code = ?',
        )
        .get(normCode);
      if (!row) return { ok: false, reason: 'unknown_code' };
      if (row.attempts >= MAX_REDEMPTION_ATTEMPTS && row.redeemed_at === null) {
        return { ok: false, reason: 'too_many_attempts' };
      }

      // Email/code decoupling (dogfooding phase): the code is the sole
      // credential — we no longer require the submitted email to match
      // the one the invite was issued to. The code is 24 chars of
      // crypto-random + one-time + 14-day TTL, so it stands on its own.
      // We still record whatever email the user typed (both on the code
      // and the resulting install) so admin views reflect who actually
      // activated, even if they entered a different address. See
      // docs/DECISIONS.md.
      if (row.redeemed_at !== null) {
        return { ok: false, reason: 'already_redeemed' };
      }
      if (row.expires_at < Date.now()) {
        return { ok: false, reason: 'expired' };
      }

      const installId = randomUUID();
      const authToken = randomBytes(32).toString('hex');
      const tokenHash = hashToken(authToken);
      const now = Date.now();

      const tx = db.transaction(() => {
        db.prepare(
          `INSERT INTO install_allowlist
             (install_id, status, note, added_at, email, auth_token_hash, activated_at)
           VALUES (?, 'active', ?, ?, ?, ?, ?)`,
        ).run(installId, row.note, now, normEmail, tokenHash, now);
        db.prepare(
          `UPDATE activation_codes
              SET redeemed_at = ?,
                  redeemed_install_id = ?,
                  email = ?,
                  attempts = attempts + 1
            WHERE code = ?`,
        ).run(now, installId, normEmail, normCode);
      });
      tx();

      return { ok: true, result: { installId, authToken } };
    },

    resolveAuthToken(token) {
      if (!token || token.length < 16) return null;
      const tokenHash = hashToken(token);
      const row = db
        .prepare<[string], { install_id: string; status: string; revoked: number | null }>(
          `SELECT install_id, status, auth_token_revoked_at AS revoked
             FROM install_allowlist
            WHERE auth_token_hash = ?`,
        )
        .get(tokenHash);
      if (!row) return null;
      if (row.status !== 'active') return null;
      if (row.revoked !== null) return null;
      // Constant-time guard against timing leaks on the hash compare.
      // The DB lookup itself is the wider variable-time surface; this
      // is belt-and-suspenders for a future move to in-memory matching.
      const expected = Buffer.from(tokenHash, 'hex');
      const actual = Buffer.from(hashToken(token), 'hex');
      if (expected.length !== actual.length) return null;
      if (!timingSafeEqual(expected, actual)) return null;
      return row.install_id;
    },

    revokeToken(installId, reason) {
      const result = db
        .prepare(
          `UPDATE install_allowlist
              SET auth_token_revoked_at = ?,
                  status = 'revoked',
                  note = COALESCE(?, note)
            WHERE install_id = ?`,
        )
        .run(Date.now(), reason, installId);
      return result.changes > 0;
    },
  };
}

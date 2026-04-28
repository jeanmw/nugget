import type { DB } from '../db/index.js';
import { open as sodiumOpen, seal } from '../lib/crypto.js';

/// Providers we accept keys for. Lazy enum so adding one is a code-only
/// change, but unknown values are rejected at the route layer.
export const ALLOWED_PROVIDERS = [
  'anthropic',
  'openai',
  'deepgram',
  'deepseek',
  'google',
] as const;

export type Provider = (typeof ALLOWED_PROVIDERS)[number];

export function isProvider(s: string): s is Provider {
  return (ALLOWED_PROVIDERS as readonly string[]).includes(s);
}

export interface ProviderKeyRow {
  provider: string;
  nonce: Buffer;
  ciphertext: Buffer;
  created_at: number;
  rotated_at: number | null;
  last_used_at: number | null;
}

export interface ProviderKeyMetadata {
  provider: Provider;
  createdAt: number;
  rotatedAt: number | null;
  lastUsedAt: number | null;
}

export interface ProviderKeyServiceDeps {
  db: DB;
  masterKey: Buffer;
}

export interface ProviderKeyService {
  /// Insert or rotate the key for a provider. Returns the metadata of
  /// the row that now exists. The plaintext key is dropped from memory
  /// at the end of this call.
  set(provider: Provider, plaintext: string): ProviderKeyMetadata;

  /// List metadata for every stored provider key. Never returns
  /// plaintext — admin surfaces use this exclusively.
  list(): ProviderKeyMetadata[];

  /// Decrypt and return the key value for a provider, updating
  /// last_used_at as a side-effect. Reserved for the future model
  /// proxy — there is intentionally no HTTP route that exposes this.
  reveal(provider: Provider): string | null;

  /// Forget a provider's key. Idempotent.
  remove(provider: Provider): boolean;
}

export function createProviderKeyService(
  deps: ProviderKeyServiceDeps,
): ProviderKeyService {
  const { db, masterKey } = deps;

  function rowToMeta(row: ProviderKeyRow): ProviderKeyMetadata {
    return {
      provider: row.provider as Provider,
      createdAt: row.created_at,
      rotatedAt: row.rotated_at,
      lastUsedAt: row.last_used_at,
    };
  }

  return {
    set(provider, plaintext) {
      const trimmed = plaintext.trim();
      if (trimmed.length === 0) {
        throw new Error('provider key cannot be empty');
      }
      const sealed = seal(Buffer.from(trimmed, 'utf8'), masterKey);
      const now = Date.now();

      const existing = db
        .prepare<[string], ProviderKeyRow>('SELECT * FROM provider_keys WHERE provider = ?')
        .get(provider);

      if (existing) {
        db.prepare(
          `UPDATE provider_keys
              SET nonce = ?, ciphertext = ?, rotated_at = ?
            WHERE provider = ?`,
        ).run(sealed.nonce, sealed.ciphertext, now, provider);
      } else {
        db.prepare(
          `INSERT INTO provider_keys (provider, nonce, ciphertext, created_at)
           VALUES (?, ?, ?, ?)`,
        ).run(provider, sealed.nonce, sealed.ciphertext, now);
      }

      const fresh = db
        .prepare<[string], ProviderKeyRow>('SELECT * FROM provider_keys WHERE provider = ?')
        .get(provider);
      if (!fresh) throw new Error('provider key vanished after upsert');
      return rowToMeta(fresh);
    },

    list() {
      return db
        .prepare<[], ProviderKeyRow>(
          'SELECT * FROM provider_keys ORDER BY provider ASC',
        )
        .all()
        .map(rowToMeta);
    },

    reveal(provider) {
      const row = db
        .prepare<[string], ProviderKeyRow>('SELECT * FROM provider_keys WHERE provider = ?')
        .get(provider);
      if (!row) return null;
      const plaintext = sodiumOpen(
        { nonce: row.nonce, ciphertext: row.ciphertext },
        masterKey,
      );
      db.prepare('UPDATE provider_keys SET last_used_at = ? WHERE provider = ?').run(
        Date.now(),
        provider,
      );
      return plaintext.toString('utf8');
    },

    remove(provider) {
      const result = db
        .prepare('DELETE FROM provider_keys WHERE provider = ?')
        .run(provider);
      return result.changes > 0;
    },
  };
}

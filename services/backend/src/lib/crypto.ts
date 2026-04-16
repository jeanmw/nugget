// Authenticated encryption for shared-artifact bodies at rest.
//
// Implementation: node:crypto AES-256-GCM with a 12-byte random nonce per
// ciphertext and the auth tag appended to the ciphertext buffer.
//
// We originally considered libsodium crypto_secretbox (XSalsa20-Poly1305) for
// its misuse-resistant defaults, but libsodium-wrappers has a broken ESM
// resolution path on Node 20 that we'd rather not patch around. AES-256-GCM
// from the built-in node:crypto module is boring, fast, and ships with Node —
// no extra native dep, no bundling surprises.
//
// This key encrypts data at rest on the server. Data still travels over TLS
// from the desktop app. We are NOT doing end-to-end encryption here — that's
// a conscious scope call for v1 (see docs/DECISIONS.md).

import {
  createCipheriv,
  createDecipheriv,
  createHash,
  randomBytes,
} from 'node:crypto';
import { customAlphabet } from 'nanoid';

const ALGO = 'aes-256-gcm';
const KEY_BYTES = 32;
const NONCE_BYTES = 12;
const TAG_BYTES = 16;

export async function initCrypto(): Promise<void> {
  // No-op — node:crypto is available synchronously. Kept for API parity so
  // callers don't need to care which backend we use.
}

export interface SealedPayload {
  nonce: Buffer;
  ciphertext: Buffer;
}

export function seal(plaintext: Buffer, masterKey: Buffer): SealedPayload {
  if (masterKey.length !== KEY_BYTES) {
    throw new Error(
      `crypto: master key must be ${KEY_BYTES} bytes, got ${masterKey.length}`,
    );
  }
  const nonce = randomBytes(NONCE_BYTES);
  const cipher = createCipheriv(ALGO, masterKey, nonce);
  const body = Buffer.concat([cipher.update(plaintext), cipher.final()]);
  const tag = cipher.getAuthTag();
  return { nonce, ciphertext: Buffer.concat([body, tag]) };
}

export function open(sealed: SealedPayload, masterKey: Buffer): Buffer {
  if (masterKey.length !== KEY_BYTES) {
    throw new Error(
      `crypto: master key must be ${KEY_BYTES} bytes, got ${masterKey.length}`,
    );
  }
  if (sealed.ciphertext.length < TAG_BYTES) {
    throw new Error('crypto: ciphertext shorter than auth tag');
  }
  const tagOffset = sealed.ciphertext.length - TAG_BYTES;
  const body = sealed.ciphertext.subarray(0, tagOffset);
  const tag = sealed.ciphertext.subarray(tagOffset);
  const decipher = createDecipheriv(ALGO, masterKey, sealed.nonce);
  decipher.setAuthTag(tag);
  try {
    return Buffer.concat([decipher.update(body), decipher.final()]);
  } catch {
    throw new Error('crypto: decryption failed (ciphertext tampered or wrong key)');
  }
}

export function hashToken(token: string): string {
  return createHash('sha256').update(token).digest('hex');
}

const tokenAlphabet = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789';
const tokenGenerator = customAlphabet(tokenAlphabet, 48);

export function generateToken(): string {
  return tokenGenerator();
}

export function generateId(prefix?: string): string {
  const raw = randomBytes(16).toString('base64url');
  return prefix ? `${prefix}_${raw}` : raw;
}

export function loadMasterKey(base64: string): Buffer {
  const buf = Buffer.from(base64, 'base64');
  if (buf.length !== KEY_BYTES) {
    throw new Error(`crypto: master key must decode to ${KEY_BYTES} bytes, got ${buf.length}`);
  }
  return buf;
}

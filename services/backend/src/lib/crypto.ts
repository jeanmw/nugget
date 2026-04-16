// Authenticated encryption for shared-artifact bodies at rest.
//
// Implementation: libsodium crypto_secretbox_easy (XSalsa20-Poly1305).
// 24-byte random nonce per ciphertext, 32-byte master key from
// ARTIFACT_ENCRYPTION_KEY. We chose secretbox over AES-256-GCM because
// libsodium gives us constant-time primitives and misuse-resistant
// defaults; if libsodium ever becomes a bundling headache, the fallback
// is node:crypto AES-256-GCM with a 12-byte nonce (behavior-compatible).
//
// This key encrypts data at rest on the server. The data still travels
// over TLS from the desktop app. We are NOT doing end-to-end encryption
// here — that's a conscious scope call for v1 (see docs/DECISIONS.md).

import sodium from 'libsodium-wrappers';
import { createHash, randomBytes } from 'node:crypto';
import { customAlphabet } from 'nanoid';

let sodiumReady = false;

export async function initCrypto(): Promise<void> {
  if (sodiumReady) return;
  await sodium.ready;
  sodiumReady = true;
}

function assertReady(): void {
  if (!sodiumReady) {
    throw new Error('crypto: initCrypto() must be awaited before use');
  }
}

export interface SealedPayload {
  nonce: Buffer;
  ciphertext: Buffer;
}

export function seal(plaintext: Buffer, masterKey: Buffer): SealedPayload {
  assertReady();
  if (masterKey.length !== sodium.crypto_secretbox_KEYBYTES) {
    throw new Error(
      `crypto: master key must be ${sodium.crypto_secretbox_KEYBYTES} bytes, got ${masterKey.length}`,
    );
  }
  const nonce = sodium.randombytes_buf(sodium.crypto_secretbox_NONCEBYTES);
  const ct = sodium.crypto_secretbox_easy(plaintext, nonce, masterKey);
  return { nonce: Buffer.from(nonce), ciphertext: Buffer.from(ct) };
}

export function open(sealed: SealedPayload, masterKey: Buffer): Buffer {
  assertReady();
  const pt = sodium.crypto_secretbox_open_easy(
    sealed.ciphertext,
    sealed.nonce,
    masterKey,
  );
  if (!pt) {
    throw new Error('crypto: decryption failed (ciphertext tampered or wrong key)');
  }
  return Buffer.from(pt);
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
  // Short ULID-ish ID: 16 bytes of randomness base64url-encoded.
  const raw = randomBytes(16).toString('base64url');
  return prefix ? `${prefix}_${raw}` : raw;
}

export function loadMasterKey(base64: string): Buffer {
  const buf = Buffer.from(base64, 'base64');
  if (buf.length !== 32) {
    throw new Error(`crypto: master key must decode to 32 bytes, got ${buf.length}`);
  }
  return buf;
}

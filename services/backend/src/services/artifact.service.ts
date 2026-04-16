import type { DB } from '../db/index.js';
import { generateId, open as sodiumOpen, seal } from '../lib/crypto.js';

export type ArtifactKind = 'scorecard' | 'scorecard_with_transcript';

export interface ArtifactDeps {
  db: DB;
  masterKey: Buffer;
}

export interface ArtifactRow {
  id: string;
  workspace_id: string;
  created_by: string;
  created_at: number;
  kind: ArtifactKind;
  nonce: Buffer;
  ciphertext: Buffer;
  revoked_at: number | null;
}

export interface CreateArtifactParams {
  workspaceId: string;
  createdBy: string;
  kind: ArtifactKind;
  payload: unknown;
}

export interface StoredArtifact {
  id: string;
  kind: ArtifactKind;
  createdAt: number;
  createdBy: string;
  workspaceId: string;
  payload: unknown;
  revokedAt: number | null;
}

export function createArtifactService(deps: ArtifactDeps) {
  const { db, masterKey } = deps;

  function create(params: CreateArtifactParams): { id: string; createdAt: number } {
    const id = generateId('art');
    const createdAt = Date.now();
    const plaintext = Buffer.from(JSON.stringify(params.payload), 'utf8');
    const sealed = seal(plaintext, masterKey);

    db.prepare(
      `INSERT INTO shared_artifacts
         (id, workspace_id, created_by, created_at, kind, nonce, ciphertext)
       VALUES (?, ?, ?, ?, ?, ?, ?)`,
    ).run(
      id,
      params.workspaceId,
      params.createdBy,
      createdAt,
      params.kind,
      sealed.nonce,
      sealed.ciphertext,
    );
    return { id, createdAt };
  }

  function getById(id: string): ArtifactRow | null {
    const row = db.prepare('SELECT * FROM shared_artifacts WHERE id = ?').get(id) as
      | ArtifactRow
      | undefined;
    if (!row) return null;
    return {
      ...row,
      nonce: Buffer.from(row.nonce),
      ciphertext: Buffer.from(row.ciphertext),
    };
  }

  function decrypt(row: ArtifactRow): StoredArtifact {
    const pt = sodiumOpen({ nonce: row.nonce, ciphertext: row.ciphertext }, masterKey);
    const payload: unknown = JSON.parse(pt.toString('utf8'));
    return {
      id: row.id,
      kind: row.kind,
      createdAt: row.created_at,
      createdBy: row.created_by,
      workspaceId: row.workspace_id,
      payload,
      revokedAt: row.revoked_at,
    };
  }

  function revoke(id: string): boolean {
    const res = db
      .prepare('UPDATE shared_artifacts SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL')
      .run(Date.now(), id);
    return res.changes > 0;
  }

  return { create, getById, decrypt, revoke };
}

export type ArtifactService = ReturnType<typeof createArtifactService>;

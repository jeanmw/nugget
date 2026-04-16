import type { DB } from '../db/index.js';
import { generateId, generateToken, hashToken } from '../lib/crypto.js';

export interface WorkspaceDeps {
  db: DB;
  inviteTokenTtlHours: number;
  webBaseUrl: string;
}

export interface WorkspaceRow {
  id: string;
  name: string;
  owner_user_id: string;
  created_at: number;
}

export interface MemberRow {
  workspace_id: string;
  user_id: string;
  role: 'owner' | 'member';
  joined_at: number;
  email: string;
}

export interface InviteRow {
  id: string;
  workspace_id: string;
  email: string;
  created_by: string;
  created_at: number;
  expires_at: number;
  accepted_at: number | null;
  revoked_at: number | null;
}

export interface CreateInviteResult {
  id: string;
  email: string;
  expiresAt: number;
  link: string;
  rawToken: string;
}

export function createWorkspaceService(deps: WorkspaceDeps) {
  const { db, inviteTokenTtlHours, webBaseUrl } = deps;

  function getWorkspaceForUser(userId: string): WorkspaceRow | null {
    const row = db
      .prepare(
        `SELECT w.* FROM workspaces w
         JOIN workspace_members m ON m.workspace_id = w.id
         WHERE m.user_id = ?
         ORDER BY m.joined_at ASC LIMIT 1`,
      )
      .get(userId) as WorkspaceRow | undefined;
    return row ?? null;
  }

  function getWorkspaceById(id: string): WorkspaceRow | null {
    const row = db.prepare('SELECT * FROM workspaces WHERE id = ?').get(id) as
      | WorkspaceRow
      | undefined;
    return row ?? null;
  }

  function getMemberRole(workspaceId: string, userId: string): 'owner' | 'member' | null {
    const row = db
      .prepare(
        'SELECT role FROM workspace_members WHERE workspace_id = ? AND user_id = ?',
      )
      .get(workspaceId, userId) as { role: 'owner' | 'member' } | undefined;
    return row?.role ?? null;
  }

  function listMembers(workspaceId: string): MemberRow[] {
    return db
      .prepare(
        `SELECT m.workspace_id, m.user_id, m.role, m.joined_at, u.email
         FROM workspace_members m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = ?
         ORDER BY m.joined_at ASC`,
      )
      .all(workspaceId) as MemberRow[];
  }

  function createInvite(params: {
    workspaceId: string;
    email: string;
    createdBy: string;
  }): CreateInviteResult {
    const { workspaceId, email, createdBy } = params;
    const id = generateId('inv');
    const rawToken = generateToken();
    const tokenHash = hashToken(rawToken);
    const now = Date.now();
    const expiresAt = now + inviteTokenTtlHours * 60 * 60 * 1000;
    const normalizedEmail = email.toLowerCase();

    db.prepare(
      `INSERT INTO invites (id, workspace_id, email, token_hash, created_by, created_at, expires_at)
       VALUES (?, ?, ?, ?, ?, ?, ?)`,
    ).run(id, workspaceId, normalizedEmail, tokenHash, createdBy, now, expiresAt);

    const link = `${webBaseUrl.replace(/\/$/, '')}/auth/verify?token=${encodeURIComponent(rawToken)}`;
    return { id, email: normalizedEmail, expiresAt, link, rawToken };
  }

  function listPendingInvites(workspaceId: string): InviteRow[] {
    return db
      .prepare(
        `SELECT * FROM invites
         WHERE workspace_id = ? AND accepted_at IS NULL AND revoked_at IS NULL
         ORDER BY created_at DESC`,
      )
      .all(workspaceId) as InviteRow[];
  }

  function revokeInvite(id: string, workspaceId: string): boolean {
    const res = db
      .prepare(
        `UPDATE invites SET revoked_at = ?
         WHERE id = ? AND workspace_id = ? AND revoked_at IS NULL AND accepted_at IS NULL`,
      )
      .run(Date.now(), id, workspaceId);
    return res.changes > 0;
  }

  return {
    getWorkspaceForUser,
    getWorkspaceById,
    getMemberRole,
    listMembers,
    createInvite,
    listPendingInvites,
    revokeInvite,
  };
}

export type WorkspaceService = ReturnType<typeof createWorkspaceService>;

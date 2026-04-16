import type { DB } from '../db/index.js';
import { generateId, generateToken, hashToken } from '../lib/crypto.js';
import { signSession } from '../lib/auth.js';

export interface AuthDeps {
  db: DB;
  sessionSecret: string;
  magicLinkTtlMinutes: number;
  webBaseUrl: string;
}

export interface UserRow {
  id: string;
  email: string;
  created_at: number;
  last_login_at: number | null;
}

export interface CreateMagicLinkResult {
  token: string;
  link: string;
  expiresAt: number;
}

export interface VerifyResult {
  token: string;
  user: { id: string; email: string; createdAt: number };
  workspaceId: string;
}

export interface CreateMagicLinkOptions {
  email: string;
  purpose: 'signin' | 'invite';
  inviteId?: string | null;
  rawToken?: string;
  ttlMs?: number;
}

export function createAuthService(deps: AuthDeps) {
  const { db, sessionSecret, magicLinkTtlMinutes, webBaseUrl } = deps;

  function createMagicLink(opts: CreateMagicLinkOptions): CreateMagicLinkResult {
    const token = opts.rawToken ?? generateToken();
    const tokenHash = hashToken(token);
    const id = generateId('ml');
    const now = Date.now();
    const ttl = opts.ttlMs ?? magicLinkTtlMinutes * 60 * 1000;
    const expiresAt = now + ttl;

    db.prepare(
      `INSERT INTO magic_links (id, email, token_hash, purpose, invite_id, created_at, expires_at)
       VALUES (?, ?, ?, ?, ?, ?, ?)`,
    ).run(id, opts.email.toLowerCase(), tokenHash, opts.purpose, opts.inviteId ?? null, now, expiresAt);

    const link = `${webBaseUrl.replace(/\/$/, '')}/auth/verify?token=${encodeURIComponent(token)}`;
    return { token, link, expiresAt };
  }

  function findUserByEmail(email: string): UserRow | null {
    const row = db
      .prepare('SELECT * FROM users WHERE email = ?')
      .get(email.toLowerCase()) as UserRow | undefined;
    return row ?? null;
  }

  function findUserById(id: string): UserRow | null {
    const row = db.prepare('SELECT * FROM users WHERE id = ?').get(id) as
      | UserRow
      | undefined;
    return row ?? null;
  }

  function createUserWithWorkspace(email: string): { user: UserRow; workspaceId: string } {
    const userId = generateId('usr');
    const workspaceId = generateId('wsp');
    const now = Date.now();
    const normalizedEmail = email.toLowerCase();
    const workspaceName = `${normalizedEmail.split('@')[0] ?? 'my'}'s workspace`;

    const tx = db.transaction(() => {
      db.prepare(
        'INSERT INTO users (id, email, created_at, last_login_at) VALUES (?, ?, ?, ?)',
      ).run(userId, normalizedEmail, now, now);

      db.prepare(
        'INSERT INTO workspaces (id, name, owner_user_id, created_at) VALUES (?, ?, ?, ?)',
      ).run(workspaceId, workspaceName, userId, now);

      db.prepare(
        `INSERT INTO workspace_members (workspace_id, user_id, role, joined_at)
         VALUES (?, ?, 'owner', ?)`,
      ).run(workspaceId, userId, now);
    });
    tx();

    const user: UserRow = {
      id: userId,
      email: normalizedEmail,
      created_at: now,
      last_login_at: now,
    };
    return { user, workspaceId };
  }

  function getOrCreateUserWorkspace(userId: string): string {
    const existing = db
      .prepare('SELECT workspace_id FROM workspace_members WHERE user_id = ? LIMIT 1')
      .get(userId) as { workspace_id: string } | undefined;
    if (existing) return existing.workspace_id;

    // Edge case: user exists with no workspace. Create one.
    const workspaceId = generateId('wsp');
    const now = Date.now();
    const user = db
      .prepare('SELECT email FROM users WHERE id = ?')
      .get(userId) as { email: string } | undefined;
    const email = user?.email ?? 'user';
    const workspaceName = `${email.split('@')[0] ?? 'my'}'s workspace`;

    const tx = db.transaction(() => {
      db.prepare(
        'INSERT INTO workspaces (id, name, owner_user_id, created_at) VALUES (?, ?, ?, ?)',
      ).run(workspaceId, workspaceName, userId, now);
      db.prepare(
        `INSERT INTO workspace_members (workspace_id, user_id, role, joined_at)
         VALUES (?, ?, 'owner', ?)`,
      ).run(workspaceId, userId, now);
    });
    tx();
    return workspaceId;
  }

  async function verifyMagicLinkToken(rawToken: string): Promise<VerifyResult | null> {
    const tokenHash = hashToken(rawToken);
    const row = db
      .prepare(
        `SELECT id, email, purpose, invite_id, created_at, expires_at, used_at
         FROM magic_links WHERE token_hash = ?`,
      )
      .get(tokenHash) as
      | {
          id: string;
          email: string;
          purpose: 'signin' | 'invite';
          invite_id: string | null;
          created_at: number;
          expires_at: number;
          used_at: number | null;
        }
      | undefined;

    if (!row) return null;
    if (row.used_at) return null;
    if (row.expires_at < Date.now()) return null;

    // Mark used immediately to make the token single-use.
    db.prepare('UPDATE magic_links SET used_at = ? WHERE id = ?').run(Date.now(), row.id);

    let user = findUserByEmail(row.email);
    let workspaceId: string;

    if (!user) {
      const created = createUserWithWorkspace(row.email);
      user = created.user;
      workspaceId = created.workspaceId;
    } else {
      db.prepare('UPDATE users SET last_login_at = ? WHERE id = ?').run(Date.now(), user.id);
      workspaceId = getOrCreateUserWorkspace(user.id);
    }

    // If this was an invite, accept it and add the user to the invited workspace.
    if (row.purpose === 'invite' && row.invite_id) {
      const invite = db
        .prepare(
          `SELECT id, workspace_id, email, expires_at, accepted_at, revoked_at
           FROM invites WHERE id = ?`,
        )
        .get(row.invite_id) as
        | {
            id: string;
            workspace_id: string;
            email: string;
            expires_at: number;
            accepted_at: number | null;
            revoked_at: number | null;
          }
        | undefined;

      if (invite && !invite.accepted_at && !invite.revoked_at && invite.expires_at > Date.now()) {
        const userIdFinal = user.id;
        const joinTx = db.transaction(() => {
          db.prepare(
            `INSERT OR IGNORE INTO workspace_members (workspace_id, user_id, role, joined_at)
             VALUES (?, ?, 'member', ?)`,
          ).run(invite.workspace_id, userIdFinal, Date.now());
          db.prepare('UPDATE invites SET accepted_at = ? WHERE id = ?').run(Date.now(), invite.id);
        });
        joinTx();
        workspaceId = invite.workspace_id;
      }
    }

    const sessionId = generateId('ses');
    const sessionTtlMs = 1000 * 60 * 60 * 24 * 30;
    const expiresAt = Date.now() + sessionTtlMs;
    db.prepare(
      `INSERT INTO sessions (id, user_id, created_at, expires_at) VALUES (?, ?, ?, ?)`,
    ).run(sessionId, user.id, Date.now(), expiresAt);

    const token = await signSession(sessionSecret, user.id, sessionId, expiresAt);
    return {
      token,
      user: { id: user.id, email: user.email, createdAt: user.created_at },
      workspaceId,
    };
  }

  function isSessionRevoked(sessionId: string): boolean {
    const row = db
      .prepare('SELECT revoked_at, expires_at FROM sessions WHERE id = ?')
      .get(sessionId) as { revoked_at: number | null; expires_at: number } | undefined;
    if (!row) return true;
    if (row.revoked_at !== null) return true;
    if (row.expires_at < Date.now()) return true;
    return false;
  }

  return {
    createMagicLink,
    verifyMagicLinkToken,
    isSessionRevoked,
    findUserByEmail,
    findUserById,
  };
}

export type AuthService = ReturnType<typeof createAuthService>;

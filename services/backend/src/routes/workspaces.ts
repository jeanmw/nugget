import { Hono } from 'hono';
import { zValidator } from '@hono/zod-validator';
import { z } from 'zod';
import type { AuthVariables } from '../lib/auth.js';
import type { WorkspaceService } from '../services/workspace.service.js';
import type { AuthService } from '../services/auth.service.js';
import type { Mailer } from '../lib/mailer.js';
import type { Logger } from '../logger.js';

export interface WorkspaceRouteDeps {
  workspaceService: WorkspaceService;
  authService: AuthService;
  mailer: Mailer;
  log: Logger;
}

const inviteBody = z.object({
  email: z.string().email(),
});

const idParam = z.object({
  id: z.string().min(1),
});

export function createWorkspaceRoutes(deps: WorkspaceRouteDeps): Hono<{
  Variables: AuthVariables;
}> {
  const { workspaceService, authService, mailer, log } = deps;
  const app = new Hono<{ Variables: AuthVariables }>();

  app.get('/me', (c) => {
    const { userId } = c.get('auth');
    const ws = workspaceService.getWorkspaceForUser(userId);
    if (!ws) return c.json({ error: 'no_workspace' }, 404);
    return c.json({
      id: ws.id,
      name: ws.name,
      ownerUserId: ws.owner_user_id,
      createdAt: ws.created_at,
    });
  });

  app.post('/invites', zValidator('json', inviteBody), async (c) => {
    const { userId } = c.get('auth');
    const ws = workspaceService.getWorkspaceForUser(userId);
    if (!ws) return c.json({ error: 'no_workspace' }, 404);

    const role = workspaceService.getMemberRole(ws.id, userId);
    if (role !== 'owner') return c.json({ error: 'forbidden' }, 403);

    const { email } = c.req.valid('json');
    const invite = workspaceService.createInvite({
      workspaceId: ws.id,
      email,
      createdBy: userId,
    });

    // Create a magic_link row bound to this invite so /auth/verify can
    // accept it. We reuse the same raw token so the link in the invite
    // email matches the magic_link row's token_hash.
    const ml = authService.createMagicLink({
      email,
      purpose: 'invite',
      inviteId: invite.id,
      rawToken: invite.rawToken,
      ttlMs: invite.expiresAt - Date.now(),
    });

    const inviter = authService.findUserById(userId);
    const inviterName = inviter?.email ?? 'A teammate';

    try {
      await mailer.sendInviteMagicLink(email, ml.link, ws.name, inviterName);
    } catch (err) {
      log.error({ err }, 'invite send failed');
    }

    return c.json({
      id: invite.id,
      email: invite.email,
      expiresAt: invite.expiresAt,
    });
  });

  app.get('/invites', (c) => {
    const { userId } = c.get('auth');
    const ws = workspaceService.getWorkspaceForUser(userId);
    if (!ws) return c.json({ error: 'no_workspace' }, 404);
    const invites = workspaceService.listPendingInvites(ws.id).map((i) => ({
      id: i.id,
      email: i.email,
      createdAt: i.created_at,
      expiresAt: i.expires_at,
    }));
    return c.json({ invites });
  });

  app.delete('/invites/:id', zValidator('param', idParam), (c) => {
    const { userId } = c.get('auth');
    const ws = workspaceService.getWorkspaceForUser(userId);
    if (!ws) return c.json({ error: 'no_workspace' }, 404);
    const role = workspaceService.getMemberRole(ws.id, userId);
    if (role !== 'owner') return c.json({ error: 'forbidden' }, 403);
    const { id } = c.req.valid('param');
    const ok = workspaceService.revokeInvite(id, ws.id);
    if (!ok) return c.json({ error: 'not_found' }, 404);
    return c.json({ ok: true });
  });

  app.get('/members', (c) => {
    const { userId } = c.get('auth');
    const ws = workspaceService.getWorkspaceForUser(userId);
    if (!ws) return c.json({ error: 'no_workspace' }, 404);
    const members = workspaceService.listMembers(ws.id).map((m) => ({
      userId: m.user_id,
      email: m.email,
      role: m.role,
      joinedAt: m.joined_at,
    }));
    return c.json({ members });
  });

  return app;
}

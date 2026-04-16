import { Hono } from 'hono';
import { zValidator } from '@hono/zod-validator';
import { z } from 'zod';
import type { AuthVariables } from '../lib/auth.js';
import type { ArtifactService } from '../services/artifact.service.js';
import type { WorkspaceService } from '../services/workspace.service.js';

export interface ArtifactRouteDeps {
  artifactService: ArtifactService;
  workspaceService: WorkspaceService;
}

const createBody = z.object({
  kind: z.enum(['scorecard', 'scorecard_with_transcript']),
  payload: z.unknown(),
});

const idParam = z.object({
  id: z.string().min(1),
});

export function createArtifactRoutes(deps: ArtifactRouteDeps): Hono<{
  Variables: AuthVariables;
}> {
  const { artifactService, workspaceService } = deps;
  const app = new Hono<{ Variables: AuthVariables }>();

  app.post('/', zValidator('json', createBody), (c) => {
    const { userId } = c.get('auth');
    const ws = workspaceService.getWorkspaceForUser(userId);
    if (!ws) return c.json({ error: 'no_workspace' }, 404);

    const { kind, payload } = c.req.valid('json');
    const { id, createdAt } = artifactService.create({
      workspaceId: ws.id,
      createdBy: userId,
      kind,
      payload,
    });
    return c.json({ id, createdAt }, 201);
  });

  app.get('/:id', zValidator('param', idParam), (c) => {
    const { userId } = c.get('auth');
    const { id } = c.req.valid('param');
    const row = artifactService.getById(id);
    if (!row) return c.json({ error: 'not_found' }, 404);
    if (row.revoked_at !== null) return c.json({ error: 'revoked' }, 410);

    const role = workspaceService.getMemberRole(row.workspace_id, userId);
    if (!role) return c.json({ error: 'forbidden' }, 403);

    const decrypted = artifactService.decrypt(row);
    return c.json({
      id: decrypted.id,
      kind: decrypted.kind,
      createdAt: decrypted.createdAt,
      createdBy: decrypted.createdBy,
      payload: decrypted.payload,
    });
  });

  app.delete('/:id', zValidator('param', idParam), (c) => {
    const { userId } = c.get('auth');
    const { id } = c.req.valid('param');
    const row = artifactService.getById(id);
    if (!row) return c.json({ error: 'not_found' }, 404);

    const role = workspaceService.getMemberRole(row.workspace_id, userId);
    const isCreator = row.created_by === userId;
    if (!isCreator && role !== 'owner') {
      return c.json({ error: 'forbidden' }, 403);
    }

    const ok = artifactService.revoke(id);
    if (!ok) return c.json({ error: 'already_revoked' }, 409);
    return c.json({ ok: true });
  });

  return app;
}

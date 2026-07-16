import type { DB } from '../db/index.js';

export const ALLOWED_SURFACES = ['live', 'guidance', 'audit', 'ask', 'classify', 'practice'] as const;
export type Surface = (typeof ALLOWED_SURFACES)[number];

export function isSurface(s: string): s is Surface {
  return (ALLOWED_SURFACES as readonly string[]).includes(s);
}

export interface SurfaceModelRow {
  surface: string;
  provider: string;
  model: string;
  updated_at: number;
}

export interface SurfaceModelAssignment {
  surface: Surface;
  provider: string;
  model: string;
  updatedAt: number;
}

export interface SurfaceModelService {
  list(): SurfaceModelAssignment[];
  get(surface: Surface): SurfaceModelAssignment | null;
  set(surface: Surface, provider: string, model: string): SurfaceModelAssignment;
}

export function createSurfaceModelService(db: DB): SurfaceModelService {
  function rowToAssignment(row: SurfaceModelRow): SurfaceModelAssignment {
    return {
      surface: row.surface as Surface,
      provider: row.provider,
      model: row.model,
      updatedAt: row.updated_at,
    };
  }

  return {
    list() {
      return db
        .prepare<[], SurfaceModelRow>(
          'SELECT * FROM surface_models ORDER BY surface ASC',
        )
        .all()
        .map(rowToAssignment);
    },

    get(surface) {
      const row = db
        .prepare<[string], SurfaceModelRow>(
          'SELECT * FROM surface_models WHERE surface = ?',
        )
        .get(surface);
      return row ? rowToAssignment(row) : null;
    },

    set(surface, provider, model) {
      const trimmedProvider = provider.trim();
      const trimmedModel = model.trim();
      if (trimmedProvider.length === 0) {
        throw new Error('provider cannot be empty');
      }
      if (trimmedModel.length === 0) {
        throw new Error('model cannot be empty');
      }
      const now = Date.now();
      db.prepare(
        `INSERT INTO surface_models (surface, provider, model, updated_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(surface) DO UPDATE SET
           provider = excluded.provider,
           model = excluded.model,
           updated_at = excluded.updated_at`,
      ).run(surface, trimmedProvider, trimmedModel, now);

      const fresh = db
        .prepare<[string], SurfaceModelRow>(
          'SELECT * FROM surface_models WHERE surface = ?',
        )
        .get(surface);
      if (!fresh) throw new Error('surface model vanished after upsert');
      return rowToAssignment(fresh);
    },
  };
}

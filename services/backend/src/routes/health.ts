import { Hono } from 'hono';

export function createHealthRoutes(version: string): Hono {
  const app = new Hono();
  app.get('/', (c) => c.json({ ok: true, version }));
  return app;
}

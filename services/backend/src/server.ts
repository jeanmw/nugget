import { serve } from '@hono/node-server';
import { isLocalMode, loadConfig } from './config.js';
import { createLogger } from './logger.js';
import { openDb } from './db/index.js';
import { runMigrations } from './db/migrate.js';
import { initCrypto } from './lib/crypto.js';
import { createMailer } from './lib/mailer.js';
import { createApp } from './app.js';

const VERSION = '0.0.1';

async function main(): Promise<void> {
  const config = loadConfig();
  const log = createLogger(config.NODE_ENV);

  await initCrypto();

  const db = openDb({ url: config.DATABASE_URL });
  const { applied } = runMigrations(db);
  if (applied.length > 0) {
    log.info({ applied }, 'migrations applied');
  }

  const mailer = createMailer(config, log);
  const app = createApp({ db, mailer, config, log, version: VERSION });

  const hostname = isLocalMode(config) ? '127.0.0.1' : config.BIND_HOST || undefined;
  const server = serve({ fetch: app.fetch, port: config.PORT, hostname }, (info) => {
    log.info(
      { port: info.port, env: config.NODE_ENV, version: VERSION },
      'nugget backend listening',
    );
  });

  const shutdown = (signal: string): void => {
    log.info({ signal }, 'shutting down');
    server.close((err?: Error) => {
      if (err) {
        log.error({ err }, 'server close error');
        process.exit(1);
      }
      try {
        db.close();
      } catch (err) {
        log.error({ err }, 'db close error');
      }
      process.exit(0);
    });
    // Hard exit after 10s if graceful close stalls.
    setTimeout(() => process.exit(1), 10_000).unref();
  };

  process.on('SIGTERM', () => shutdown('SIGTERM'));
  process.on('SIGINT', () => shutdown('SIGINT'));
}

main().catch((err: unknown) => {
  // eslint-disable-next-line no-console
  console.error('[server] fatal:', err);
  process.exit(1);
});

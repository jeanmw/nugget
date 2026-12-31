import { Hono } from 'hono';
import { cors } from 'hono/cors';
import { HTTPException } from 'hono/http-exception';
import type { Config } from './config.js';
import { isLocalMode } from './config.js';
import type { Logger } from './logger.js';
import type { DB } from './db/index.js';
import type { Mailer } from './lib/mailer.js';
import { requireAuth, type AuthVariables } from './lib/auth.js';
import { createAuthService } from './services/auth.service.js';
import { createWorkspaceService } from './services/workspace.service.js';
import { createArtifactService } from './services/artifact.service.js';
import { createProviderKeyService } from './services/provider_key.service.js';
import { createSurfaceModelService } from './services/surface_model.service.js';
import { createInstallService } from './services/install.service.js';
import { createMinVersionService } from './services/min_version.service.js';
import { createActivationService } from './services/activation.service.js';
import { createBackendErrorService } from './services/backend_error.service.js';
import { createCustomModeService } from './services/custom_mode.service.js';
import { createPracticePersonaService } from './services/practice_persona.service.js';
import { requireInstallAuth, type InstallAuthVariables } from './lib/install_auth.js';
import { createAuthRoutes } from './routes/auth.js';
import { createWorkspaceRoutes } from './routes/workspaces.js';
import { createArtifactRoutes } from './routes/artifacts.js';
import { createHealthRoutes } from './routes/health.js';
import { createTelemetryRoutes } from './routes/telemetry.js';
import { createAdminRoutes } from './routes/admin.js';
import { createProxyRoutes } from './routes/proxy.js';
import { createActivateRoutes } from './routes/activate.js';
import { createModesRoutes, createModesPreviewRoute } from './routes/modes.js';
import { createPersonasRoutes } from './routes/personas.js';
import { createGoogleTokenService } from './services/google_token.service.js';
import {
  createGoogleCallbackRoute,
  createGoogleIntegrationRoutes,
  type GoogleIntegrationConfig,
} from './routes/integrations_google.js';
import { loadMasterKey } from './lib/crypto.js';

export interface AppDeps {
  db: DB;
  mailer: Mailer;
  config: Config;
  log: Logger;
  version: string;
  /// Test-only seams. Production code never sets these.
  modesOverrides?: {
    fetchImpl?: typeof fetch;
    dnsLookup?: (
      hostname: string,
    ) => Promise<Array<{ address: string; family: number }>>;
  };
}

export function createApp(deps: AppDeps): Hono<{ Variables: AuthVariables }> {
  const { db, mailer, config, log, version, modesOverrides } = deps;

  const authService = createAuthService({
    db,
    sessionSecret: config.SESSION_SECRET,
    magicLinkTtlMinutes: config.MAGIC_LINK_TTL_MINUTES,
    webBaseUrl: config.WEB_BASE_URL,
  });
  const workspaceService = createWorkspaceService({
    db,
    inviteTokenTtlHours: config.INVITE_TOKEN_TTL_HOURS,
    webBaseUrl: config.WEB_BASE_URL,
  });
  const masterKey = loadMasterKey(config.ARTIFACT_ENCRYPTION_KEY);
  const artifactService = createArtifactService({ db, masterKey });
  const providerKeyService = createProviderKeyService({ db, masterKey });
  const surfaceModelService = createSurfaceModelService(db);
  const localMode = isLocalMode(config);
  const baseInstallService = createInstallService(db);
  const installService = localMode
    ? { ...baseInstallService, isAllowed: (): boolean => true }
    : baseInstallService;
  if (config.ANTHROPIC_API_KEY) {
    providerKeyService.set('anthropic', config.ANTHROPIC_API_KEY);
  }
  const minVersionService = createMinVersionService(db);
  const activationService = createActivationService(db);
  const backendErrorService = createBackendErrorService(db);
  const customModeService = createCustomModeService(db);
  const practicePersonaService = createPracticePersonaService(db);

  // Google Calendar integration is optional; config validation guarantees
  // client id + secret + token key are all-or-none, so this is on iff the
  // dedicated token key is present.
  const googleTokenService = config.GOOGLE_TOKEN_ENCRYPTION_KEY
    ? createGoogleTokenService({
        db,
        masterKey: loadMasterKey(config.GOOGLE_TOKEN_ENCRYPTION_KEY),
      })
    : null;
  const googleConfig: GoogleIntegrationConfig | null =
    config.GOOGLE_OAUTH_CLIENT_ID && config.GOOGLE_OAUTH_CLIENT_SECRET
      ? {
          clientId: config.GOOGLE_OAUTH_CLIENT_ID,
          clientSecret: config.GOOGLE_OAUTH_CLIENT_SECRET,
          redirectUrl: config.GOOGLE_OAUTH_REDIRECT_URL,
          stateSecret: config.SESSION_SECRET,
        }
      : null;

  const app = new Hono<{ Variables: AuthVariables }>();

  // Local mode has no per-user auth, so a web page must not be able to reach
  // it by pointing its own domain at 127.0.0.1 (DNS rebinding).
  if (localMode) {
    app.use('*', async (c, next) => {
      const host = (c.req.header('host') ?? '').replace(/:\d+$/, '');
      if (host !== 'localhost' && host !== '127.0.0.1') {
        return c.json({ error: 'invalid_host' }, 403);
      }
      await next();
      return;
    });
  }

  // Only the desktop app's origin is allowed; anything else gets a CORS
  // rejection (the strict bearer middleware on authed routes is the real
  // authorization gate).
  const allowedOrigins = new Set<string>([
    config.APP_BASE_URL,
  ]);
  app.use(
    '*',
    cors({
      origin: (origin) => (allowedOrigins.has(origin) ? origin : null),
      allowMethods: ['GET', 'POST', 'DELETE', 'OPTIONS'],
      allowHeaders: ['Content-Type', 'Authorization'],
      credentials: true,
    }),
  );

  app.use('*', async (c, next) => {
    const start = Date.now();
    await next();
    const ms = Date.now() - start;
    log.info(
      {
        method: c.req.method,
        path: c.req.path,
        status: c.res.status,
        ms,
      },
      'request',
    );
  });

  app.onError((err, c) => {
    if (err instanceof HTTPException) {
      return err.getResponse();
    }
    log.error({ err }, 'unhandled error');
    backendErrorService.record({
      method: c.req.method,
      path: c.req.path,
      status: 500,
      err,
      installId: c.req.header('x-install-id') ?? null,
    });
    return c.json({ error: 'internal_error' }, 500);
  });

  app.notFound((c) => c.json({ error: 'not_found' }, 404));

  app.route('/health', createHealthRoutes(version));
  app.route('/auth', createAuthRoutes({ authService, mailer, log }));
  app.route('/telemetry', createTelemetryRoutes({ db, log }));
  app.route(
    '/admin',
    createAdminRoutes({
      db,
      adminToken: config.ADMIN_TOKEN,
      sessionSecret: config.SESSION_SECRET,
      providerKeys: providerKeyService,
      surfaceModels: surfaceModelService,
      installs: installService,
      minVersion: minVersionService,
      activation: activationService,
      backendErrors: backendErrorService,
    }),
  );
  app.route(
    '/v1',
    createProxyRoutes({
      providerKeys: providerKeyService,
      surfaceModels: surfaceModelService,
      installs: installService,
      minVersion: minVersionService,
      activation: activationService,
      proxySecret: config.NUGGET_PROXY_SECRET ?? null,
      deepgramGrantKey: config.DEEPGRAM_GRANT_KEY ?? null,
      speechmaticsApiKey: config.SPEECHMATICS_API_KEY ?? null,
      log,
    }),
  );
  app.route('/v1', createActivateRoutes({ activation: activationService, log }));

  // Share-token preview is intentionally UNAUTHENTICATED — the URL is
  // the capability. Mount before the install-auth group so the bearer
  // middleware doesn't reject anonymous callers.
  app.route('/', createModesPreviewRoute({ customModes: customModeService }));

  // Google OAuth redirect callback is hit by a browser after consent, with
  // no install headers — must also mount before the install-auth group.
  if (googleTokenService && googleConfig) {
    app.route(
      '/',
      createGoogleCallbackRoute({ tokens: googleTokenService, config: googleConfig, log }),
    );
  }

  // /v1/modes uses install-bearer auth (X-Install-Id + activation
  // Authorization: Bearer <token>) — same gate as /v1/proxy. Mounted
  // separately from the JWT-based `authed` group below, which serves
  // the web auth surfaces (/workspaces, /artifacts).
  const installAuthed = new Hono<{ Variables: InstallAuthVariables }>();
  installAuthed.use(
    '*',
    requireInstallAuth({ activation: activationService, installs: installService }),
  );
  installAuthed.route(
    '/v1/modes',
    createModesRoutes({
      customModes: customModeService,
      providerKeys: providerKeyService,
      appBaseUrl: config.APP_BASE_URL,
      log,
      ...(modesOverrides?.fetchImpl ? { fetchImpl: modesOverrides.fetchImpl } : {}),
      ...(modesOverrides?.dnsLookup ? { dnsLookup: modesOverrides.dnsLookup } : {}),
    }),
  );
  installAuthed.route(
    '/v1/personas',
    createPersonasRoutes({
      personas: practicePersonaService,
      providerKeys: providerKeyService,
      log,
      ...(modesOverrides?.fetchImpl ? { fetchImpl: modesOverrides.fetchImpl } : {}),
    }),
  );
  if (googleTokenService && googleConfig) {
    installAuthed.route(
      '/v1/integrations/google',
      createGoogleIntegrationRoutes({ tokens: googleTokenService, config: googleConfig, log }),
    );
  }
  app.route('/', installAuthed);

  const authed = new Hono<{ Variables: AuthVariables }>();
  authed.use(
    '*',
    requireAuth({
      secret: config.SESSION_SECRET,
      isSessionRevoked: authService.isSessionRevoked,
    }),
  );
  authed.route('/workspaces', createWorkspaceRoutes({ workspaceService, authService, mailer, log }));
  authed.route('/artifacts', createArtifactRoutes({ artifactService, workspaceService }));

  app.route('/', authed);

  return app;
}

import * as http from "node:http";
import { performance } from 'node:perf_hooks';
import { getRequestListener } from '@hono/node-server';
import * as connection from "./connectionProfile.js";
import { DEFAULT_MAX_BODY_BYTES, normalizeMaxBodyBytes } from './http/io.ts';
import { isLoopbackHost } from './http/serverPolicy.ts';
import { PACKAGED_CONFIGURED_LOCAL_BEARER, PACKAGED_DESKTOP_CONFIGURED_LOCAL_BEARER, PACKAGED_LINUX_LOCAL_BEARER,
  createConfiguredLocalBearerVerifier } from './http/configuredLocalBearerOwner.js';
import { closeHttpServer, recordHttpCliShutdownProgress } from './http/close-server.js';
import { createHttpApp, prewarmHttpRoutes, shutdownHttpRoutes } from './http/routes.ts';
import type { HttpServerOptions, RelaiHttpServer, ResolvedHttpServerOptions } from './http/types.ts';
import { createRelaiCoreRuntime } from './core/runtime.ts';
import { ensureConfig } from './config.js';
// relai-package: legacy-connection-publish begin
import { getConfigPath } from './config.js';
// relai-package: legacy-connection-publish end
import { buildToolManifest } from './mcp/toolManifest.js';
import { resolveConnectionGenerations } from './mcp/connectionGenerations.js';
import { mcpConnectionManager } from './mcp/connectionManager.js';
import { SERVER_INSTANCE_ID } from './mcp/context.js';
import { withHttpTransportTiming } from './transportTiming.ts';
import { hasLiveToolWork } from './toolActivity.js';

const DEFAULT_HTTP_REQUEST_TIMEOUT_MS = 300_000;
const MAX_NODE_TIMEOUT_MS = 2_147_483_647;

function resolveHttpRequestTimeoutMs(maxBodyBytes: unknown): number {
  const bodyBytes = normalizeMaxBodyBytes(maxBodyBytes);
  const scaledTimeoutMs = Math.ceil(DEFAULT_HTTP_REQUEST_TIMEOUT_MS * (bodyBytes / DEFAULT_MAX_BODY_BYTES));
  return Math.min(MAX_NODE_TIMEOUT_MS, Math.max(DEFAULT_HTTP_REQUEST_TIMEOUT_MS, scaledTimeoutMs));
}

function createHttpServer(options: HttpServerOptions, ownsProcessBrowserSessions: boolean): RelaiHttpServer {
  const startupStarted = performance.now();
  const isolated = options.isolated === true
    || Number(options.port) === 0
    || process.env.REL_AI_MCP_ISOLATED === '1';
  const launchEnv = isolated ? {} : connection.readLaunchEnv();
  const savedProfile = isolated ? {} : connection.readConnectionProfile();
  const host = options.host || process.env.REL_AI_MCP_HOST || savedProfile.host || "127.0.0.1";
  const port = Number(options.port ?? process.env.REL_AI_MCP_PORT ?? 3333);
  const token = options.token || process.env.REL_AI_MCP_TOKEN || launchEnv.REL_AI_MCP_TOKEN || "";
  const allowNoAuth = Boolean(options.allowNoAuth || process.env.REL_AI_MCP_ALLOW_NO_AUTH === "1");
  // relai-package: legacy-connection-publish begin
  // connection.json is global state the desktop app and the ChatGPT connector read to
  // find the live server. A second instance (a test, a benchmark, a manual
  // `npm run start:http` on another port) would otherwise silently repoint it.
  const writeProfile = !isolated && options.writeProfile !== false && process.env.REL_AI_MCP_NO_PROFILE_WRITE !== "1";
  // relai-package: legacy-connection-publish end
  const maxBodyBytes = normalizeMaxBodyBytes(options.maxBodyBytes ?? process.env.REL_AI_MCP_MAX_BODY_BYTES);
  // Native folder picker, injected by the Electron launcher (the HTTP server runs
  // in the same process). Absent when the server runs standalone — the endpoint then
  // reports unsupported and the dashboard falls back to manual path entry.
  const pickFolder = typeof options.pickFolder === "function" ? options.pickFolder : null;
  const getBrowserPreview = typeof options.getBrowserPreview === "function" ? options.getBrowserPreview : null;
  const getTaskActivity = typeof options.getTaskActivity === "function" ? options.getTaskActivity : null;
  const getDesktopStatus = typeof options.getDesktopStatus === "function" ? options.getDesktopStatus : null;
  const onDesktopStatusChange = typeof options.onDesktopStatusChange === "function" ? options.onDesktopStatusChange : null;
  const getRuntimeAccess = typeof options.getRuntimeAccess === "function" ? options.getRuntimeAccess : null;
  const resetTaskActivity = typeof options.resetTaskActivity === "function" ? options.resetTaskActivity : null;
  const getRuntimeLogs = typeof options.getRuntimeLogs === "function" ? options.getRuntimeLogs : null;
  const clearRuntimeLogs = typeof options.clearRuntimeLogs === "function" ? options.clearRuntimeLogs : null;
  const onRuntimeLogChange = typeof options.onRuntimeLogChange === "function" ? options.onRuntimeLogChange : null;

  if (!token && !allowNoAuth) {
    throw new Error("REL_AI_MCP_TOKEN is required for the HTTP server. Set a strong token, or set REL_AI_MCP_ALLOW_NO_AUTH=1 for local-only testing.");
  }
  if (allowNoAuth && !isLoopbackHost(host)) {
    throw new Error('REL_AI_MCP_ALLOW_NO_AUTH is permitted only on a loopback bind.');
  }

  // The ordinary Linux desktop package retires the local JS comparison
  // from both listeners. No bind or caller option can reselect it. Keep
  // tokenless loopback development and the separate live tunnel policy.
  const linuxBearer = PACKAGED_LINUX_LOCAL_BEARER && Boolean(token);
  const selectConfiguredBearer = (linuxBearer && !options.getTunnelIds)
    || (PACKAGED_CONFIGURED_LOCAL_BEARER && ownsProcessBrowserSessions
      && Boolean(token) && isLoopbackHost(host) && !options.getTunnelIds);
  const admitConfiguredBearer = selectConfiguredBearer ? createConfiguredLocalBearerVerifier(token) : null;
  // Only ordinary local denial may proceed to the independent tunnel policy.
  const electron = process as NodeJS.Process & { type?: string; parentPort?: unknown };
  const selectDesktopBearer = (linuxBearer && Boolean(options.getTunnelIds))
    || (PACKAGED_DESKTOP_CONFIGURED_LOCAL_BEARER && !ownsProcessBrowserSessions
      && process.platform === 'win32' && Boolean(process.versions.electron)
      && electron.type === 'utility' && Boolean(electron.parentPort)
      && host === '127.0.0.1' && Boolean(options.token) && options.writeProfile === false
      && typeof options.getTunnelIds === 'function');
  const admitDesktopConfiguredBearer = selectDesktopBearer ? createConfiguredLocalBearerVerifier(token) : null;
  if ((selectConfiguredBearer && typeof admitConfiguredBearer !== 'function')
      || (selectDesktopBearer && typeof admitDesktopConfiguredBearer !== 'function')) {
    throw new Error('Installed local MCP bearer owner unavailable.');
  }

  const nativeMonthlyAnalytics = ownsProcessBrowserSessions && !isolated && host === '127.0.0.1'
    && options.writeProfile === false && Boolean(token) && process.env.REL_AI_MCP_PARENT_CONTROL === '1';
  const configurationStarted = performance.now();
  ensureConfig();
  const coreRuntime = createRelaiCoreRuntime({
    isolated,
    stopManagedProcessesOnShutdown: options.stopManagedProcessesOnClose !== false,
    ownsProcessBrowserSessions,
    nativeMonthlyAnalytics,
    ownsProcessWorkWriter:ownsProcessBrowserSessions && !isolated
  });
  const configurationMs = performance.now() - configurationStarted;
  const coreRuntimeStarted = performance.now();
  const coreStartup = coreRuntime.start();
  const coreRuntimeMs = performance.now() - coreRuntimeStarted;
  const runtimeConfig = coreStartup.config as Record<string, unknown>;
  const manifestStarted = performance.now();
  const manifest = buildToolManifest(runtimeConfig);
  let acceptingRequests = true;
  const generations = resolveConnectionGenerations(runtimeConfig, { token, host, port, cancelled: () => !acceptingRequests });
  const configure = (value: { credentialGeneration: number; configurationGeneration: number }) => mcpConnectionManager.configure({
    serverInstanceId: SERVER_INSTANCE_ID,
    credentialGeneration: value.credentialGeneration,
    configurationGeneration: value.configurationGeneration,
    manifest
  });
  if (!(generations instanceof Promise)) configure(generations);
  const manifestMs = performance.now() - manifestStarted;
  const routeOptions: ResolvedHttpServerOptions = {
    ...options,
    host,
    port,
    token,
    allowNoAuth,
    admitConfiguredBearer,
    admitDesktopConfiguredBearer,
    readNativeMonthlyAnalytics: nativeMonthlyAnalytics ? coreRuntime.readNativeMonthlyAnalytics : undefined,
    maxBodyBytes,
    ...(pickFolder ? { pickFolder } : {}),
    ...(getBrowserPreview ? { getBrowserPreview } : {}),
    ...(getTaskActivity ? { getTaskActivity } : {}),
    ...(getDesktopStatus ? { getDesktopStatus } : {}),
    ...(onDesktopStatusChange ? { onDesktopStatusChange } : {}),
    ...(getRuntimeAccess ? { getRuntimeAccess } : {}),
    ...(resetTaskActivity ? { resetTaskActivity } : {}),
    ...(getRuntimeLogs ? { getRuntimeLogs } : {}),
    ...(clearRuntimeLogs ? { clearRuntimeLogs } : {}),
    ...(onRuntimeLogChange ? { onRuntimeLogChange } : {})
  };
  Object.defineProperties(routeOptions, {
    admitConfiguredBearer: {writable:false,configurable:false},
    admitDesktopConfiguredBearer: {writable:false,configurable:false},
    readNativeMonthlyAnalytics: {writable:false,configurable:false}
  });

  const httpSetupStarted = performance.now();
  const app = createHttpApp(routeOptions);
  let prewarm: ReturnType<typeof setImmediate> | null = null;
  let processPruning: Promise<unknown> = Promise.resolve();
  const admittedRequests = new Set<Promise<Response>>();
  const requestListener = getRequestListener((request, env) => {
    if (!acceptingRequests) return new Response(null, { status: 503 });
    const pending = Promise.resolve(app.fetch(request, env));
    admittedRequests.add(pending);
    // A disconnected socket is not proof that its admitted handler settled.
    // The handler may still be publishing Work, so retain its actual promise.
    void pending.then(() => admittedRequests.delete(pending), () => admittedRequests.delete(pending));
    return pending;
  }, {
    hostname: host,
    overrideGlobalObjects: false,
    autoCleanupIncoming: false
  });
  const server = http.createServer((req, res) => withHttpTransportTiming(req, res, () => requestListener(req, res))) as RelaiHttpServer;
  server.startupTimings = {
    configurationMs,
    coreRuntimeMs,
    ...numericTimingRecord(coreStartup.startupTimings),
    manifestMs,
    httpSetupMs: performance.now() - httpSetupStarted,
    beforeListenMs: performance.now() - startupStarted
  };

  let resolveShutdown: (value: unknown) => void = () => {};
  const shutdownPromise = new Promise<unknown>(resolve => { resolveShutdown = resolve; });
  const closeServer = server.close.bind(server);
  let preListenKeyPending = generations instanceof Promise;
  server.close = callback => {
    acceptingRequests = false;
    if (prewarm) clearImmediate(prewarm);
    // The CLI closes through the callback API. Only a cancelled, contended
    // startup has intentionally never called listen(); all other errors stand.
    if (callback && preListenKeyPending && !server.listening) {
      return closeServer(error => {
        if (error && 'code' in error && error.code === 'ERR_SERVER_NOT_RUNNING') return callback();
        callback(error);
      });
    }
    return closeServer(callback);
  };
  server.on('close', () => {
    acceptingRequests = false;
    recordHttpCliShutdownProgress('listener-closed');
    void (async () => {
      // A closed, not-yet-listening server can still hold a key publication descriptor.
      if (generations instanceof Promise) await generations.catch(() => {});
      const requests = await Promise.allSettled([...admittedRequests, processPruning]);
      recordHttpCliShutdownProgress('requests-settled');
      const transportCleanup = await Promise.allSettled([
        shutdownHttpRoutes(),
        mcpConnectionManager.shutdown('http_server_closed')
      ]);
      recordHttpCliShutdownProgress('transport-settled');
      const runtimeCleanup = await coreRuntime.shutdown();
      recordHttpCliShutdownProgress('core-settled');
      const errors = [...runtimeCleanup.errors];
      for (const request of requests) {
        if (request.status === 'rejected') errors.push({ step: 'httpRequest', error: shutdownErrorMessage(request.reason) });
      }
      if (transportCleanup[0]?.status === 'rejected') {
        errors.push({ step: 'mcpTransport', error: shutdownErrorMessage(transportCleanup[0].reason) });
      }
      if (transportCleanup[1]?.status === 'rejected') {
        errors.push({ step: 'mcpConnectionManager', error: shutdownErrorMessage(transportCleanup[1].reason) });
      }
      return errors.length === runtimeCleanup.errors.length
        ? runtimeCleanup
        : { ...runtimeCleanup, clean: false, errors };
    })().then(resolveShutdown, error => resolveShutdown({
      clean: false, errors: [{ step: 'httpShutdown', error: shutdownErrorMessage(error) }]
    }));
  });
  // Before close, this remains pending rather than issuing an implicit clean
  // receipt. A forced socket close still joins the admitted handlers above.
  server.waitForShutdown = () => shutdownPromise;
  if (ownsProcessBrowserSessions) {
    // The standalone listener outcome and final transport/core result are
    // independent. A force-closed stream must retain its member even after
    // the core eventually drains successfully.
    let finished:ReturnType<NonNullable<typeof server.closeStandaloneWorkTransport>>|undefined;
    const closeWorkTransport=()=>finished ??= (async()=>{
      const result=await closeHttpServer(server) as {closed:boolean;forced:boolean};
      if(!result.closed)recordHttpCliShutdownProgress('listener-failed');
      const cleanup=await shutdownPromise as {clean?:boolean;errors?:Array<{step:string;error:string}>};
      const owner=await coreRuntime.finishWorkTransport(result.closed && !result.forced && cleanup?.clean===true);
      if(!owner && result.closed && cleanup?.clean===true){
        return {result,cleanup:{...cleanup,clean:false,errors:[...(cleanup.errors ?? []),
          {step:'taskHistory',error:'Work writer retirement was not confirmed.'}]}};
      }
      return {result,cleanup};
    })();
    server.closeStandaloneWorkTransport = closeWorkTransport;
    // A snapshot returned over HTTP cannot guard a later close. The real
    // listener checks its own admitted handlers and Work tracker, and closes
    // admission in the same JS turn. Busy/refused attempts have no effect.
    // This is not a desktop close intent, launcher receipt, or proof that a
    // different process has stopped. It is never exposed as a network route.
    server.tryDrainIdleStandaloneWorkTransport = () => {
      if (isolated || finished || !acceptingRequests || !server.listening
          || admittedRequests.size !== 0 || hasLiveToolWork()) return null;
      acceptingRequests = false;
      return (async () => {
        try {
          const { result, cleanup } = await closeWorkTransport();
          if (!result.closed || result.forced || cleanup?.clean !== true || hasLiveToolWork()) {
            return false;
          }
          const history = await import('./taskHistoryStore.ts');
          return !hasLiveToolWork() && history.workHistoryIdleForRetirement();
        } catch {
          return false;
        }
      })();
    };
  }

  // Keep a finite total receive bound for slow clients, but scale it with the body
  // size the server explicitly accepts so raising the payload limit does not make
  // legitimate uploads proportionally more likely to time out.
  server.requestTimeout = resolveHttpRequestTimeoutMs(maxBodyBytes);
  server.headersTimeout = 15_000;
  server.keepAliveTimeout = 5_000;
  server.maxHeadersCount = 100;

  server.on("clientError", (_error, socket) => {
    socket.end("HTTP/1.1 400 Bad Request\r\n\r\n");
  });
  server.on('error', (error: NodeJS.ErrnoException) => {
    mcpConnectionManager.markFailed(error);
    if (error.code === 'EADDRINUSE') {
      console.error(`[rel-ai-mcp] Port ${port} is already in use. Stop the other process or use --port to pick a different port.`);
    } else {
      console.error(`[rel-ai-mcp] Server error: ${error.message}`);
    }
    if (options.exitOnError === false) return;
    process.exit(1);
  });

  const listenStarted = performance.now();
  const listen = () => server.listen(port, host, () => {
    server.startupTimings.listenMs = performance.now() - listenStarted;
    server.startupTimings.localReadyMs = performance.now() - startupStarted;
    mcpConnectionManager.markReady();
    const address = server.address();
    const actualPort = address && typeof address === "object" ? address.port : port;
    console.error(`[rel-ai-mcp] HTTP server listening on http://${host}:${actualPort}`);
    // relai-package: legacy-connection-publish begin
    if (writeProfile) {
      const previousPort = Number(savedProfile.port || 0);
      if (previousPort && previousPort !== actualPort) {
        console.error(`[rel-ai-mcp] Notice: repointing the saved connector profile from port ${previousPort} to ${actualPort}. Start with --no-profile-write to leave it untouched.`);
      }
      connection.writeConnectionProfile({ host, port: actualPort, configPath: getConfigPath() });
    }
    // relai-package: legacy-connection-publish end
    const summary = connection.buildConnectionSummary({ host, port: actualPort, token, includeTokenInUrls: false, tunnelId: savedProfile.tunnelId || '' });
    console.error(`[rel-ai-mcp] Dashboard: ${summary.dashboardUrl}`);
    console.error(`[rel-ai-mcp] Local MCP: ${summary.localMcpUrl}`);
    console.error('[rel-ai-mcp] ChatGPT connectivity is provided only by OpenAI Secure MCP Tunnel.');
    prewarm = setImmediate(() => {
      prewarm = null;
      if (!acceptingRequests) return;
      void prewarmHttpRoutes().catch(error => debugStartupPrewarm('MCP transport', error));
      if (!isolated) {
        processPruning = import('./processManager.js')
          .then(module => module.pruneManagedProcesses(runtimeConfig))
          .catch(error => debugStartupPrewarm('managed-process cleanup', error));
      }
    });
    if (!token) {
      console.error("[rel-ai-mcp] Notice: HTTP auth is disabled. Use only on a trusted local network.");
    }
  });
  if (generations instanceof Promise) {
    void generations.then(value => {
      preListenKeyPending = false;
      if (!acceptingRequests || !value) return;
      configure(value);
      listen();
    }).catch(error => {
      preListenKeyPending = false;
      if (!acceptingRequests) return;
      server.close();
      server.emit('error', error);
    });
  } else {
    listen();
  }

  return server;
}

function startHttpServer(options: HttpServerOptions = {}): RelaiHttpServer {
  return createHttpServer(options,false);
}

// Only the one-server CLI owns the process-wide local browser registries.
function startStandaloneHttpServer(options: HttpServerOptions = {}): RelaiHttpServer {
  return createHttpServer(options,true);
}

function numericTimingRecord(value: unknown): Record<string, number> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
  return Object.fromEntries(Object.entries(value as Record<string, unknown>)
    .filter((entry): entry is [string, number] => typeof entry[1] === 'number' && Number.isFinite(entry[1])));
}

function debugStartupPrewarm(component: string, error: unknown): void {
  if (!process.env.REL_AI_MCP_DEBUG) return;
  console.error(`[rel-ai-mcp] ${component} prewarm failed: ${shutdownErrorMessage(error)}`);
}

function shutdownErrorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}

export { resolveHttpRequestTimeoutMs, startHttpServer, startStandaloneHttpServer };

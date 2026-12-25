import path from 'node:path';
import { importResourceModule, resolveResourcePath } from './resource-path.js';
import { applyRuntimeLogChange } from './runtime-log-snapshot.js';
import { projectServiceActivityEvent, projectServiceActivitySnapshot } from './service-activity-projection.js';

const parentPort = process.parentPort;
if (!parentPort) throw new Error('Rel.AI service process requires an Electron utility-process parent port.');

const LISTEN_TIMEOUT_MS = 10_000;
const SHUTDOWN_CLEANUP_TIMEOUT_MS = 5_000;
const MAX_PENDING_CLIPBOARD_READS = 64;

let httpModulePromise = null;
let toolActivityPromise = null;
let dashboardSessionsPromise = null;
let coreDesktopOperationsPromise = null;
let desktopManagerPromise = null;
let desktopProjectBridgePromise = null;
let browserDriverPromise = null;
let browserBridgePromise = null;
let loadedToolActivity = null;
let unsubscribeActivity = null;

let httpServer = null;
let clipboardReadsOpen = false;
let installedClipboardRequired = false;
let activeToken = '';
let activePort = 0;
let lifecycleQueue = Promise.resolve();
let desktopContext = {
  status: null,
  runtimeAccess: { blocked: false, errorCode: '', message: '' },
  runtimeLogs: { available: true, revision: 0, count: 0, entries: [] },
  reducedBackgroundWork: false
};
let nativeRequestSequence = 0;
const pendingNativeRequests = new Map();
const runtimeLogListeners = new Set();
const desktopStatusListeners = new Set();

parentPort.on('message', event => {
  const message = event?.data || {};
  if (message.type === 'request') {
    void handleRequest(message);
    return;
  }
  if (message.type === 'context') {
    // This comes only from the existing owning Main message port. A
    // subsequent context update cannot downgrade the selected generation.
    if (message.installedClipboard === true) installedClipboardRequired = true;
    updateDesktopContext(message.context);
    return;
  }
  if (message.type === 'native-event') {
    if (message.event?.resource === 'goal' && message.event.type === 'account_signed_in') {
      const tunnelId = String(message.event.tunnelId || '');
      if ((desktopContext.tunnelConnections || []).some(item => item.tunnelId === tunnelId && item.enabled !== false)) {
        void loadCoreDesktopOperations().then(core => core.resumeDesktopGoalsForAccount(tunnelId))
          .catch(error => post({ type: 'log', level: 'warning', message: `Goal sign-in event failed: ${errorMessage(error)}` }));
      }
      return;
    }
    void loadBrowserDriver()
      .then(browserDriver => browserDriver.dispatchBrowserNativeEvent(message.event || {}))
      .catch(error => post({ type: 'log', level: 'warning', message: `Browser event bridge failed: ${errorMessage(error)}` }));
    return;
  }
  if (message.type === 'native-clipboard-check') {
    checkInstalledClipboard(message);
    return;
  }
  if (message.type === 'native-response') settleNativeRequest(message);
});

async function handleRequest(message) {
  const id = String(message.id || '');
  try {
    const result = await dispatchRequest(String(message.method || ''), message.payload || {});
    post({ type: 'response', id, ok: true, result });
  } catch (error) {
    post({
      type: 'response',
      id,
      ok: false,
      error: {
        message: errorMessage(error),
        code: String(error?.code || '')
      }
    });
  }
}

async function dispatchRequest(method, payload) {
  if (method === 'start') return runLifecycle(() => startService(payload));
  if (method === 'stop') return runLifecycle(stopService);
  if (method === 'dashboard-bootstrap') return createDashboardBootstrap();
  if (method === 'activity-snapshot') return projectServiceActivitySnapshot((await loadToolActivity()).getToolActivity());
  if (method === 'desktop-local-usage') return (await loadCoreDesktopOperations()).getDesktopLocalUsage(payload.month);
  if (method === 'desktop-onboarding-handoff') return (await loadCoreDesktopOperations()).markDesktopOnboardingHandoff();
  if (method === 'desktop-task-code-workspace') return (await loadCoreDesktopOperations()).getDesktopTaskCodeWorkspace(payload);
  if (method === 'desktop-task-code-diff') return (await loadCoreDesktopOperations()).readDesktopTaskCodeDiff(payload);
  if (method === 'desktop-task-code-workspace-path') return (await loadCoreDesktopOperations()).getDesktopTaskCodeWorkspacePath(payload);
  throw new Error(`Unknown service-process request: ${method}`);
}

function runLifecycle(action) {
  const next = lifecycleQueue.then(action, action);
  lifecycleQueue = next.catch(() => {});
  return next;
}

async function startService(payload = {}) {
  if (httpServer?.listening) {
    publishActivitySnapshot();
    return { ok: true, port: activePort };
  }
  const host = String(payload.host || '127.0.0.1');
  const port = Number(payload.port || 3333);
  const token = String(payload.token || '');
  let server = null;
  try {
    const [httpModule, toolActivity, desktopProjects] = await Promise.all([
      loadHttpModule(),
      loadToolActivity(),
      loadDesktopProjectBridge(),
      loadDesktopManager(),
      loadBrowserBridge()
    ]);
    const packagedLinux = process.platform === 'linux' && process.arch === 'x64'
      && typeof process.resourcesPath === 'string'
      && resolveResourcePath('src/httpServer.ts') === path.join(process.resourcesPath,'src','httpServer.ts');
    const probeDesktopSystemGitVersion = packagedLinux
      ? (await importResourceModule('src/core/desktopGitVersionProbe.js')).createDesktopGitVersionProbe()
      : undefined;
    server = httpModule.startHttpServer({
      host,
      port,
      token,
      getTunnelIds: () => (desktopContext.tunnelConnections || []).filter(item => item.enabled !== false).map(item => item.tunnelId),
      publicUrl: '',
      exitOnError: false,
      writeProfile: false,
      pickFolder: () => callNative('pickFolder'),
      getProjectFileAccess: () => desktopProjects.readFileAccess(),
      openProjectFolder: alias => desktopProjects.openFolder(alias),
      getBrowserPreview: () => callNative('browserPreview'),
      getTaskActivity: () => toolActivity.getToolActivity(),
      getDesktopStatus: () => desktopContext.status,
      ...(probeDesktopSystemGitVersion ? { probeDesktopSystemGitVersion } : {}),
      onDesktopStatusChange: listener => {
        if (typeof listener !== 'function') return () => {};
        desktopStatusListeners.add(listener);
        return () => desktopStatusListeners.delete(listener);
      },
      getRuntimeAccess: () => desktopContext.runtimeAccess,
      resetTaskActivity: () => {
        toolActivity.resetToolActivity();
        return { ok: true };
      },
      getRuntimeLogs: options => runtimeLogSnapshot(options),
      clearRuntimeLogs: () => callNative('clearRuntimeLogs'),
      onRuntimeLogChange: listener => {
        if (typeof listener !== 'function') return () => {};
        runtimeLogListeners.add(listener);
        return () => runtimeLogListeners.delete(listener);
      }
    });
    const actualPort = await waitForListening(server);
    httpServer = server;
    clipboardReadsOpen = true;
    activeToken = token;
    activePort = actualPort;
    publishActivitySnapshot();
    return { ok: true, port: actualPort };
  } catch (error) {
    try { server?.closeAllConnections?.(); } catch {}
    if (server) await closeHttpServer(server).catch(() => {});
    httpServer = null;
    activeToken = '';
    activePort = 0;
    throw error;
  }
}

async function closeHttpServer(server) {
  const runtime = await importResourceModule('src/http/close-server.js');
  return runtime.closeHttpServer(server);
}

async function stopService() {
  clipboardReadsOpen = false;
  const clipboardTerminals = [];
  for (const request of pendingNativeRequests.values()) {
    if (request.clipboardRead) {
      request.clipboardRead.stopping = true;
      request.clipboardRead.notifyCancel?.();
      clipboardTerminals.push(request.clipboardRead.terminal);
    } else {
      request.cancel('Rel.AI service is stopping.');
    }
  }
  // Join concurrently with HTTP and core cleanup. Neither an abort nor the
  // caller's hard timeout is a terminal reply from the native owner.
  const clipboardDrain = waitForClipboardTerminals(clipboardTerminals);
  const ownedServer = httpServer;
  httpServer = null;
  activeToken = '';
  activePort = 0;
  const localService = await closeHttpServer(ownedServer);
  const shutdownResult = ownedServer?.waitForShutdown
    ? await waitForShutdownCleanup(ownedServer)
    : null;
  const runtimeCleanup = normalizeRuntimeCleanup(shutdownResult);
  if (dashboardSessionsPromise) {
    const dashboardSessions = await dashboardSessionsPromise.catch(() => null);
    dashboardSessions?.clearDashboardSessions?.();
  }
  publishActivitySnapshot();
  const clipboardClean = await clipboardDrain;
  const clean = localService.closed !== false && runtimeCleanup.clean !== false && clipboardClean;
  const errors = clipboardClean ? runtimeCleanup.errors : [
    ...runtimeCleanup.errors,
    { step: 'clipboardRead', error: 'Native Clipboard Read completion was not confirmed.' }
  ];
  return {
    ok: clean,
    cleanup: {
      clean,
      managedProcesses: runtimeCleanup.managedProcesses,
      localService,
      repositoryIntelligence: runtimeCleanup.repositoryIntelligence,
      ...(errors.length ? { errors } : {}),
      ...(runtimeCleanup.reported ? {} : { runtimeCleanupReported: false })
    }
  };
}

async function waitForClipboardTerminals(terminals) {
  if (terminals.length === 0) return true;
  let timer;
  try {
    return await Promise.race([
      Promise.all(terminals).then(() => true),
      new Promise(resolve => { timer = setTimeout(() => resolve(false), SHUTDOWN_CLEANUP_TIMEOUT_MS); })
    ]);
  } finally {
    clearTimeout(timer);
  }
}

async function waitForShutdownCleanup(server) {
  let timer = null;
  try {
    return await Promise.race([
      Promise.resolve(server.waitForShutdown()),
      new Promise(resolve => {
        timer = setTimeout(() => resolve({
          clean: false,
          managedProcesses: { attempted: 0, stopped: 0, orphaned: 1 },
          repositoryIntelligence: { closed: false },
          errors: [{ step: 'runtimeCleanup', error: `Runtime cleanup did not finish within ${SHUTDOWN_CLEANUP_TIMEOUT_MS / 1000} seconds.` }]
        }), SHUTDOWN_CLEANUP_TIMEOUT_MS);
      })
    ]);
  } finally {
    if (timer) clearTimeout(timer);
  }
}

function normalizeRuntimeCleanup(value) {
  const reported = Boolean(value && typeof value === 'object');
  const cleanup = reported ? value : {};
  return {
    reported,
    clean: cleanup.clean !== false,
    managedProcesses: cleanup.managedProcesses || {
      attempted: 0,
      stopped: 0,
      orphaned: 0,
      delegated: true
    },
    repositoryIntelligence: cleanup.repositoryIntelligence || {
      closed: true,
      delegated: true
    },
    errors: Array.isArray(cleanup.errors) ? cleanup.errors : []
  };
}

async function createDashboardBootstrap() {
  if (!httpServer?.listening || !activeToken || !activePort) throw new Error('Local service is not running.');
  const dashboardSessions = await loadDashboardSessions();
  return {
    ok: true,
    port: activePort,
    bootstrap: dashboardSessions.createDashboardBootstrap(activeToken)
  };
}

function updateDesktopContext(next = {}) {
  const hasStatus = Object.hasOwn(next, 'status');
  desktopContext = {
    ...desktopContext,
    ...(hasStatus ? { status: next.status } : {}),
    ...(Object.hasOwn(next, 'runtimeAccess') ? { runtimeAccess: next.runtimeAccess } : {}),
    ...(Object.hasOwn(next, 'tunnelConnections') ? { tunnelConnections: next.tunnelConnections } : {}),
    ...(Object.hasOwn(next, 'runtimeLogs') ? { runtimeLogs: next.runtimeLogs } : {}),
    ...(Object.hasOwn(next, 'reducedBackgroundWork') ? { reducedBackgroundWork: next.reducedBackgroundWork === true } : {})
  };
  process.env.REL_AI_REDUCED_BACKGROUND_WORK = desktopContext.reducedBackgroundWork ? '1' : '';
  if (hasStatus) {
    for (const listener of [...desktopStatusListeners]) {
      try { listener(desktopContext.status); } catch {}
    }
  }
  if (next.runtimeLogChange) {
    desktopContext.runtimeLogs = applyRuntimeLogChange(desktopContext.runtimeLogs, next.runtimeLogChange);
    for (const listener of [...runtimeLogListeners]) {
      try { listener(next.runtimeLogChange); } catch {}
    }
  }
  if (next.transportEvent) {
    void loadCoreDesktopOperations()
      .then(coreDesktopOperations => coreDesktopOperations.recordDesktopTransportEvent(next.transportEvent))
      .catch(error => post({ type: 'log', level: 'warning', message: `Desktop transport telemetry failed: ${errorMessage(error)}` }));
  }
}

function runtimeLogSnapshot(options = {}) {
  const snapshot = desktopContext.runtimeLogs || { available: true, revision: 0, count: 0, entries: [] };
  const entries = Array.isArray(snapshot.entries) ? snapshot.entries : [];
  const limit = Math.max(1, Math.min(entries.length || 1, Number(options.limit || entries.length || 1)));
  return { ...snapshot, entries: entries.slice(-limit) };
}

function callNative(method, payload = {}, options = {}, owner) {
  const id = `native-${++nativeRequestSequence}`;
  const action = method === 'desktopOperation' ? String(payload.action || '').trim() : '';
  const clipboardRead = action === 'clipboard_read';
  const installedClipboard = installedClipboardRequired && (clipboardRead || action === 'clipboard_write');
  const clipboardRetirement = clipboardRead || installedClipboard;
  const signal = installedClipboard ? owner?.signal : options.signal;
  if (signal?.aborted) return Promise.reject(clipboardRetirement ? signal.reason : nativeCancelledError(signal.reason));
  if (clipboardRetirement) {
    const unavailable = () => installedClipboard ? installedClipboardError()
      : new Error('Native Clipboard Read is unavailable until the previous read completes.');
    if (installedClipboard && (typeof owner?.workspace !== 'string' || !owner.workspace
      || typeof owner.check !== 'function')) return Promise.reject(unavailable());
    if (!clipboardReadsOpen) return Promise.reject(unavailable());
    let active = 0;
    for (const { clipboardRead: prior } of pendingNativeRequests.values()) {
      if (prior && (++active >= MAX_PENDING_CLIPBOARD_READS || prior.timedOut || prior.stopping || prior.installed?.unretired)) {
        return Promise.reject(unavailable());
      }
    }
  }
  return new Promise((resolve, reject) => {
    const timeoutMs = nativeRequestTimeoutMs(method, payload);
    const finish = () => {
      const entry = pendingNativeRequests.get(id);
      if (!entry) return false;
      pendingNativeRequests.delete(id);
      clearTimeout(entry.timer);
      if (entry.signal && entry.onAbort) entry.signal.removeEventListener('abort', entry.onAbort);
      return true;
    };
    let cancellationSent = false;
    const notifyCancel = () => {
      if (cancellationSent) return;
      cancellationSent = true;
      post({ type: 'native-cancel', id });
    };
    const cancel = reason => {
      if (!finish()) return;
      notifyCancel();
      reject(nativeCancelledError(reason));
    };
    const onAbort = clipboardRetirement ? notifyCancel : () => cancel(signal?.reason);
    let clipboardState = null;
    if (clipboardRetirement) {
      const terminal = Promise.withResolvers();
      clipboardState = {
        terminal: terminal.promise, settled: terminal.resolve, notifyCancel, timedOut: false, stopping: false,
        ...(installedClipboard ? {
          installed: { action, check: owner.check, sequence: 0, rechecked: false, started: false, unretired: false }
        } : {})
      };
    }
    const timer = timeoutMs > 0 ? setTimeout(() => {
      if (clipboardState) {
        const entry = pendingNativeRequests.get(id);
        if (!entry) return;
        // The caller is done, but retirement still needs this exact native
        // terminal. Retain no clipboard data, caller promise, or signal here.
        clipboardState.timedOut = true;
        clearClipboardCaller(entry);
      } else if (!finish()) return;
      notifyCancel();
      reject(installedClipboard ? installedClipboardError(clipboardState.installed)
        : new Error(`Native desktop request timed out: ${method}`));
    }, timeoutMs) : null;
    timer?.unref?.();
    pendingNativeRequests.set(id, {
      resolve, reject, timer, signal, onAbort, cancel: clipboardRetirement ? null : cancel, clipboardRead: clipboardState
    });
    signal?.addEventListener('abort', onAbort, { once: true });
    post({
      type: 'native-request', id, method, payload,
      ...(installedClipboard ? { clipboardTurn: { version: 1, workspace: owner.workspace } } : {})
    });
  });
}

function clearClipboardCaller(entry) {
  entry.clipboardRead.notifyCancel = null;
  if (entry.clipboardRead.installed) entry.clipboardRead.installed.check = null;
  clearTimeout(entry.timer);
  if (entry.signal && entry.onAbort) entry.signal.removeEventListener('abort', entry.onAbort);
  Object.assign(entry, { timer: null, resolve: null, reject: null, signal: null, onAbort: null });
}

function installedClipboardError(turn) {
  const code = turn?.action === 'clipboard_write' && turn.started
    ? 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN' : 'NATIVE_DESKTOP_TURN_UNAVAILABLE';
  return Object.assign(new Error(code), { code });
}

function checkInstalledClipboard(message) {
  const { id, sequence, phase } = message;
  const entry = typeof id === 'string' ? pendingNativeRequests.get(id) : null;
  const clipboard = entry?.clipboardRead;
  const turn = clipboard?.installed;
  if (!turn || !Number.isSafeInteger(sequence) || sequence !== turn.sequence + 1
    || (phase !== 'recheck' && phase !== 'started')) return;
  turn.sequence = sequence;
  let ok = false;
  if (!clipboard.timedOut && !clipboard.stopping && !turn.unretired && !entry.signal?.aborted
    && !turn.denied && typeof turn.check === 'function' && (phase !== 'started' || (turn.rechecked && !turn.started))) {
    try {
      // Re-enter the actual pending handler's live policy/abort fence. No
      // scope from Main or Rust is used to construct another admission.
      turn.check();
      entry.signal?.throwIfAborted();
      if (phase === 'started') turn.started = true;
      else turn.rechecked = true;
      ok = true;
    } catch {}
  }
  if (!ok) turn.denied = true;
  post({ type: 'native-clipboard-checked', id, sequence, phase, ok });
}

function settleNativeRequest(message) {
  const id = String(message.id || '');
  const entry = pendingNativeRequests.get(id);
  if (!entry || (entry.clipboardRead && (message.id !== id || typeof message.ok !== 'boolean'))) return;
  const turn = entry.clipboardRead?.installed;
  if (turn) {
    if (turn.unretired || typeof message.clipboardRetired !== 'boolean') return;
    if (!message.clipboardRetired || (message.ok && !turn.started)) {
      // An unconfirmed owner may still affect the clipboard. Report loss
      // once, but leave the existing retirement/writer barrier in place.
      turn.unretired = true;
      entry.reject?.(turn.action === 'clipboard_read' && entry.signal?.aborted
        ? entry.signal.reason : installedClipboardError(turn));
      clearClipboardCaller(entry);
      return;
    }
  }
  pendingNativeRequests.delete(id);
  clearTimeout(entry.timer);
  if (entry.signal && entry.onAbort) entry.signal.removeEventListener('abort', entry.onAbort);
  if (entry.clipboardRead) {
    entry.clipboardRead.settled();
    if (entry.clipboardRead.timedOut) return;
    if (turn?.action !== 'clipboard_write'
      && (entry.signal?.aborted || entry.clipboardRead.stopping || (message.ok && turn?.denied))) {
      entry.reject(entry.signal?.aborted ? entry.signal.reason
        : turn ? installedClipboardError(turn) : nativeCancelledError('Rel.AI service is stopping.'));
      return;
    }
  }
  if (message.ok) {
    if (turn?.action === 'clipboard_read') {
      try { turn.check(); }
      catch { entry.reject(installedClipboardError(turn)); return; }
    }
    entry.resolve(message.result);
  } else {
    const error = new Error(String(message.error?.message || 'Native desktop request failed.'));
    if (message.error?.code) error.code = String(message.error.code);
    entry.reject(error);
  }
}

function nativeRequestTimeoutMs(method, payload) {
  // The user, rather than a machine operation, decides when the picker finishes.
  if (method === 'pickFolder') return 0;
  const requested = Number(payload?.timeoutMs);
  // Stop recovery includes navigation, authenticated reads, control readiness,
  // and stop readback. Its bounded stages can also exceed a normal read's budget.
  if (method === 'goalProtocol') return ['continue', 'stop_stalled', 'evaluate'].includes(payload?.action) ? 120_000 : 40_000;
  if (method === 'browserOperation' && Number.isFinite(requested)) {
    return Math.max(5_000, Math.min(35_000, Math.floor(requested) + 5_000));
  }
  return 30_000;
}

function nativeCancelledError(reason) {
  const error = new Error(reason instanceof Error ? reason.message : String(reason || 'Browser operation cancelled.'));
  error.code = 'BROWSER_OPERATION_CANCELLED';
  return error;
}

function publishActivitySnapshot() {
  if (!loadedToolActivity) return;
  post({
    type: 'activity',
    event: { phase: 'snapshot', snapshot: projectServiceActivitySnapshot(loadedToolActivity.getToolActivity()) }
  });
}

function loadHttpModule() {
  httpModulePromise ||= importResourceModule('src/httpServer.ts');
  return httpModulePromise;
}

function loadToolActivity() {
  if (!toolActivityPromise) {
    toolActivityPromise = importResourceModule('src/toolActivity.js').then(toolActivity => {
      loadedToolActivity = toolActivity;
      unsubscribeActivity ||= toolActivity.onToolActivity(event => {
        const projected = projectServiceActivityEvent(event);
        if (projected) post({ type: 'activity', event: projected });
      });
      return toolActivity;
    });
  }
  return toolActivityPromise;
}

function loadDashboardSessions() {
  dashboardSessionsPromise ||= importResourceModule('src/http/dashboardSessions.ts');
  return dashboardSessionsPromise;
}

function loadCoreDesktopOperations() {
  coreDesktopOperationsPromise ||= importResourceModule('src/core/desktop-operations.ts');
  return coreDesktopOperationsPromise;
}

function loadDesktopProjectBridge() {
  desktopProjectBridgePromise ||= importResourceModule('src/http/desktop-project-rust-bridge.js')
    .then(({ createDesktopProjectRustBridge }) => createDesktopProjectRustBridge({
      executable: resolveResourcePath(path.join(
        'bin', 'relai-native', 'desktop-backend', process.platform === 'win32' ? 'relai-mcp.exe' : 'relai-mcp'
      )),
      configPath: process.env.REL_AI_MCP_CONFIG,
      environment: process.env
    }));
  return desktopProjectBridgePromise;
}

function loadDesktopManager() {
  if (!desktopManagerPromise) {
    desktopManagerPromise = importResourceModule('src/desktopManager.ts').then(desktopManager => {
      desktopManager.configureDesktopNativeBridge((payload, options, owner) => callNative('desktopOperation', payload, options, owner));
      return desktopManager;
    });
  }
  return desktopManagerPromise;
}

function loadBrowserBridge() {
  if (!browserBridgePromise) {
    browserBridgePromise = Promise.all([
      importResourceModule('src/browser/nativeBridge.ts'),
      importResourceModule('src/chatgptGoalProtocol.js')
    ]).then(([browserBridge, protocol]) => {
      browserBridge.configureBrowserNativeBridge((payload, options) => callNative('browserOperation', payload, options));
      protocol.configureGoalBrowserTransport((payload, options) => callNative('goalProtocol', payload, options));
    });
  }
  return browserBridgePromise;
}

function loadBrowserDriver() {
  browserDriverPromise ||= importResourceModule('src/browser/browserDriver.ts');
  return browserDriverPromise;
}

function waitForListening(server, timeoutMs = LISTEN_TIMEOUT_MS) {
  if (server?.listening) return Promise.resolve(server.address().port);
  return new Promise((resolve, reject) => {
    const onListening = () => finish(() => resolve(server.address().port));
    const onError = error => finish(() => reject(error));
    const timer = setTimeout(() => finish(() => reject(new Error(
      `Local Rel.AI HTTP server did not begin listening within ${Math.round(timeoutMs / 1000)} seconds.`
    ))), Math.max(1, Number(timeoutMs || LISTEN_TIMEOUT_MS)));
    server.once('listening', onListening);
    server.once('error', onError);
    function finish(action) {
      clearTimeout(timer);
      server.off('listening', onListening);
      server.off('error', onError);
      action();
    }
  });
}

function post(message) {
  parentPort.postMessage(message);
}

function errorMessage(error) {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}

process.once('beforeExit', () => {
  unsubscribeActivity?.();
});

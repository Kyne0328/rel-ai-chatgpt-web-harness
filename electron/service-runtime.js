import { normalizePort, normalizeTunnelId, readGuiConfig } from './launcher-utils.js';
import { desktopStatusFailure, initialDesktopStatus } from './desktop-status.js';
import { createPerformanceBreakdown } from '../src/performanceObservability.js';

const LOCAL_READY_TIMEOUT_MS = 25_000;
const LOCAL_READY_POLL_MS = 100;
const LOCAL_READY_REQUEST_TIMEOUT_MS = 750;
const STOP_STARTUP_WAIT_TIMEOUT_MS = 16_000;
const LOCAL_START_MAX_ATTEMPTS = 2;
const LOCAL_START_RETRY_DELAY_MS = 250;

function createDesktopServiceRuntime(deps) {
  const {
    app,
    connection,
    configModule,
    serviceProcessClient,
    dashboardWindowManager,
    runtimeLogs,
    secureTunnelRuntime,
    additionalTunnelRuntime = null,
    tunnelConnections = null,
    tunnelCredentials,
    buildStatus = {},
    errorCodes,
    getCurrentStatus,
    setStatus,
    replaceCurrentStatus,
    pushStatus,
    fetchImpl = globalThis.fetch,
    startupStopTimeoutMs = STOP_STARTUP_WAIT_TIMEOUT_MS,
    platform = process.platform
  } = deps;
  if (typeof fetchImpl !== 'function') throw new TypeError('fetchImpl is required.');

  let startPromise = null;
  let stopPromise = null;
  let disposeUtilityOnStop = false;
  let restartPromise = null;
  let localReadyPromise = null;
  let lifecycleToken = 0;
  let stopGeneration = 0;
  let activePort = 0;
  let activeToken = '';

  function isListening() { return serviceProcessClient.isListening(); }

  async function startServer() {
    if (stopPromise) {
      try { await stopPromise; } catch {}
    }

    if (isListening()) {
      const tunnel = secureTunnelRuntime.snapshot();
      if (tunnel.state === 'running' || tunnel.processOwned) {
        pushStatus();
        return getCurrentStatus();
      }
      if (activePort) return restartConnection();
    }

    if (startPromise) return startPromise;
    const runToken = ++lifecycleToken;
    const localReady = deferred();
    localReadyPromise = localReady.promise;
    const pendingStart = start(runToken, localReady.resolve);
    startPromise = pendingStart;
    void pendingStart
      .then(status => localReady.resolve(status), () => localReady.resolve(getCurrentStatus()))
      .finally(clearPending);
    return pendingStart;

    function clearPending() {
      if (startPromise === pendingStart) startPromise = null;
    }
  }

  async function start(runToken, markLocalReady) {
    const timing = createPerformanceBreakdown();
    const prepared = timing.measureSync('desktop.configuration', () => prepareConnectionConfig({ createToken: true }));
    if (!prepared.ok) {
      setStatus(desktopStatusFailure(errorCodes.CONFIGURATION_INVALID, prepared.error, {
        serverRunning: false,
        starting: false,
        tunnelStatus: 'failed',
        tunnelId: '',
        mcpUrl: ''
      }));
      return getCurrentStatus();
    }
    const { guiConfig } = prepared;

    setStatus({
      serverRunning: false,
      starting: true,
      tunnelStatus: 'starting',
      tunnelId: guiConfig.tunnelId,
      error: '',
      errorCode: ''
    });

    let actualPort;
    try {
      serviceProcessClient.updateContext({ runtimeLogs: runtimeLogs.snapshot() });
      let localService = null;
      for (let attempt = 1; attempt <= LOCAL_START_MAX_ATTEMPTS; attempt += 1) {
        try {
          localService = await timing.measure('desktop.local_service', () => serviceProcessClient.start({
            host: '127.0.0.1',
            port: guiConfig.port,
            token: guiConfig.token
          }));
          break;
        } catch (error) {
          if (runToken !== lifecycleToken) return getCurrentStatus();
          const retryable = attempt < LOCAL_START_MAX_ATTEMPTS && isRetryableLocalStartupError(error);
          if (!retryable) throw error;
          runtimeLogs.append?.('Local service startup did not complete. Rel.AI is retrying once with a fresh service process.', {
            level: 'warning',
            source: 'desktop-lifecycle',
            code: 'local_service_start_retry',
            details: {
              attempt,
              errorCode: String(error?.code || ''),
              message: formatError(error)
            }
          });
          await delay(LOCAL_START_RETRY_DELAY_MS);
        }
      }
      if (runToken !== lifecycleToken) return getCurrentStatus();
      actualPort = Number(localService.port || guiConfig.port);
      await timing.measure('desktop.readiness', () => waitForLocalApplicationReady(fetchImpl, actualPort, guiConfig.token));
      if (runToken !== lifecycleToken) return getCurrentStatus();
      activePort = actualPort;
      activeToken = guiConfig.token;
    } catch (error) {
      if (runToken !== lifecycleToken) return getCurrentStatus();
      await serviceProcessClient.stop().catch(() => {});
      if (runToken !== lifecycleToken) return getCurrentStatus();
      activePort = 0;
      activeToken = '';
      const portInUse = error?.code === 'EADDRINUSE';
      const code = portInUse ? errorCodes.LOCAL_PORT_IN_USE : errorCodes.LOCAL_SERVICE_START_FAILED;
      const failure = portInUse ? `Port ${guiConfig.port} is already in use.` : error;
      recordDesktopTiming(runtimeLogs, 'connection_start', timing.snapshot(), false);
      setStatus(desktopStatusFailure(code, failure, {
        serverRunning: false,
        starting: false,
        tunnelStatus: 'failed',
        tunnelId: guiConfig.tunnelId,
        mcpUrl: ''
      }));
      return getCurrentStatus();
    }

    const localUrl = `http://127.0.0.1:${actualPort}`;
    setStatus({
      serverRunning: true,
      starting: false,
      tunnelStatus: 'starting',
      tunnelId: guiConfig.tunnelId,
      tunnelHealthUrl: '',
      mcpUrl: '',
      localMcpUrl: `${localUrl}/mcp`,
      authenticationRequired: false,
      error: '',
      errorCode: '',
      localUrl
    });
    markLocalReady(getCurrentStatus());

    return startTunnel({ runToken, guiConfig, actualPort, timing });
  }

  function restartConnection({ afterPending = false } = {}) {
    if (restartPromise) {
      if (!afterPending) return restartPromise;
      const queuedStopGeneration = stopGeneration;
      return restartPromise.catch(() => {}).then(() => queuedStopGeneration === stopGeneration
        ? restartConnection()
        : getCurrentStatus());
    }
    const pendingRestart = restartConnectionNow();
    restartPromise = pendingRestart;
    const clearPending = () => {
      if (restartPromise === pendingRestart) restartPromise = null;
    };
    void pendingRestart.then(clearPending, clearPending);
    return pendingRestart;
  }

  async function restartConnectionNow() {
    if (stopPromise) {
      try { await stopPromise; } catch {}
    }
    if (!isListening() || !activePort) return startServer();
    if (startPromise) await startPromise.catch(() => {});

    const prepared = prepareConnectionConfig({ createToken: false });
    if (!prepared.ok) {
      setStatus(desktopStatusFailure(errorCodes.CONFIGURATION_INVALID, prepared.error, {
        serverRunning: true,
        starting: false,
        tunnelStatus: 'failed',
        tunnelId: '',
        localMcpUrl: `http://127.0.0.1:${activePort}/mcp`
      }));
      return getCurrentStatus();
    }
    const { guiConfig } = prepared;
    guiConfig.token ||= activeToken;
    if (!guiConfig.token) {
      const error = new Error('Rel.AI local authentication is unavailable. Restart the full connection.');
      setStatus(desktopStatusFailure(errorCodes.CONFIGURATION_INVALID, error, {
        serverRunning: true,
        starting: false,
        tunnelStatus: 'failed',
        tunnelId: guiConfig.tunnelId
      }));
      return getCurrentStatus();
    }

    const runToken = ++lifecycleToken;
    await secureTunnelRuntime.stop().catch(() => {});
    if (runToken !== lifecycleToken || stopPromise || !isListening() || !activePort) return getCurrentStatus();
    const localUrl = `http://127.0.0.1:${activePort}`;
    setStatus({
      serverRunning: true,
      tunnelStatus: 'starting',
      tunnelId: guiConfig.tunnelId,
      tunnelHealthUrl: '',
      localMcpUrl: `${localUrl}/mcp`,
      localUrl,
      error: '',
      errorCode: ''
    });
    return startTunnel({ runToken, guiConfig, actualPort: activePort });
  }

  async function startTunnel({ runToken, guiConfig, actualPort, timing = null }) {
    const localUrl = `http://127.0.0.1:${actualPort}`;
    // All peers share the local service, but not primary credentials or readiness.
    const additionalStart = syncAdditionalTunnels(actualPort, guiConfig.token);
    if (!guiConfig.tunnelId) {
      setStatus({ serverRunning: true, tunnelStatus: 'disabled', tunnelId: '',
        tunnelHealthUrl: '', mcpUrl: '', localMcpUrl: `${localUrl}/mcp`, localUrl, error: '', errorCode: '' });
      await additionalStart;
      return getCurrentStatus();
    }
    let result;
    try {
      // A former pooled connection may be taking over the legacy launcher slot.
      // Confirm that its pooled process stopped before launching the replacement.
      if (additionalTunnelRuntime?.snapshot?.().connections?.some(item => item.tunnelId === guiConfig.tunnelId)) {
        const synchronized = await additionalStart;
        if (synchronized.error || synchronized.connections?.some(item => item.tunnelId === guiConfig.tunnelId)) {
          throw new Error('The previous tunnel process could not be stopped. Retry the connection.');
        }
      }
      if (runToken !== lifecycleToken) return getCurrentStatus();
      let apiKey;
      try {
        apiKey = tunnelCredentials.getApiKey();
        if (!apiKey) throw new Error('Missing runtime key.');
      } catch {
        throw Object.assign(new Error('The primary tunnel runtime key is unavailable or cannot be decrypted. Save its runtime API key again in Connection settings.'), {
          code: 'tunnel_credentials_unavailable'
        });
      }
      connection.writeConnectionProfile({
        host: '127.0.0.1',
        port: actualPort,
        tunnelId: guiConfig.tunnelId,
        tunnelProvider: 'openai-secure-mcp',
        configPath: configModule.getConfigPath()
      });
      const startTunnelOperation = () => secureTunnelRuntime.start({
        tunnelId: guiConfig.tunnelId,
        port: actualPort,
        localToken: guiConfig.token,
        apiKey
      });
      result = timing
        ? await timing.measure('desktop.tunnel', startTunnelOperation)
        : await startTunnelOperation();
    } catch (error) {
      if (runToken !== lifecycleToken) return getCurrentStatus();
      const code = tunnelErrorCode(error, errorCodes);
      const terminal = isTerminalTunnelCode(code, errorCodes);
      const current = getCurrentStatus();
      recordDesktopTiming(runtimeLogs, 'connection_start', timing?.snapshot(), false);
      setStatus(desktopStatusFailure(
        terminal ? code : (errorCodes.TUNNEL_CONNECTION_INTERRUPTED || 'tunnel_connection_interrupted'),
        terminal ? error : 'Secure MCP Tunnel is unavailable. Rel.AI is retrying automatically.',
        {
          serverRunning: true,
          tunnelStatus: terminal ? 'failed' : 'degraded',
          tunnelId: guiConfig.tunnelId,
          tunnelHealthUrl: '',
          tunnelRetryAttempt: terminal ? 0 : Number(current.tunnelRetryAttempt || 0),
          tunnelNextRetryAt: terminal ? null : (current.tunnelNextRetryAt || null),
          mcpUrl: '',
          localMcpUrl: `${localUrl}/mcp`,
          localUrl
        }
      ));
      return getCurrentStatus();
    }
    if (runToken !== lifecycleToken || result.cancelled) return getCurrentStatus();

    recordDesktopTiming(runtimeLogs, 'connection_start', timing?.snapshot(), true);
    const degraded = result.state === 'degraded';
    setStatus({
      serverRunning: true,
      tunnelStatus: degraded ? 'degraded' : 'running',
      tunnelId: guiConfig.tunnelId,
      tunnelHealthUrl: result.healthUrl || '',
      tunnelRecoveryMode: result.recoveryMode || '',
      tunnelHealth: result.tunnelHealth || null,
      mcpUrl: '',
      localMcpUrl: `${localUrl}/mcp`,
      authenticationRequired: false,
      error: degraded ? (result.error || 'OpenAI tunnel-client is recovering the secure tunnel in place.') : '',
      errorCode: degraded ? (result.errorCode || 'tunnel_connection_interrupted') : '',
      localUrl
    });
    return getCurrentStatus();
  }

  async function syncAdditionalTunnels(port = activePort, localToken = activeToken, { retryFailed = false } = {}) {
    if (!additionalTunnelRuntime?.sync || !tunnelConnections?.runtimeConnections) {
      return { connections: [], results: [] };
    }
    if (!port || !localToken) return { connections: [], results: [] };
    let documentUnavailable = false;
    try {
      const launcherTunnelId = getCurrentStatus().tunnelId;
      let connections;
      try { connections = tunnelConnections.runtimeConnections().filter(item => item.tunnelId !== launcherTunnelId); }
      catch (error) { documentUnavailable = true; throw error; }
      return await additionalTunnelRuntime.sync({ connections, port, localToken, retryFailed });
    } catch (error) {
      runtimeLogs.append?.('Additional Secure MCP Tunnel connections could not be started.', {
        level: 'warning',
        source: 'openai-tunnel',
        code: 'additional_tunnel_start_failed',
        details: { message: formatError(error) }
      });
      if (!documentUnavailable) return { connections: additionalTunnelRuntime.snapshot?.().connections || [], results: [], error: formatError(error) };
      // A corrupt document must not keep authenticating or advertising old peers.
      const stopped = await additionalTunnelRuntime.sync({ connections: [], port, localToken })
        .catch(() => ({ connections: additionalTunnelRuntime.snapshot?.().connections || [], stopped: false }));
      return { ...stopped, error: 'Additional Secure MCP Tunnel settings could not be read. The saved file was preserved; restore it before reconnecting those tunnels.' };
    }
  }

  async function restartAdditionalTunnels() {
    if (!isListening() || !activePort || !activeToken) {
      throw new Error('Start the Rel.AI connection before changing additional tunnels.');
    }
    return syncAdditionalTunnels(activePort, activeToken, { retryFailed: true });
  }

  async function runTunnelDoctor() {
    if (!isListening() || !activePort || !activeToken) {
      throw new Error('Start or retry the connection before running Secure MCP Tunnel diagnostics.');
    }
    const prepared = prepareConnectionConfig({ createToken: false });
    if (!prepared.ok) throw prepared.error;
    const { guiConfig } = prepared;
    const apiKey = guiConfig.tunnelId ? tunnelCredentials.getApiKey() : '';
    return secureTunnelRuntime.doctor({
      tunnelId: guiConfig.tunnelId,
      port: activePort,
      localToken: activeToken,
      apiKey
    });
  }

  function prepareConnectionConfig({ createToken }) {
    try {
      configModule.ensureConfig();
      const guiConfig = readGuiConfig();
      guiConfig.port = normalizePort(guiConfig.port || 3333);
      if (guiConfig.tunnelId) guiConfig.tunnelId = normalizeTunnelId(guiConfig.tunnelId);
      if (!guiConfig.token && createToken) {
        guiConfig.token = connection.generateToken(32);
        connection.writeLaunchEnv({ REL_AI_MCP_TOKEN: guiConfig.token });
      }
      return { ok: true, guiConfig };
    } catch (error) {
      return { ok: false, error };
    }
  }

  async function waitUntilListening(timeoutMs = 10_000) {
    if (stopPromise) {
      try { await stopPromise; } catch {}
    }
    if (isListening() && activePort) return getCurrentStatus();
    const pending = localReadyPromise || startPromise;
    if (!pending) return getCurrentStatus();
    const waitMs = Number(timeoutMs);
    if (Number.isFinite(waitMs) && waitMs <= 0) return pending;
    let timer = null;
    try {
      return await Promise.race([
        pending,
        new Promise(resolve => {
          timer = setTimeout(() => resolve(getCurrentStatus()), Math.max(1, Number.isFinite(waitMs) ? waitMs : 10_000));
        })
      ]);
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  function stopServer(options = {}) {
    if (options.terminateUtility === true) disposeUtilityOnStop = true;
    if (stopPromise) return stopPromise;
    let disposalStarted = false;
    const disposeIfRequested = () => {
      if (!disposeUtilityOnStop || disposalStarted) return null;
      disposalStarted = true;
      return serviceProcessClient.dispose({ stop: false });
    };
    stopPromise = stop(options, disposeIfRequested).finally(async () => {
      try {
        // A terminal caller may have joined while dashboard close was awaiting.
        const lateDisposal = disposeIfRequested();
        if (lateDisposal) await lateDisposal;
      } finally {
        disposeUtilityOnStop = false;
        stopPromise = null;
      }
    });
    return stopPromise;
  }

  async function stop(options, disposeIfRequested) {
    stopGeneration += 1;
    const pendingLocalReady = localReadyPromise;
    lifecycleToken += 1;
    startPromise = null;
    localReadyPromise = null;
    let startupDrainUnconfirmed = false;
    if (pendingLocalReady) {
      const startupSettled = await waitForPromise(pendingLocalReady, startupStopTimeoutMs);
      if (!startupSettled) {
        // Force-disposal can leave no child for stop() to ask. A clean
        // no-child response cannot certify the interrupted Windows startup.
        startupDrainUnconfirmed = platform === 'win32';
        await serviceProcessClient.dispose({ stop: false }).catch(() => {});
      }
    }
    const stopAdditionalTunnels = additionalTunnelRuntime?.stop
      ? additionalTunnelRuntime.stop().catch(error => ({ stopped: false, error: formatError(error) }))
      : Promise.resolve({ stopped: true, connections: [] });
    const [localRuntime, secureTunnel, additionalSecureTunnels] = await Promise.all([
      serviceProcessClient.stop().catch(error => ({
        ok: false,
        cleanup: {
          clean: false,
          managedProcesses: { attempted: 0, stopped: 0, orphaned: 1, error: formatError(error) },
          localService: { closed: false, forced: false, error: formatError(error) }
        }
      })),
      secureTunnelRuntime.stop().catch(error => ({ stopped: false, exited: false, error: formatError(error) })),
      stopAdditionalTunnels
    ]);
    activePort = 0;
    activeToken = '';
    const disposal = disposeIfRequested();
    if (disposal) await disposal;
    if (!options.preserveDashboard) await dashboardWindowManager.close();
    const nextStatus = initialDesktopStatus(app.getVersion(), buildStatus);
    replaceCurrentStatus(nextStatus, { silent: options.silent === true });
    const runtimeCleanup = localRuntime.cleanup || {};
    const localService = runtimeCleanup.localService || { closed: true, forced: false };
    const cleanup = {
      clean: !startupDrainUnconfirmed
        && runtimeCleanup.clean !== false
        && secureTunnel.stopped !== false
        && secureTunnel.exited !== false
        && additionalSecureTunnels.stopped !== false,
      managedProcesses: runtimeCleanup.managedProcesses || { attempted: 0, stopped: 0, orphaned: 0 },
      secureTunnel,
      additionalSecureTunnels,
      localService: startupDrainUnconfirmed ? {
        ...localService,
        closed: false,
        forced: true,
        error: localService.error || 'Windows local service startup did not settle. A clean shutdown could not be confirmed.'
      } : localService
    };
    return { ...nextStatus, cleanup };
  }

  // A resident window needs only the live endpoint and generation, never a new bootstrap.
  function getDashboardConnectionIdentity() {
    if (stopPromise || !activePort || !isListening()) return null;
    return { origin: `http://127.0.0.1:${activePort}`, authGeneration: lifecycleToken };
  }

  async function buildDashboardConnection() {
    if (stopPromise || !isListening()) throw new Error('Local service is not running.');
    const authGeneration = lifecycleToken;
    let authorization;
    try {
      authorization = await serviceProcessClient.dashboardBootstrap();
    } catch (error) {
      // Bootstrap tokens are short-lived and safe to replace. Retrying this
      // request must not restart an otherwise healthy local service.
      if (error?.code !== 'REL_AI_SERVICE_REQUEST_TIMEOUT' || !isListening()) throw error;
      authorization = await serviceProcessClient.dashboardBootstrap();
    }
    if (stopPromise || !isListening() || lifecycleToken !== authGeneration) {
      throw new Error('Local service changed while authorizing the dashboard. Reopen the dashboard to retry.');
    }
    const chrome = dashboardWindowManager.getState();
    const chromeMode = chrome.customTitleBar ? 'custom' : 'native';
    return {
      url: `http://127.0.0.1:${authorization.port}/dashboard?surface=desktop&chrome=${chromeMode}&platform=${encodeURIComponent(chrome.platform)}&bootstrap=${encodeURIComponent(authorization.bootstrap)}`,
      authGeneration
    };
  }

  return { startServer, restartConnection, restartAdditionalTunnels, stopServer, isListening, waitUntilListening, buildDashboardConnection, getDashboardConnectionIdentity, runTunnelDoctor };
}

async function waitForLocalApplicationReady(fetchImpl, port, token, timeoutMs = LOCAL_READY_TIMEOUT_MS) {
  const totalTimeoutMs = Math.max(500, Number(timeoutMs || LOCAL_READY_TIMEOUT_MS));
  const deadline = Date.now() + totalTimeoutMs;
  let lastError = '';
  while (Date.now() < deadline) {
    try {
      const healthTimeoutMs = Math.max(1, Math.min(LOCAL_READY_REQUEST_TIMEOUT_MS, deadline - Date.now()));
      const health = await fetchImpl(`http://127.0.0.1:${port}/health`, {
        signal: AbortSignal.timeout(healthTimeoutMs)
      });
      if (Date.now() >= deadline) break;
      const mcpTimeoutMs = Math.max(1, Math.min(LOCAL_READY_REQUEST_TIMEOUT_MS, deadline - Date.now()));
      const mcp = await fetchImpl(`http://127.0.0.1:${port}/mcp`, {
        headers: { authorization: `Bearer ${token}` },
        signal: AbortSignal.timeout(mcpTimeoutMs)
      });
      if (health?.ok && Number(mcp?.status || 0) === 405) return true;
      lastError = `health=${health?.status || 0}, mcp=${mcp?.status || 0}`;
    } catch (error) {
      lastError = formatError(error);
    }
    const remainingMs = deadline - Date.now();
    if (remainingMs > 0) await delay(Math.min(LOCAL_READY_POLL_MS, remainingMs));
  }
  throw new Error(`Local Rel.AI service did not become responsive within ${Math.round(totalTimeoutMs / 1000)} seconds${lastError ? `: ${lastError}` : '.'}`);
}

async function waitForPromise(promise, timeoutMs) {
  let timer = null;
  try {
    return await Promise.race([
      Promise.resolve(promise).then(() => true, () => true),
      new Promise(resolve => {
        timer = setTimeout(() => resolve(false), Math.max(1, Number(timeoutMs || 1)));
      })
    ]);
  } finally {
    if (timer) clearTimeout(timer);
  }
}

function isRetryableLocalStartupError(error) {
  const code = String(error?.code || '');
  return code === 'REL_AI_SERVICE_SPAWN_TIMEOUT'
    || (code === 'REL_AI_SERVICE_REQUEST_TIMEOUT' && error?.method === 'start')
    || code === 'EADDRINUSE';
}

function tunnelErrorCode(error, errorCodes) {
  const code = String(error?.code || '');
  if (code === 'tunnel_credentials_unavailable') return errorCodes.TUNNEL_CREDENTIALS_UNAVAILABLE || code;
  if (code === 'tunnel_authentication_failed') return errorCodes.TUNNEL_AUTHENTICATION_FAILED || code;
  if (code === 'tunnel_access_denied') return errorCodes.TUNNEL_ACCESS_DENIED || code;
  if (code === 'tunnel_not_found') return errorCodes.TUNNEL_NOT_FOUND || code;
  if (code === 'tunnel_connection_interrupted') return errorCodes.TUNNEL_CONNECTION_INTERRUPTED || code;
  if (code === 'tunnel_runtime_unavailable') return errorCodes.TUNNEL_RUNTIME_UNAVAILABLE || code;
  return errorCodes.SECURE_TUNNEL_FAILED;
}

function isTerminalTunnelCode(code, errorCodes) {
  return code === 'tunnel_credentials_unavailable'
    || code === errorCodes.TUNNEL_AUTHENTICATION_FAILED
    || code === errorCodes.TUNNEL_ACCESS_DENIED
    || code === errorCodes.TUNNEL_NOT_FOUND
    || code === errorCodes.TUNNEL_RUNTIME_UNAVAILABLE
    || code === 'tunnel_authentication_failed'
    || code === 'tunnel_access_denied'
    || code === 'tunnel_not_found'
    || code === 'tunnel_runtime_unavailable';
}

function deferred() {
  let settled = false;
  let resolvePromise;
  const promise = new Promise(resolve => { resolvePromise = resolve; });
  return {
    promise,
    resolve(value) {
      if (settled) return;
      settled = true;
      resolvePromise(value);
    }
  };
}

function delay(ms) {
  return new Promise(resolve => setTimeout(resolve, ms));
}

function recordDesktopTiming(runtimeLogs, operation, snapshot, ok) {
  if (!snapshot || !runtimeLogs?.append) return;
  runtimeLogs.append('Desktop lifecycle timing.', {
    level: 'debug',
    source: 'desktop-performance',
    operation,
    details: {
      ok: ok === true,
      totalMs: Number(snapshot.totalMs || 0),
      phaseMs: snapshot.phaseMs || {}
    }
  });
}

function formatError(error) {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}

export { createDesktopServiceRuntime };

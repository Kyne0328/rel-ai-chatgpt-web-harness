import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { readGuiConfig, hasExistingConfig } from '../electron/launcher-utils.js';
import { importResourceModule } from '../electron/resource-path.js';
import { saveLauncherConfig } from '../electron/launcher-config.js';
import { createShutdownCoordinator } from '../electron/shutdown-coordinator.js';
import { createDesktopServiceRuntime } from '../electron/service-runtime.js';

const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-service-runtime-'));
const configPath = path.join(stateDir, 'config.json');
const previousState = process.env.REL_AI_MCP_STATE_DIR;
const previousConfig = process.env.REL_AI_MCP_CONFIG;
process.env.REL_AI_MCP_STATE_DIR = stateDir;
process.env.REL_AI_MCP_CONFIG = configPath;

try {
  saveLauncherConfig({ port: 3333, tunnelId: 'tunnel_lifecycle123', token: 'local-token' });

  const localStart = deferred();
  const tunnelStart = deferred();
  let listening = false;
  let localStartCalls = 0;
  let localStopCalls = 0;
  let tunnelStopCalls = 0;
  let tunnelStartCalls = 0;
  let additionalTunnelStopCalls = 0;
  let tunnelStopGate = null;
  let doctorArgs = null;
  let dashboardCloseCalls = 0;
  let localStopGate = null;
  let currentStatus = { serverRunning: false, tunnelStatus: 'stopped' };

  const runtime = createDesktopServiceRuntime({
    platform: 'win32',
    app: { getVersion: () => '0.26.0' },
    connection: {
      generateToken: () => 'generated-token',
      writeLaunchEnv() {},
      writeConnectionProfile() {}
    },
    configModule: {
      ensureConfig() {},
      getConfigPath: () => configPath
    },
    serviceProcessClient: {
      isListening: () => listening,
      updateContext() {},
      async start() {
        localStartCalls += 1;
        const result = await localStart.promise;
        listening = true;
        return result;
      },
      async stop() {
        localStopCalls += 1;
        if (localStopGate) await localStopGate.promise;
        listening = false;
        return {
          ok: true,
          cleanup: {
            clean: true,
            managedProcesses: { attempted: 0, stopped: 0, orphaned: 0 },
            localService: { closed: true, forced: false }
          }
        };
      },
      async dispose() {}
    },
    dashboardWindowManager: {
      async close() { dashboardCloseCalls += 1; }
    },
    runtimeLogs: { snapshot: () => ({ available: true, revision: 0, count: 0, entries: [] }) },
    fetchImpl: async url => ({ ok: url.endsWith('/health'), status: url.endsWith('/mcp') ? 405 : 200 }),
    secureTunnelRuntime: {
      snapshot: () => ({ state: currentStatus.tunnelStatus || 'stopped', processOwned: currentStatus.tunnelStatus === 'running' }),
      start: () => { tunnelStartCalls += 1; return tunnelStart.promise; },
      doctor: args => { doctorArgs = args; return { ok: true, result: 'pass' }; },
      async stop() {
        tunnelStopCalls += 1;
        if (tunnelStopGate) await tunnelStopGate.promise;
        tunnelStart.resolve({ cancelled: true });
        return { stopped: true, exited: true };
      }
    },
    additionalTunnelRuntime: {
      async stop() {
        additionalTunnelStopCalls += 1;
        return { stopped: true, connections: [] };
      }
    },
    tunnelCredentials: { getApiKey: () => 'test-api-key' },
    errorCodes: {
      CONFIGURATION_INVALID: 'configuration_invalid',
      LOCAL_PORT_IN_USE: 'local_port_in_use',
      LOCAL_SERVICE_START_FAILED: 'local_service_start_failed',
      SECURE_TUNNEL_FAILED: 'secure_tunnel_failed',
      TUNNEL_RUNTIME_UNAVAILABLE: 'tunnel_runtime_unavailable'
    },
    getCurrentStatus: () => currentStatus,
    setStatus: next => { currentStatus = { ...currentStatus, ...next }; },
    replaceCurrentStatus: next => { currentStatus = next; },
    pushStatus() {}
  });

  assert.equal(runtime.getDashboardConnectionIdentity(), null, 'a stopped runtime has no reusable dashboard identity');
  const startPromise = runtime.startServer();
  await new Promise(resolve => setImmediate(resolve));

  const originalSetTimeout = globalThis.setTimeout;
  const originalClearTimeout = globalThis.clearTimeout;
  let readinessSettled = false;
  try {
    globalThis.setTimeout = callback => { callback(); return 1; };
    globalThis.clearTimeout = () => {};
    const readiness = runtime.waitUntilListening(0).then(status => {
      readinessSettled = true;
      return status;
    });
    await Promise.resolve();
    assert.equal(readinessSettled, false,
      'timeout 0 must follow the in-progress local readiness promise instead of scheduling an early recovery deadline');
    void readiness;
  } finally {
    globalThis.setTimeout = originalSetTimeout;
    globalThis.clearTimeout = originalClearTimeout;
  }

  const stopPromise = runtime.stopServer();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(localStopCalls, 0, 'shutdown must not race ahead while the local utility service is still binding');

  localStart.resolve({ ok: true, port: 4567 });
  const stopped = await stopPromise;
  await startPromise;
  assert.equal(localStopCalls, 1, 'shutdown must stop the local service after the pending bind resolves');
  assert.equal(tunnelStopCalls, 1, 'shutdown must still stop a tunnel start that follows local readiness');
  assert.equal(dashboardCloseCalls, 1);
  assert.equal(listening, false);
  assert.equal(stopped.cleanup.clean, true);

  listening = true;
  currentStatus = { serverRunning: true, tunnelStatus: 'running' };
  localStopGate = deferred();
  const racingStop = runtime.stopServer({ preserveDashboard: true });
  await new Promise(resolve => setImmediate(resolve));
  let racingStartSettled = false;
  const racingStart = runtime.startServer().then(status => {
    racingStartSettled = true;
    return status;
  });
  let racingReadinessSettled = false;
  const racingReadiness = runtime.waitUntilListening(0).then(status => {
    racingReadinessSettled = true;
    return status;
  });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(racingStartSettled, false, 'a start requested during shutdown must wait for the stop transition instead of being lost');
  assert.equal(racingReadinessSettled, false, 'reopening during shutdown must wait for the replacement service instead of returning stale readiness');
  assert.equal(localStartCalls, 1, 'the replacement local service must not start until the previous stop finishes');
  localStopGate.resolve();
  await racingStop;
  await racingStart;
  assert.equal((await racingReadiness).serverRunning, true, 'foreground readiness must belong to the replacement service');
  assert.equal(localStartCalls, 2, 'the deferred start must run after shutdown completes');
  const activeDashboard = runtime.getDashboardConnectionIdentity();
  assert.equal(activeDashboard.origin, 'http://127.0.0.1:4567', 'warm identity must use the actual bound port');
  assert.ok(activeDashboard.authGeneration > 0);
  const doctor = await runtime.runTunnelDoctor();
  assert.equal(doctor.ok, true);
  assert.deepEqual(doctorArgs, {
    tunnelId: 'tunnel_lifecycle123',
    port: 4567,
    localToken: 'local-token',
    apiKey: 'test-api-key'
  }, 'tunnel diagnostics must use the active local MCP endpoint and encrypted tunnel credential');

  const startsBeforeReconnectStop = tunnelStartCalls;
  const additionalStopsBeforeReconnect = additionalTunnelStopCalls;
  tunnelStopGate = deferred();
  const reconnecting = runtime.restartConnection();
  await new Promise(resolve => setImmediate(resolve));
  assert.notEqual(runtime.getDashboardConnectionIdentity().authGeneration, activeDashboard.authGeneration,
    'preserving a window across a new lifecycle generation must invalidate warm reuse');
  const queuedSettingsReconnect = runtime.restartConnection({ afterPending: true });
  assert.equal(additionalTunnelStopCalls, additionalStopsBeforeReconnect,
    'primary reconnect must keep healthy additional tunnels running');
  const stoppingReconnect = runtime.stopServer({ preserveDashboard: true });
  assert.equal(runtime.getDashboardConnectionIdentity(), null, 'an in-flight stop must not offer a reusable identity');
  await new Promise(resolve => setImmediate(resolve));
  tunnelStopGate.resolve();
  await Promise.all([reconnecting, stoppingReconnect, queuedSettingsReconnect]);
  tunnelStopGate = null;
  assert.equal(tunnelStartCalls, startsBeforeReconnectStop,
    'reconnect invalidated while stopping its old tunnel must not start a replacement');
  assert.equal(listening, false);
  assert.equal(currentStatus.serverRunning, false);

  for (const platform of ['win32', 'linux']) {
    let hungDisposeCalls = 0;
    let hungStopCalls = 0;
    let hungTunnelStartCalls = 0;
    let hungStatus = { serverRunning: false, tunnelStatus: 'stopped' };
    const neverStartingLocalService = deferred();
    const hungRuntime = createDesktopServiceRuntime({
      platform,
      app: { getVersion: () => '0.26.0' },
      connection: {
        generateToken: () => 'generated-token',
        writeLaunchEnv() {},
        writeConnectionProfile() {}
      },
      configModule: {
        ensureConfig() {},
        getConfigPath: () => configPath
      },
      serviceProcessClient: {
        isListening: () => false,
        updateContext() {},
        start: () => neverStartingLocalService.promise,
        async stop() {
          hungStopCalls += 1;
          return { ok: true, cleanup: { clean: true } };
        },
        async dispose() { hungDisposeCalls += 1; }
      },
      dashboardWindowManager: { async close() {} },
      runtimeLogs: { snapshot: () => ({ available: true, revision: 0, count: 0, entries: [] }) },
      fetchImpl: async url => ({ ok: url.endsWith('/health'), status: url.endsWith('/mcp') ? 405 : 200 }),
      secureTunnelRuntime: {
        snapshot: () => ({ state: 'stopped', processOwned: false }),
        async start() { hungTunnelStartCalls += 1; return { cancelled: true }; },
        async stop() { return { stopped: true, exited: true }; }
      },
      tunnelCredentials: { getApiKey: () => 'test-api-key' },
      errorCodes: {
        CONFIGURATION_INVALID: 'configuration_invalid',
        LOCAL_PORT_IN_USE: 'local_port_in_use',
        LOCAL_SERVICE_START_FAILED: 'local_service_start_failed',
        SECURE_TUNNEL_FAILED: 'secure_tunnel_failed',
        TUNNEL_RUNTIME_UNAVAILABLE: 'tunnel_runtime_unavailable'
      },
      getCurrentStatus: () => hungStatus,
      setStatus: next => { hungStatus = { ...hungStatus, ...next }; },
      replaceCurrentStatus: next => { hungStatus = next; },
      pushStatus() {},
      startupStopTimeoutMs: 20
    });
    const hungStart = hungRuntime.startServer();
    await new Promise(resolve => setImmediate(resolve));
    const hungStopStartedAt = Date.now();
    const hungStopped = await hungRuntime.stopServer({ preserveDashboard: true });
    assert.ok(Date.now() - hungStopStartedAt < 500, 'shutdown must not wait indefinitely for a local startup that never settles');
    assert.equal(hungDisposeCalls, 1, 'expired startup wait must force-dispose the utility process generation');
    assert.equal(hungStopCalls, 1, 'shutdown must continue through the normal local cleanup path after forced invalidation');
    assert.equal(hungStopped.cleanup.clean, platform !== 'win32');
    if (platform === 'win32') {
      assert.deepEqual(hungStopped.cleanup.localService, {
        closed: false,
        forced: true,
        error: 'Windows local service startup did not settle. A clean shutdown could not be confirmed.'
      });
    } else {
      assert.deepEqual(hungStopped.cleanup.localService, { closed: true, forced: false });
    }
    hungStatus = { serverRunning: true, tunnelStatus: 'running', launch: 'replacement' };
    neverStartingLocalService.resolve({ ok: true, port: 4999 });
    await hungStart;
    assert.deepEqual(hungStatus, { serverRunning: true, tunnelStatus: 'running', launch: 'replacement' },
      'a late response from the cancelled startup must not overwrite the replacement launch');
    assert.equal(hungTunnelStartCalls, 0, 'a cancelled startup must not restart its tunnel after shutdown');
  }

  let retryListening = false;
  let retryStartCalls = 0;
  let retryFailureCode = 'REL_AI_SERVICE_SPAWN_TIMEOUT';
  const retryLogs = [];
  let retryStatus = { serverRunning: false, tunnelStatus: 'stopped' };
  const retryRuntime = createDesktopServiceRuntime({
    app: { getVersion: () => '0.26.0' },
    connection: {
      generateToken: () => 'generated-token',
      writeLaunchEnv() {},
      writeConnectionProfile() {}
    },
    configModule: {
      ensureConfig() {},
      getConfigPath: () => configPath
    },
    serviceProcessClient: {
      isListening: () => retryListening,
      updateContext() {},
      async start() {
        retryStartCalls += 1;
        if (retryStartCalls === 1 && retryFailureCode) {
          const error = new Error(retryFailureCode === 'REL_AI_SERVICE_SPAWN_TIMEOUT'
            ? 'Rel.AI service process did not spawn in time.'
            : 'Rel.AI service request timed out: start');
          error.code = retryFailureCode;
          if (retryFailureCode === 'REL_AI_SERVICE_REQUEST_TIMEOUT') error.method = 'start';
          throw error;
        }
        retryListening = true;
        return { ok: true, port: 4888 };
      },
      async stop() {
        retryListening = false;
        return { ok: true, cleanup: { clean: true } };
      },
      async dispose() {}
    },
    dashboardWindowManager: { async close() {} },
    runtimeLogs: {
      snapshot: () => ({ available: true, revision: 0, count: 0, entries: [] }),
      append: (message, options) => retryLogs.push({ message, options })
    },
    fetchImpl: async url => ({ ok: url.endsWith('/health'), status: url.endsWith('/mcp') ? 405 : 200 }),
    secureTunnelRuntime: {
      snapshot: () => ({ state: retryStatus.tunnelStatus || 'stopped', processOwned: false }),
      async start() { return { ok: true, healthUrl: 'http://127.0.0.1:49001' }; },
      async stop() { return { stopped: true, exited: true }; }
    },
    tunnelCredentials: { getApiKey: () => 'test-api-key' },
    errorCodes: {
      CONFIGURATION_INVALID: 'configuration_invalid',
      LOCAL_PORT_IN_USE: 'local_port_in_use',
      LOCAL_SERVICE_START_FAILED: 'local_service_start_failed',
      SECURE_TUNNEL_FAILED: 'secure_tunnel_failed',
      TUNNEL_RUNTIME_UNAVAILABLE: 'tunnel_runtime_unavailable'
    },
    getCurrentStatus: () => retryStatus,
    setStatus: next => { retryStatus = { ...retryStatus, ...next }; },
    replaceCurrentStatus: next => { retryStatus = next; },
    pushStatus() {}
  });
  const recoveredLaunch = await retryRuntime.startServer();
  assert.equal(retryStartCalls, 2, 'a utility-process spawn timeout must retry automatically once');
  assert.equal(recoveredLaunch.serverRunning, true);
  assert.equal(recoveredLaunch.tunnelStatus, 'running');
  assert.equal(retryLogs.filter(entry => entry.options?.code === 'local_service_start_retry').length, 1,
    'automatic spawn retry must be visible in diagnostics');

  await retryRuntime.stopServer({ preserveDashboard: true });
  retryStartCalls = 0;
  retryFailureCode = 'REL_AI_SERVICE_REQUEST_TIMEOUT';
  retryLogs.length = 0;
  const requestTimeoutRecovery = await retryRuntime.startServer();
  assert.equal(retryStartCalls, 2, 'a timed-out start request with an invalidated utility must recover with a fresh process');
  assert.equal(requestTimeoutRecovery.serverRunning, true);
  assert.equal(retryLogs.filter(entry => entry.options?.code === 'local_service_start_retry').length, 1);

  let terminalStatus = { serverRunning: false, tunnelStatus: 'stopped' };
  let terminalListening = false;
  const terminalRuntime = createDesktopServiceRuntime({
    app: { getVersion: () => '0.26.0' },
    connection: {
      generateToken: () => 'generated-token',
      writeLaunchEnv() {},
      writeConnectionProfile() {}
    },
    configModule: {
      ensureConfig() {},
      getConfigPath: () => configPath
    },
    serviceProcessClient: {
      isListening: () => terminalListening,
      updateContext() {},
      async start() { terminalListening = true; return { ok: true, port: 4777 }; },
      async stop() { terminalListening = false; return { ok: true, cleanup: { clean: true } }; },
      async dispose() {}
    },
    dashboardWindowManager: { async close() {} },
    runtimeLogs: { snapshot: () => ({ available: true, revision: 0, count: 0, entries: [] }) },
    fetchImpl: async url => ({ ok: url.endsWith('/health'), status: url.endsWith('/mcp') ? 405 : 200 }),
    secureTunnelRuntime: {
      snapshot: () => ({ state: terminalStatus.tunnelStatus || 'stopped', processOwned: false }),
      async start() {
        const error = new Error('Bundled tunnel-client is unavailable.');
        error.code = 'tunnel_runtime_unavailable';
        throw error;
      },
      async stop() { return { stopped: true, exited: true }; }
    },
    tunnelCredentials: { getApiKey: () => 'test-api-key' },
    errorCodes: {
      CONFIGURATION_INVALID: 'configuration_invalid',
      LOCAL_PORT_IN_USE: 'local_port_in_use',
      LOCAL_SERVICE_START_FAILED: 'local_service_start_failed',
      SECURE_TUNNEL_FAILED: 'secure_tunnel_failed',
      TUNNEL_RUNTIME_UNAVAILABLE: 'tunnel_runtime_unavailable'
    },
    getCurrentStatus: () => terminalStatus,
    setStatus: next => { terminalStatus = { ...terminalStatus, ...next }; },
    replaceCurrentStatus: next => { terminalStatus = next; },
    pushStatus() {}
  });
  const terminalFailure = await terminalRuntime.startServer();
  assert.equal(terminalFailure.tunnelStatus, 'failed');
  assert.equal(terminalFailure.errorCode, 'tunnel_runtime_unavailable', 'permanent local tunnel runtime failures must remain terminal through the desktop service layer');


  // A final desktop shutdown can join a tray/IPC stop, even after dashboard close began.
  for (const mode of ['standalone', 'during-stop', 'during-window-close', 'disposal-rejected']) {
    const local = deferred(), windowClosing = deferred(), windowDone = deferred();
    const finalStop = deferred(), disposing = deferred(), disposed = deferred();
    let stops = 0, disposals = 0, cleanMarks = 0;
    const runtime = createDesktopServiceRuntime({
      app: { getVersion: () => 'fixture' },
      serviceProcessClient: {
        async stop() { stops++; await local.promise; return { cleanup: { clean: true } }; },
        async dispose(options) {
          assert.deepEqual(options, { stop: false });
          disposals++; disposing.resolve(); await disposed.promise;
          if (mode === 'disposal-rejected') throw new Error('fixture utility disposal rejected');
        }
      },
      secureTunnelRuntime: { async stop() { return { stopped: true, exited: true }; } },
      dashboardWindowManager: { async close() { windowClosing.resolve(); await windowDone.promise; } },
      replaceCurrentStatus() {}
    });
    const ordinary = mode === 'standalone' ? null : runtime.stopServer();
    // Observe a shared rejection immediately, without changing what the coordinator receives.
    const ordinaryOk = ordinary?.then(() => true, () => false);
    if (mode === 'during-window-close') { local.resolve(); await windowClosing.promise; }
    const coordinator = createShutdownCoordinator({
      stopService() {
        const stop = runtime.stopServer({ terminateUtility: true });
        finalStop.resolve();
        assert.equal(runtime.stopServer({ terminateUtility: true }), stop, 'duplicate final stops share one transition');
        if (ordinary) assert.equal(stop, ordinary);
        return stop;
      },
      markCleanShutdown() { cleanMarks++; }
    });
    const prepared = coordinator.prepare('update');
    await finalStop.promise;
    local.resolve(); windowDone.resolve();
    assert.equal(await Promise.race([disposing.promise.then(() => 'disposal'), prepared.then(() => 'prepared')]),
      'disposal', mode + ': final shutdown must request utility disposal before publishing clean');
    assert.equal(cleanMarks, 0);
    disposed.resolve();
    const result = await prepared;
    const success = mode !== 'disposal-rejected';
    assert.equal(result.clean, success);
    if (!success) assert.match(result.errors.find(item => item.step === 'service')?.message || '', /utility disposal rejected/);
    if (ordinary) assert.equal(await ordinaryOk, success);
    assert.equal(cleanMarks, Number(success));
    assert.deepEqual([stops, disposals], [1, 1]);
    assert.equal((await runtime.stopServer()).cleanup.clean, true);
    assert.deepEqual([stops, disposals], [2, 1], 'a new ordinary stop must not inherit terminal disposal intent');
  }

  const connectionState = await importResourceModule('src/connectionProfile.js');
  connectionState.writeLaunchEnv({ REL_AI_MCP_PORT: '3333', REL_AI_MCP_TOKEN: 'local-token',
    REL_AI_MCP_TUNNEL_ID: '', REL_AI_MCP_LOCAL_ONLY: '1' }, { replace: true });
  assert.equal(hasExistingConfig(), true, 'the desktop reopens after the last tunnel is removed');
  assert.equal(readGuiConfig().tunnelId, '');
  const localOnly = await terminalRuntime.restartConnection();
  assert.equal(localOnly.serverRunning, true);
  assert.equal(localOnly.tunnelStatus, 'disabled', 'local-only mode does not attempt a tunnel startup');
  assert.equal(localOnly.localMcpUrl, terminalFailure.localMcpUrl, 'removing a tunnel retains the actual listening port');
  saveLauncherConfig({ port: 4444 });
  assert.equal(readGuiConfig().tunnelId, '', 'saving a local port preserves intentional disconnection');
  saveLauncherConfig({ tunnelId: 'tunnel_restored123456' });
  assert.equal(readGuiConfig().tunnelId, 'tunnel_restored123456', 'adding a connection clears local-only mode');

  // The primary connection must not own local or peer availability.
  for (const failure of ['missing-key', 'decrypt-key', 'slow-primary']) {
    let peerStarts = 0;
    let primaryStarts = 0;
    let peerListening = false;
    let peerStatus = {};
    const primaryGate = deferred();
    const peerRuntime = createDesktopServiceRuntime({
      app: { getVersion: () => 'fixture' },
      connection: { generateToken: () => 'fixture-token', writeLaunchEnv() {}, writeConnectionProfile() {} },
      configModule: { ensureConfig() {}, getConfigPath: () => configPath },
      serviceProcessClient: {
        isListening: () => peerListening, updateContext() {},
        async start() { peerListening = true; return { port: 4567 }; },
        async stop() { peerListening = false; return { ok: true }; }
      },
      dashboardWindowManager: { async close() {} },
      runtimeLogs: { snapshot: () => ({}), append() {} },
      fetchImpl: async url => ({ ok: url.endsWith('/health'), status: url.endsWith('/mcp') ? 405 : 200 }),
      secureTunnelRuntime: {
        snapshot: () => ({ state: peerStatus.tunnelStatus }),
        start() { primaryStarts++; return primaryGate.promise; },
        async stop() { primaryGate.resolve({ cancelled: true }); return { stopped: true, exited: true }; }
      },
      additionalTunnelRuntime: {
        async sync() { peerStarts++; return { connections: [{ state: 'running' }] }; },
        snapshot: () => ({ connections: [] }), async stop() { return { stopped: true }; }
      },
      tunnelConnections: { list: () => [], runtimeConnections: () => [{ tunnelId: 'tunnel_peerfixture123', apiKey: 'peer-key' }] },
      tunnelCredentials: { getApiKey() {
        if (failure === 'decrypt-key') throw new Error('private decrypt cause');
        return failure === 'missing-key' ? '' : 'fixture-key';
      } },
      errorCodes: { CONFIGURATION_INVALID: 'configuration_invalid', TUNNEL_CREDENTIALS_UNAVAILABLE: 'tunnel_credentials_unavailable' },
      getCurrentStatus: () => peerStatus,
      setStatus: next => { peerStatus = { ...peerStatus, ...next }; },
      replaceCurrentStatus: next => { peerStatus = next; }, pushStatus() {}
    });
    const start = peerRuntime.startServer();
    try {
      const ready = await peerRuntime.waitUntilListening(0);
      assert.equal(ready.serverRunning, true, `${failure}: the local dashboard must start independently`);
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(peerStarts, 1, `${failure}: healthy peers must start before primary startup settles`);
      assert.equal(primaryStarts, failure === 'slow-primary' ? 1 : 0);
      if (failure !== 'slow-primary') {
        const failed = await start;
        assert.equal(failed.tunnelStatus, 'failed');
        assert.equal(failed.errorCode, 'tunnel_credentials_unavailable');
        assert.doesNotMatch(JSON.stringify(failed), /private decrypt cause/);
      }
    } finally { await peerRuntime.stopServer(); await start; }
  }
} finally {
  if (previousState === undefined) delete process.env.REL_AI_MCP_STATE_DIR; else process.env.REL_AI_MCP_STATE_DIR = previousState;
  if (previousConfig === undefined) delete process.env.REL_AI_MCP_CONFIG; else process.env.REL_AI_MCP_CONFIG = previousConfig;
  fs.rmSync(stateDir, { recursive: true, force: true });
}

function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}

console.log('Electron service runtime serializes shutdown behind local startup.');

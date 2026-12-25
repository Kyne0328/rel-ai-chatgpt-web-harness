import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';

import { createServiceProcessClient } from '../electron/service-process-client.js';
import { projectServiceActivityEvent, projectServiceActivitySnapshot } from '../electron/service-activity-projection.js';

const projectedTask = {
  taskId: 'task-projection',
  workspace: 'repo',
  events: [{ eventId: 'private-timeline' }],
  currentOperations: [{ id: 'private-operation' }],
  principalFingerprint: 'private-principal'
};
const projectedEvent = projectServiceActivityEvent({
  phase: 'finished',
  operationId: 'operation-42',
  task: projectedTask
});
assert.equal(projectedEvent.operationId, 'operation-42', 'service activity must preserve operation correlation across the desktop boundary');
assert.equal(Object.hasOwn(projectedEvent.task, 'events'), false, 'service activity must not serialize task timelines into Electron IPC');
assert.equal(Object.hasOwn(projectedEvent.task, 'currentOperations'), false, 'service activity must not serialize active-operation payloads into Electron IPC');
assert.equal(Object.hasOwn(projectedEvent.task, 'principalFingerprint'), false, 'service activity must not serialize principal fingerprints into Electron IPC');
assert.equal(projectServiceActivityEvent({ phase: 'progress', task: projectedTask }), null, 'high-frequency progress must be dropped before Electron IPC serialization');
assert.equal(projectServiceActivitySnapshot({ tasks: [projectedTask] }).tasks[0].taskId, 'task-projection');

class FakeUtilityProcess extends EventEmitter {
  constructor() {
    super();
    this.pid = 4321;
    this.stdout = new PassThrough();
    this.stderr = new PassThrough();
    this.sent = [];
    this.killed = false;
    this.deferStop = false;
    this.deferredStopRequest = null;
    queueMicrotask(() => this.emit('spawn'));
  }

  postMessage(message) {
    this.sent.push(message);
    if (message.type !== 'request') return;
    if (message.method === 'stop' && this.deferStop) {
      this.deferredStopRequest = message;
      return;
    }
    const responses = {
      start: { ok: true, port: 4567 },
      'dashboard-bootstrap': { ok: true, port: 4567, bootstrap: 'bootstrap-token' },
      'desktop-local-usage': { source: 'local', month: message.payload.month },
      'desktop-onboarding-handoff': { completed: false, handoffPending: true },
      'desktop-task-code-workspace': { ok: true, work_id: message.payload.taskId, files: [] },
      'desktop-task-code-diff': { ok: true, work_id: message.payload.taskId, path: message.payload.path },
      'desktop-task-code-workspace-path': '/repo',
      stop: {
        ok: true,
        cleanup: {
          clean: true,
          managedProcesses: { attempted: 0, stopped: 0, orphaned: 0 },
          localService: { closed: true, forced: false }
        }
      }
    };
    queueMicrotask(() => this.emit('message', {
      type: 'response',
      id: message.id,
      ok: true,
      result: responses[message.method]
    }));
  }

  kill() {
    this.killed = true;
  }
}

const forks = [];
let child = null;
const utilityProcess = {
  fork(modulePath, args, options) {
    child = new FakeUtilityProcess();
    forks.push({ modulePath, args, options, child });
    return child;
  }
};

const nativeCalls = [];
const logs = [];
const client = createServiceProcessClient({
  utilityProcess,
  modulePath: '/app/electron/service-process.js',
  cwd: '/app',
  nativeHandlers: {
    browserPreview: () => {
      nativeCalls.push('browserPreview');
      return { ok: true };
    }
  },
  onLog: (message, options) => logs.push({ message, options })
});

client.updateContext({ status: { serverRunning: false } });
const activityEvents = [];
client.activitySource.onToolActivity(event => activityEvents.push(event));
const unsubscribeBrokenActivityListener = client.activitySource.onToolActivity(() => { throw new Error('listener boom'); });

const started = await client.start({ host: '127.0.0.1', port: 3333, token: 'secret' });
assert.equal(started.port, 4567);
assert.equal(client.isListening(), true);
assert.equal(client.port(), 4567);
assert.equal(forks.length, 1);
assert.equal(forks[0].options.serviceName, 'Rel.AI MCP Service');
assert.equal(forks[0].options.stdio, 'pipe');
assert.equal(forks[0].options.cwd, '/app');
const initialContextMessages = child.sent.filter(message => message.type === 'context');
assert.equal(initialContextMessages.length, 1, 'service startup must send the retained desktop context only once');
assert.equal(initialContextMessages[0].context.status?.serverRunning, false);

child.emit('error', {
  type: 'FatalError', location: 'C:\\private\\path',
  report: JSON.stringify({ javascriptHeap: { usedMemory: 123, memoryLimit: 456 },
    environmentVariables: { SECRET: 'must-never-log' } })
});
const fatalLog = logs.find(entry => entry.options.code === 'local_service_fatal_error');
assert.ok(fatalLog, 'fatal V8 errors must be observed without crashing Electron');
assert.deepEqual(fatalLog.options.details, { usedMemory: 123, memoryLimit: 456 });
assert.equal(JSON.stringify(fatalLog).includes('must-never-log'), false);
assert.equal(JSON.stringify(fatalLog).includes('private'), false);

child.emit('message', {
  type: 'activity',
  event: {
    phase: 'snapshot',
    snapshot: { state: 'working', activeCalls: 1, activeTaskCount: 1, tasks: [{ id: 'task-1' }] }
  }
});
assert.equal(client.activitySource.getToolActivity().state, 'working');
assert.equal(client.activitySource.getToolActivity().tasks[0].id, 'task-1');
assert.equal(activityEvents.length, 1);
child.emit('message', {
  type: 'activity',
  event: { phase: 'snapshot', snapshot: { state: 'working', activeCalls: 1, activeTaskCount: 1, tasks: [{ id: 'task-1' }] } }
});
const subscriberFailures = logs.filter(entry => entry.options.code === 'activity_listener_failed');
assert.equal(subscriberFailures.length, 1, 'a failing subscriber must be diagnosable without log spam');
assert.equal(subscriberFailures[0].options.taskId, 'task-1', 'subscriber failures should retain task correlation when the event identifies one task');
unsubscribeBrokenActivityListener();

const unsubscribeCorrelatedFailureListener = client.activitySource.onToolActivity(() => { throw new Error('correlated listener boom'); });
child.emit('message', {
  type: 'activity',
  event: { phase: 'finished', taskId: 'task-1', operationId: 'operation-42', operation: 'Read project', workspace: 'repo', ok: false }
});
const correlatedFailure = logs.filter(entry => entry.options.code === 'activity_listener_failed').at(-1);
assert.equal(correlatedFailure.options.eventId, 'operation-42', 'subscriber diagnostics must retain the projected operation ID');
unsubscribeCorrelatedFailureListener();

client.updateContext({
  runtimeLogs: { available: true, revision: 1, count: 1, entries: [{ message: 'first' }] }
});
client.updateContext({
  runtimeLogChange: { type: 'append', revision: 2, count: 2, maxEntries: 3, entry: { message: 'second' } }
});
const logDeltaMessage = child.sent.at(-1);
assert.equal(logDeltaMessage.type, 'context');
assert.equal(logDeltaMessage.context.runtimeLogChange.entry.message, 'second');
assert.equal(Object.hasOwn(logDeltaMessage.context, 'runtimeLogs'), false, 'log changes must cross the utility-process boundary as deltas');
client.updateContext({ transportEvent: { event: 'upstream_5xx', at: '2026-09-15T06:00:01.000Z' } });
const transportContextMessage = child.sent.at(-1);
assert.equal(transportContextMessage.context.transportEvent.event, 'upstream_5xx');

child.emit('message', { type: 'native-request', id: 'native-1', method: 'browserPreview', payload: {} });
await new Promise(resolve => setImmediate(resolve));
assert.deepEqual(nativeCalls, ['browserPreview']);
assert.ok(child.sent.some(message => message.type === 'native-response' && message.id === 'native-1' && message.ok === true));

child.stdout.write('service ready\n');
child.stderr.write('service warning\n');
await new Promise(resolve => setImmediate(resolve));
assert.ok(logs.some(entry => entry.message === 'service ready' && entry.options.level === 'info'));
assert.ok(logs.some(entry => entry.message === 'service warning' && entry.options.level === 'warning'));

const bootstrap = await client.dashboardBootstrap();
assert.equal(bootstrap.bootstrap, 'bootstrap-token');
assert.deepEqual(await client.getLocalUsage('2026-09'), { source: 'local', month: '2026-09' });
assert.equal((await client.markOnboardingHandoff()).handoffPending, true);
assert.deepEqual(await client.getTaskCodeWorkspace({ taskId: 'task-1' }), { ok: true, work_id: 'task-1', files: [] });
assert.deepEqual(await client.readTaskCodeDiff({ taskId: 'task-1', path: 'src/index.js' }), { ok: true, work_id: 'task-1', path: 'src/index.js' });
assert.equal(await client.getTaskCodeWorkspacePath({ taskId: 'task-1' }), '/repo');
for (const method of ['desktop-local-usage','desktop-onboarding-handoff','desktop-task-code-workspace','desktop-task-code-diff','desktop-task-code-workspace-path']) {
  assert.ok(child.sent.some(message => message.type === 'request' && message.method === method), `${method} must cross the utility-process boundary`);
}
const stopped = await client.stop();
assert.equal(stopped.cleanup.clean, true);
assert.equal(client.isListening(), false);

const exitedChild = child;
exitedChild.emit('exit', 1);
assert.equal(client.isListening(), false);
assert.equal(client.activitySource.getToolActivity().state, 'idle', 'an exited service process must not leave stale active desktop work');
assert.equal(activityEvents.at(-1).phase, 'snapshot');
assert.equal(activityEvents.at(-1).snapshot.state, 'idle');

await client.start({ host: '127.0.0.1', port: 3333, token: 'secret' });
assert.equal(forks.length, 2);
const respawnContext = child.sent.find(message => message.type === 'context');
assert.equal(respawnContext.context.runtimeLogs.revision, 2, 'a respawned service must receive the reconstructed current log snapshot');
assert.deepEqual(respawnContext.context.runtimeLogs.entries.map(entry => entry.message), ['first', 'second']);
assert.equal(Object.hasOwn(respawnContext.context, 'runtimeLogChange'), false);

child.deferStop = true;
const delayedStop = client.stop();
await new Promise(resolve => setImmediate(resolve));
assert.equal(client.isListening(), false, 'a requested stop must stop advertising the old listener before the utility response arrives');
assert.ok(child.deferredStopRequest, 'the stop request must still be in flight for the delayed-response regression case');
child.emit('message', {
  type: 'response',
  id: child.deferredStopRequest.id,
  ok: true,
  result: {
    ok: true,
    cleanup: {
      clean: true,
      managedProcesses: { attempted: 0, stopped: 0, orphaned: 0 },
      localService: { closed: true, forced: false }
    }
  }
});
await delayedStop;

await client.dispose({ stop: false });
assert.equal(child.killed, true);

// A request's promise callback can resume after this utility exits or after a
// newer stop request has retired the same utility's listener.
for (const transition of ['exit', 'stop']) {
  const sent = Promise.withResolvers();
  const children = [];
  let held = false;
  class ControlledUtility extends FakeUtilityProcess {
    postMessage(message) {
      if (!held && message.type === 'request' && message.method === 'start') {
        held = true; this.sent.push(message); sent.resolve(message); return;
      }
      super.postMessage(message);
    }
  }
  const service = createServiceProcessClient({ modulePath: '/fixture/service.js', utilityProcess: {
    fork() { const next = new ControlledUtility(); children.push(next); return next; }
  } });
  const starting = service.start();
  const request = await sent.promise;
  const old = children[0];
  if (transition === 'stop') await service.stop();
  old.emit('message', { type: 'response', id: request.id, ok: true, result: { ok: true, port: 4111 } });
  if (transition === 'exit') old.emit('exit', 1);
  await assert.rejects(starting, /superseded|no longer current/);
  assert.equal(service.port(), 0, 'an old start receipt is not a current listener');
  await service.getLocalUsage('fixture');
  assert.equal(service.isListening(), false, 'a utility used for diagnostics alone has not started a listener');
  assert.equal(children.length, transition === 'exit' ? 2 : 1);
  assert.equal((await service.start()).port, 4567, 'a fresh explicit start may publish its own port');
  assert.equal(service.isListening(), true);
  const events = [];
  service.activitySource.onToolActivity(e => events.push(e.snapshot?.state));
  children.at(-1).emit('message', { type: 'activity', event: { phase: 'snapshot',
    snapshot: { state: 'working', activeTaskCount: 1, tasks: [{ id: 'fixture-task' }] } } });
  await service.dispose({ stop: false });
  await service.dispose({ stop: false });
  assert.equal(service.activitySource.getToolActivity().activeTaskCount, 0);
  assert.deepEqual(events, ['working', 'idle'], 'clearing the owned utility must retire its published activity exactly once');
}

class DeferredSpawnUtilityProcess extends EventEmitter {
  constructor() {
    super();
    this.pid = 8765;
    this.stdout = new PassThrough();
    this.stderr = new PassThrough();
    this.killed = false;
  }

  postMessage() {}

  kill() {
    this.killed = true;
  }
}

const deferredChild = new DeferredSpawnUtilityProcess();
const deferredClient = createServiceProcessClient({
  utilityProcess: { fork: () => deferredChild },
  modulePath: '/app/electron/service-process.js'
});
const deferredStart = deferredClient.start({ host: '127.0.0.1', port: 3333, token: 'secret' });
const deferredDispose = deferredClient.dispose({ stop: false });
await assert.rejects(
  deferredStart,
  /closed during startup/i,
  'disposing before spawn must settle the pending startup instead of removing the listeners it depends on'
);
await deferredDispose;
assert.equal(deferredChild.killed, true);

let spawnWatchdogForks = 0;
const neverSpawnChild = new DeferredSpawnUtilityProcess();
const spawnWatchdogClient = createServiceProcessClient({
  utilityProcess: {
    fork() {
      spawnWatchdogForks += 1;
      return spawnWatchdogForks === 1 ? neverSpawnChild : new FakeUtilityProcess();
    }
  },
  modulePath: '/app/electron/service-process.js',
  spawnTimeoutMs: 20
});
await assert.rejects(
  () => spawnWatchdogClient.start({ host: '127.0.0.1', port: 3333, token: 'secret' }),
  error => error?.code === 'REL_AI_SERVICE_SPAWN_TIMEOUT' && /did not spawn within/i.test(error.message),
  'a utility process that never emits spawn must be invalidated instead of blocking desktop startup forever'
);
assert.equal(neverSpawnChild.killed, true, 'the spawn watchdog must terminate the unusable child');
assert.equal((await spawnWatchdogClient.start({ host: '127.0.0.1', port: 3333, token: 'secret' })).port, 4567,
  'a startup retry after a spawn timeout must use a fresh utility process');
assert.equal(spawnWatchdogForks, 2);
await spawnWatchdogClient.dispose({ stop: false });

class NonResponsiveStartUtilityProcess extends FakeUtilityProcess {
  postMessage(message) {
    this.sent.push(message);
    if (message.type === 'request' && message.method !== 'start') super.postMessage(message);
  }
}

let requestWatchdogForks = 0;
let invalidationExitCalls = 0;
const hungRequestChild = new NonResponsiveStartUtilityProcess();
const requestWatchdogClient = createServiceProcessClient({
  utilityProcess: {
    fork() {
      requestWatchdogForks += 1;
      return requestWatchdogForks === 1 ? hungRequestChild : new FakeUtilityProcess();
    }
  },
  modulePath: '/app/electron/service-process.js',
  startTimeoutMs: 20,
  onExit: () => { invalidationExitCalls += 1; }
});
await assert.rejects(
  () => requestWatchdogClient.start({ host: '127.0.0.1', port: 3333, token: 'secret' }),
  error => error?.code === 'REL_AI_SERVICE_REQUEST_TIMEOUT'
    && error?.method === 'start'
    && /request timed out: start/i.test(error.message),
  'a lifecycle request timeout must terminate the child instead of leaving a poisoned lifecycle queue behind'
);
assert.equal(hungRequestChild.killed, true, 'timed-out lifecycle requests must invalidate the owned utility process');
assert.equal(invalidationExitCalls, 0, 'intentional timeout invalidation must not trigger the unexpected-exit auto-restart path');
assert.equal((await requestWatchdogClient.start({ host: '127.0.0.1', port: 3333, token: 'secret' })).port, 4567,
  'the request after timeout must execute on a new utility process generation');
assert.equal(requestWatchdogForks, 2);
await requestWatchdogClient.dispose({ stop: false });

class UncleanStopUtilityProcess extends FakeUtilityProcess {
  postMessage(message) {
    this.sent.push(message);
    if (message.type !== 'request') return;
    const result = message.method === 'start'
      ? { ok: true, port: 4567 }
      : message.method === 'stop'
        ? { ok: false, cleanup: { clean: false, localService: { closed: false, forced: true } } }
        : null;
    if (result) queueMicrotask(() => this.emit('message', { type: 'response', id: message.id, ok: true, result }));
  }
}

let uncleanStopForks = 0;
const uncleanStopChild = new UncleanStopUtilityProcess();
const uncleanStopClient = createServiceProcessClient({
  utilityProcess: {
    fork() {
      uncleanStopForks += 1;
      return uncleanStopForks === 1 ? uncleanStopChild : new FakeUtilityProcess();
    }
  },
  modulePath: '/app/electron/service-process.js'
});
await uncleanStopClient.start({ host: '127.0.0.1', port: 3333, token: 'secret' });
const uncleanStop = await uncleanStopClient.stop();
assert.equal(uncleanStop.cleanup.clean, false);
assert.equal(uncleanStopChild.killed, true, 'an unclean stop result must invalidate the uncertain utility process generation');
assert.equal((await uncleanStopClient.start({ host: '127.0.0.1', port: 3333, token: 'secret' })).port, 4567,
  'the next start after an unclean stop must use a fresh utility process');
assert.equal(uncleanStopForks, 2);
await uncleanStopClient.dispose({ stop: false });


async function verifyClipboardAdmissionAndRetirement() {
  const child = new FakeUtilityProcess();
  let paused = false;
  let reads = 0;
  let writes = 0;
  let nativeRead = Promise.withResolvers();
  let activeSignal;
  const client = createServiceProcessClient({
    utilityProcess: { fork: () => child },
    modulePath: '/app/electron/service-process.js',
    isAdmissionPaused: () => paused,
    nativeHandlers: {
      desktopOperation: async (payload, { signal }) => {
        if (payload.action === 'clipboard_write') {
          writes++;
          return { ok: true };
        }
        reads++;
        activeSignal = signal;
        return nativeRead.promise;
      }
    }
  });
  const yieldTurn = () => new Promise(resolve => setImmediate(resolve));
  const phase = (id, action = 'clipboard_read') => child.emit('message', {
    type: 'native-request', id, method: 'desktopOperation', payload: { action }
  });
  const reply = id => child.sent.find(message => message.type === 'native-response' && message.id === id);
  try {
    await client.start();
    paused = true;
    phase('paused-read');
    phase('normalized-paused-read', ' clipboard_read ');
    phase('unchanged-write', 'clipboard_write');
    await yieldTurn();
    assert.equal(reads, 0, 'a queued inbound read cannot enter after split pause');
    assert.equal(writes, 1, 'the Clipboard Read gate must not change writes');
    assert.equal(reply('paused-read')?.ok, false);
    assert.equal(reply('normalized-paused-read')?.ok, false);
    assert.equal(reply('unchanged-write')?.ok, true);

    paused = false;
    phase('accepted-before-pause');
    assert.equal(reads, 1);
    paused = true;
    nativeRead.resolve({ ok: true, text: 'inert late observation' });
    await yieldTurn();
    assert.equal(reply('accepted-before-pause')?.ok, false);
    assert(!JSON.stringify(reply('accepted-before-pause')).includes('inert late observation'));

    paused = false;
    nativeRead = Promise.withResolvers();
    phase('unjoined-on-retirement');
    assert.equal(reads, 2);
    paused = true;
    const firstStop = await client.stop(); // Fake utility wrongly reports clean.
    assert.equal(firstStop.cleanup.clean, false);
    assert(firstStop.cleanup.errors.some(item => item.step === 'clipboardRead'));
    assert.equal(child.killed, true);
    assert.equal(activeSignal.aborted, true);
    assert.equal((await client.stop()).cleanup.clean, false,
      'retiring the utility cannot clear an unconfirmed clipboard terminal');
    nativeRead.resolve({ ok: true, text: 'inert retired owner' });
    await yieldTurn();
    assert.equal(reply('unjoined-on-retirement'), undefined);
    assert.equal((await client.stop()).cleanup.clean, false,
      'completion after retirement cannot certify the original stop');
  } finally {
    nativeRead.resolve({ ok: true });
    await client.dispose({ stop: false });
  }
}

async function verifyServiceNativeRequestLifecycle() {
  const { registerHooks } = await import('node:module');
  const { mock } = await import('node:test');
  const originalParentPort = process.parentPort;
  const parentPort = new EventEmitter();
  const messages = [];
  parentPort.postMessage = message => messages.push(message);
  let serverOptions;
  let browserOperation;
  let desktopOperation;
  let goalOperation;
  let projectBridgeConfigPath = '';
  const resumedAccounts = [];
  const previousProjectConfig = process.env.REL_AI_MCP_CONFIG;
  process.env.REL_AI_MCP_CONFIG = '/fixture/config.json';
  const server = {
    listening: true,
    address: () => ({ port: 4567 }),
    close: callback => callback(),
    closeIdleConnections() {},
    waitForShutdown: async () => ({ clean: true })
  };
  globalThis.__relaiNativeRequestModules = {
    'src/httpServer.ts': { startHttpServer: options => { serverOptions = options; return server; } },
    'src/http/close-server.js': await import('../src/http/close-server.js'),
    'src/http/desktop-project-rust-bridge.js': {
      createDesktopProjectRustBridge: options => {
        projectBridgeConfigPath = options.configPath;
        return {
          openFolder: async alias => ({ state: alias === 'fixture' ? 'opened' : 'notFound' }),
          readFileAccess: async () => ({ state: 'on' })
        };
      }
    },
    'src/toolActivity.js': { getToolActivity: () => ({}), onToolActivity: () => () => {} },
    'src/desktopManager.ts': { configureDesktopNativeBridge: operation => { desktopOperation = operation; } },
    'src/browser/nativeBridge.ts': { configureBrowserNativeBridge: operation => { browserOperation = operation; } },
    'src/browser/browserDriver.ts': { dispatchBrowserNativeEvent() {} },
    'src/chatgptGoalProtocol.js': { configureGoalBrowserTransport: transport => { goalOperation = transport; } },
    'src/core/desktop-operations.ts': { resumeDesktopGoalsForAccount: tunnelId => { resumedAccounts.push(tunnelId); return { ok: true }; } }
  };
  const serviceUrl = new URL('../electron/service-process.js?native-request-lifecycle', import.meta.url).href;
  const installedUrl = new URL('../electron/service-process.js?installed-clipboard-lease', import.meta.url).href;
  const fixtureServices = new Set([serviceUrl, installedUrl]);
  const resourceStub = 'data:text/javascript,' + encodeURIComponent(
    'export function resolveResourcePath(path) { return path; } export async function importResourceModule(path) { return globalThis.__relaiNativeRequestModules[path]; }'
  );
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      if (fixtureServices.has(context.parentURL) && specifier === './resource-path.js') {
        return { url: resourceStub, shortCircuit: true };
      }
      return nextResolve(specifier, context);
    },
    load(url, context, nextLoad) {
      const loaded = nextLoad(url, context);
      if (!fixtureServices.has(url)) return loaded;
      // Inspect the real utility module without giving the application a test API.
      return {
        ...loaded,
        source: String(loaded.source) + '\nexport const pendingNativeRequestForTest = id => pendingNativeRequests.get(id);'
      };
    }
  });
  const send = (method, id) => parentPort.emit('message', { data: { type: 'request', method, id, payload: { token: 'fixture' } } });
  const yieldTurn = () => new Promise(resolve => setImmediate(resolve));
  try {
    process.parentPort = parentPort;
    const { pendingNativeRequestForTest } = await import(serviceUrl);
    send('start', 'start-native-test');
    await yieldTurn();
    assert.ok(serverOptions, 'the production service must install its native callbacks on HTTP startup');

    const projectMessageCount = messages.length;
    assert.deepEqual(await serverOptions.openProjectFolder('fixture'), { state:'opened' });
    assert.deepEqual(await serverOptions.getProjectFileAccess(), { state:'on' });
    assert.equal(projectBridgeConfigPath, '/fixture/config.json');
    assert.equal(messages.length, projectMessageCount,
      'project folder and file-access reads must not bounce through Electron main');
    assert.equal(Object.hasOwn(serverOptions, 'openFolder'), false);
    const getLiveTunnelIds = serverOptions.getTunnelIds;
    parentPort.emit('message', { data: { type: 'context', context: { tunnelConnections: [
      { tunnelId: 'tunnel_accountA12345', enabled: true }, { tunnelId: 'tunnel_accountB12345', enabled: true }
    ] } } });
    assert.deepEqual(getLiveTunnelIds(), ['tunnel_accountA12345','tunnel_accountB12345']);
    parentPort.emit('message', { data: { type: 'context', context: { tunnelConnections: [
      { tunnelId: 'tunnel_accountA12345', enabled: true }, { tunnelId: 'tunnel_accountB12345', enabled: false }
    ] } } });
    assert.equal(serverOptions.getTunnelIds, getLiveTunnelIds, 'live IPC does not replace the listener or resolver');
    assert.deepEqual(getLiveTunnelIds(), ['tunnel_accountA12345'], 'only configured enabled tunnels may authenticate to the shared service');
    for (const tunnelId of ['tunnel_accountA12345', 'tunnel_accountB12345', 'tunnel_unknown12345']) {
      parentPort.emit('message', { data: { type: 'native-event', event: { resource: 'goal', type: 'account_signed_in', tunnelId } } });
    }
    await yieldTurn();
    assert.deepEqual(resumedAccounts, ['tunnel_accountA12345'], 'sign-in events must never resume disabled or unknown connections');
    mock.timers.enable({ apis: ['setTimeout'] });

    let pickerSettled = false;
    const picker = serverOptions.pickFolder();
    void picker.then(() => { pickerSettled = true; }, () => { pickerSettled = true; });
    const pickerRequest = messages.at(-1);
    assert.equal(pickerRequest.method, 'pickFolder');
    mock.timers.tick(31_000);
    await yieldTurn();
    assert.equal(pickerSettled, false, 'a user-controlled picker must remain open beyond machine request deadlines');
    parentPort.emit('message', { data: { type: 'native-response', id: pickerRequest.id, ok: true, result: '/chosen-folder' } });
    assert.equal(await picker, '/chosen-folder', 'a delayed selection must still reach the requesting route');

    const clipboard = new AbortController();
    const readClipboard = desktopOperation({ action: 'clipboard_read' }, { signal: clipboard.signal });
    const clipboardRequest = messages.at(-1);
    assert.equal(clipboardRequest.method, 'desktopOperation');
    assert.deepEqual(clipboardRequest.payload, { action: 'clipboard_read' });
    let clipboardSettled = false;
    void readClipboard.then(() => { clipboardSettled = true; }, () => { clipboardSettled = true; });
    const deniedClipboard = assert.rejects(readClipboard, error => error === clipboard.signal.reason);
    clipboard.abort();
    assert.deepEqual(messages.at(-1), { type: 'native-cancel', id: clipboardRequest.id });
    parentPort.emit('message', { data: { type: 'native-response', id: 'unrelated', ok: true } });
    await yieldTurn();
    assert.equal(clipboardSettled, false, 'revocation or an unrelated reply must not end the original read wait');
    parentPort.emit('message', { data: { type: 'native-response', id: clipboardRequest.id,
      ok: true, result: { ok: true, text: 'inert observation' } } });
    await deniedClipboard;
    const sentBefore = messages.length;
    await assert.rejects(desktopOperation({ action: 'clipboard_read' }, { signal: clipboard.signal }),
      error => error === clipboard.signal.reason);
    assert.equal(messages.length, sentBefore, 'an already revoked read cannot dispatch');
    const waitingClipboard = new AbortController();
    const unconfirmedRead = desktopOperation({ action: 'clipboard_read' }, { signal: waitingClipboard.signal });
    const unconfirmedId = messages.at(-1).id;
    const clipboardTimeout = assert.rejects(unconfirmedRead, /Native desktop request timed out: desktopOperation/);
    waitingClipboard.abort();
    mock.timers.tick(30_000);
    await clipboardTimeout;
    const timedOutEntry = pendingNativeRequestForTest(unconfirmedId);
    assert.ok(timedOutEntry?.clipboardRead.timedOut, 'the original native terminal remains pending');
    for (const field of ['timer', 'resolve', 'reject', 'signal', 'onAbort', 'cancel']) {
      assert.equal(timedOutEntry[field], null, 'a terminal wait must not retain any original caller state');
    }
    assert.equal(timedOutEntry.clipboardRead.notifyCancel, null,
      'the terminal wait must not retain the notifier that closes over the original signal');
    assert.equal(messages.filter(message => message.type === 'native-cancel' && message.id === unconfirmedId).length, 1);
    const beforeUnknown = messages.length;
    await assert.rejects(desktopOperation({ action: 'clipboard_read' }), /previous read completes/);
    assert.equal(messages.length, beforeUnknown, 'an unconfirmed native ID cannot accumulate newer reads');
    // Only the real terminal for that original hard-timed-out request can
    // remove the retirement obligation; no caller receives late data.
    parentPort.emit('message', { data: { type: 'native-response', id: unconfirmedId,
      ok: true, result: { ok: true, text: 'inert late timeout' } } });
    const writeClipboard = desktopOperation({ action: 'clipboard_write', text: 'inert' });
    const clipboardWriteRequest = messages.at(-1);
    assert.deepEqual(clipboardWriteRequest.payload, { action: 'clipboard_write', text: 'inert' });
    parentPort.emit('message', { data: { type: 'native-response', id: clipboardWriteRequest.id,
      ok: true, result: { ok: true, platform: 'win32' } } });
    assert.deepEqual(await writeClipboard, { ok: true, platform: 'win32' });

    const machineRequest = serverOptions.getBrowserPreview();
    const machineTimeout = assert.rejects(machineRequest, /Native desktop request timed out: browserPreview/);
    mock.timers.tick(30_000);
    await machineTimeout;
    assert.equal(messages.at(-1).type, 'native-cancel', 'machine request deadlines must still cancel native work');

    for (const action of ['stop_stalled', 'continue']) {
      let settled = false;
      const goalRequest = goalOperation({ action });
      void goalRequest.then(() => { settled = true; }, () => { settled = true; });
      const nativeGoalRequest = messages.at(-1);
      mock.timers.tick(60_000);
      await yieldTurn();
      assert.equal(settled, false, 'Goal browser navigation and stop/send readback must outlive a single protocol-read deadline');
      parentPort.emit('message', { data: { type: 'native-response', id: nativeGoalRequest.id,
        ok: true, result: { ok: true } } });
      assert.deepEqual(await goalRequest, { ok: true });
    }

    const goalController = new AbortController();
    const preparingGoal = goalOperation({ action: 'continue' }, { signal: goalController.signal });
    const goalAbort = assert.rejects(preparingGoal, error => error.code === 'BROWSER_OPERATION_CANCELLED');
    const preparingGoalId = messages.at(-1).id;
    goalController.abort();
    await goalAbort;
    assert.equal(messages.at(-1).type, 'native-cancel', 'task cancellation must reach the in-flight Goal sender');
    assert.equal(messages.at(-1).id, preparingGoalId);

    const controller = new AbortController();
    const aborted = browserOperation({ action: 'snapshot' }, { signal: controller.signal });
    const abortResult = assert.rejects(aborted, error => error.code === 'BROWSER_OPERATION_CANCELLED');
    controller.abort();
    await abortResult;

    const ownerAbort = new AbortController();
    const firstRead = desktopOperation({ action: 'clipboard_read' }, { signal: ownerAbort.signal });
    const firstId = messages.at(-1).id;
    const firstRefusal = assert.rejects(firstRead, error => error === ownerAbort.signal.reason);
    const secondRead = desktopOperation({ action: 'clipboard_read' });
    const secondId = messages.at(-1).id;
    const secondRefusal = assert.rejects(secondRead, /service is stopping/);
    ownerAbort.abort();
    const abandoned = serverOptions.pickFolder();
    const stopped = assert.rejects(abandoned, /service is stopping/);
    send('stop', 'stop-native-test');
    await stopped;
    await yieldTurn();
    assert(!messages.some(message => message.id === 'stop-native-test'), 'stop must await original read terminals');
    const afterStopStarted = messages.length;
    await assert.rejects(desktopOperation({ action: 'clipboard_read' }), /previous read completes/);
    assert.equal(messages.length, afterStopStarted, 'stop must close the Clipboard IPC admission itself');
    parentPort.emit('message', { data: { type: 'native-response', id: firstId,
      ok: true, result: { text: 'inert revoked observation' } } });
    await firstRefusal;
    await yieldTurn();
    assert(!messages.some(message => message.id === 'stop-native-test'), 'one read cannot retire another');
    assert.equal(messages.filter(message => message.type === 'native-cancel' && message.id === firstId).length, 1);
    parentPort.emit('message', { data: { type: 'native-response', id: secondId, ok: false } });
    await secondRefusal;
    await yieldTurn();
    assert.equal(messages.find(message => message.id === 'stop-native-test')?.result.cleanup.clean, true,
      'only matched native terminal replies complete a clean stop');
    send('start', 'restart-native-test');
    await yieldTurn();
    const cancelledPicker = serverOptions.pickFolder();
    const finalPicker = messages.at(-1);
    parentPort.emit('message', { data: { type: 'native-response', id: finalPicker.id, ok: true, result: null } });
    assert.equal(await cancelledPicker, null, 'the next service generation must still support user cancellation');
    const unknownRead = desktopOperation({ action: 'clipboard_read' });
    const unknownId = messages.at(-1).id;
    const unknownTimeout = assert.rejects(unknownRead, /Native desktop request timed out/);
    mock.timers.tick(30_000);
    await unknownTimeout;
    send('stop', 'cleanup-native-test');
    await yieldTurn();
    parentPort.emit('message', { data: { type: 'native-response', id: 'wrong-terminal', ok: true } });
    parentPort.emit('message', { data: { type: 'native-response', id: unknownId } });
    parentPort.emit('message', { data: { type: 'native-response', id: [unknownId], ok: true } });
    mock.timers.tick(4_999);
    await yieldTurn();
    assert(!messages.some(message => message.id === 'cleanup-native-test'));
    mock.timers.tick(1);
    await yieldTurn();
    const cleanup = messages.find(message => message.id === 'cleanup-native-test')?.result.cleanup;
    assert.equal(cleanup?.clean, false, 'caller timeout/malformed or unrelated reply is not native completion');
    assert(cleanup.errors.some(item => item.step === 'clipboardRead'));
    assert.equal(messages.filter(message => message.type === 'native-cancel' && message.id === unknownId).length, 1);

    mock.timers.reset();
    const measuredPort = new EventEmitter();
    const measuredMessages = [];
    let measuredUtility;
    let holdCheck = false;
    let heldCheck;
    measuredPort.postMessage = message => {
      measuredMessages.push(message);
      if (holdCheck && message.type === 'native-clipboard-checked') heldCheck = message;
      else queueMicrotask(() => measuredUtility.emit('message', message));
    };
    process.parentPort = measuredPort;
    const measuredState = await import(installedUrl);
    const received = [];
    const ownerStarted = Promise.withResolvers();
    const continueRead = Promise.withResolvers();
    let mode = 'normal';
    let effectCount = 0;
    let legacyClipboardCalls = 0;
    const nativeValue = { ok: true, platform: 'win32', text: 'inert é📎' };
    const measuredClient = createServiceProcessClient({
      utilityProcess: { fork() {
        measuredUtility = new FakeUtilityProcess();
        measuredUtility.postMessage = message => {
          measuredUtility.sent.push(message);
          queueMicrotask(() => measuredPort.emit('message', { data: message }));
        };
        return measuredUtility;
      } },
      modulePath: '/fixture/installed-service.js',
      nativeHandlers: {
        desktopOperation: () => { legacyClipboardCalls++; throw new Error('Unexpected fallback'); },
        browserPreview: () => ({ active: false })
      },
      installedClipboard: { async execute(request, { recheck, started }) {
        received.push(request);
        await recheck();
        await started();
        effectCount++;
        if (mode === 'late-revocation') {
          ownerStarted.resolve();
          await continueRead.promise;
          await assert.rejects(recheck(), { code: 'NATIVE_DESKTOP_TURN_UNAVAILABLE' });
          // Even a result from a defective provider must not disclose.
          return { retired: true, outcome: { ok: true, result: nativeValue } };
        }
        if (mode === 'unknown') return { retired: true, outcome: null };
        if (mode === 'unretired') return { retired: false, outcome: null };
        await recheck();
        return { retired: true, outcome: { ok: true, result: nativeValue } };
      } }
    });
    const available = { workspace: 'fixture', check: () => {} };
    await measuredClient.start({ token: 'inert' });
    assert.equal(measuredUtility.sent.find(message => message.type === 'context').installedClipboard, true);
    assert.deepEqual(await serverOptions.getBrowserPreview(), { active: false },
      'the installed Clipboard continuation must not reroute unrelated adjuncts');
    await assert.rejects(desktopOperation({ action: 'clipboard_read' }), { code: 'NATIVE_DESKTOP_TURN_UNAVAILABLE' });
    assert.equal(received.length, 0, 'an installed Clipboard request cannot synthesize its own queue admission');

    holdCheck = true;
    let leaseChecks = 0;
    const read = desktopOperation({ action: 'clipboard_read' }, {}, {
      ...available, check: () => { leaseChecks++; }
    });
    await yieldTurn();
    assert.ok(heldCheck?.ok, 'the original Utility closure replied to the first Rust challenge');
    measuredUtility.emit('message', { ...heldCheck, id: 'native-9000' });
    measuredUtility.emit('message', { ...heldCheck, sequence: heldCheck.sequence + 1 });
    measuredUtility.emit('message', { ...heldCheck, phase: 'started' });
    await yieldTurn();
    assert.equal(effectCount, 0, 'wrong request, sequence, and phase cannot start an effect');
    holdCheck = false;
    measuredUtility.emit('message', heldCheck);
    assert.deepEqual(await read, nativeValue);
    assert.equal(leaseChecks, 4, 'check at admission, Started, post-effect, and actual disclosure');
    const readRequest = measuredMessages.find(message => message.clipboardTurn);
    assert.deepEqual(readRequest.clipboardTurn, { version: 1, workspace: 'fixture' });
    assert.deepEqual(received[0], { action: 'clipboard_read', workspace: 'fixture' });
    assert.deepEqual(measuredMessages.filter(message =>
      message.type === 'native-clipboard-checked' && message.id === readRequest.id
    ).map(({ sequence, phase, ok }) => [sequence, phase, ok]),
    [[1, 'recheck', true], [2, 'started', true], [3, 'recheck', true]]);

    const written = await desktopOperation({ action: 'clipboard_write', text: 'owned value' }, {}, available);
    assert.deepEqual(written, { ok: true, platform: 'win32' }, 'never echo write input or native text');
    assert.deepEqual(received[1], { action: 'clipboard_write', workspace: 'fixture', text: 'owned value' });

    mode = 'late-revocation';
    const measuredAbort = new AbortController();
    const revoked = assert.rejects(
      desktopOperation({ action: 'clipboard_read' }, {}, { ...available, signal: measuredAbort.signal }),
      error => error === measuredAbort.signal.reason
    );
    await ownerStarted.promise;
    measuredAbort.abort();
    continueRead.resolve();
    await revoked;

    mode = 'unknown';
    await assert.rejects(desktopOperation({ action: 'clipboard_write', text: 'inert' }, {}, available),
      { code: 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN' });
    const retiredUnknown = measuredMessages.filter(message => message.clipboardTurn).at(-1);
    assert.equal(measuredState.pendingNativeRequestForTest(retiredUnknown.id), undefined,
      'unknown outcome does not invent a missing actor retirement');
    mode = 'normal';
    assert.deepEqual(await desktopOperation({ action: 'clipboard_read' }, {}, available), nativeValue);

    mode = 'unretired';
    await assert.rejects(desktopOperation({ action: 'clipboard_write', text: 'inert' }, {}, available),
      { code: 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN' });
    const unretired = measuredMessages.filter(message => message.clipboardTurn).at(-1);
    assert.equal(measuredState.pendingNativeRequestForTest(unretired.id)?.clipboardRead?.installed?.unretired, true);
    await assert.rejects(desktopOperation({ action: 'clipboard_read' }, {}, available),
      { code: 'NATIVE_DESKTOP_TURN_UNAVAILABLE' });
    assert.equal(legacyClipboardCalls, 0, 'a selected but unavailable Clipboard owner never enters Electron');
    assert.deepEqual(await serverOptions.getBrowserPreview(), { active: false });
    mock.timers.enable({ apis: ['setTimeout'] });
    const measuredStop = measuredClient.stop();
    await yieldTurn();
    mock.timers.tick(5_000);
    assert.equal((await measuredStop).cleanup.clean, false, 'missing actor retirement survives Utility stop');
  } finally {
    hooks.deregister();
    mock.timers.reset();
    if (originalParentPort === undefined) delete process.parentPort;
    else process.parentPort = originalParentPort;
    delete globalThis.__relaiNativeRequestModules;
    if (previousProjectConfig === undefined) delete process.env.REL_AI_MCP_CONFIG;
    else process.env.REL_AI_MCP_CONFIG = previousProjectConfig;
  }
}


async function verifyWithheldInstalledClipboard() {
  const blockedPeer = new FakeUtilityProcess();
  let fallback = 0;
  const installed = createServiceProcessClient({
    utilityProcess: { fork: () => blockedPeer },
    modulePath: '/fixture/installed-service.js',
    installedClipboard: {},
    nativeHandlers: { desktopOperation: () => { fallback++; } }
  });
  await installed.start();
  for (const [id, payload, clipboardTurn] of [
    ['native-1', { action: 'clipboard_read' }, { version: 1, workspace: 'fixture' }],
    ['native-2', { action: 'clipboard_write', text: 'inert' }, undefined],
    ['native-3', { action: { toString: 'not callable' } }, { version: 1, workspace: 'fixture' }]
  ]) {
    blockedPeer.emit('message', { type: 'native-request', id, method: 'desktopOperation', payload, clipboardTurn });
    assert.deepEqual(blockedPeer.sent.at(-1), {
      type: 'native-response', id, ok: false, clipboardRetired: true,
      error: { message: 'NATIVE_DESKTOP_TURN_UNAVAILABLE', code: 'NATIVE_DESKTOP_TURN_UNAVAILABLE' }
    });
  }
  assert.equal(fallback, 0, 'neither a withheld actor nor a legacy-shaped installed request can fall back');
  await installed.dispose();
}

async function verifyPortableUtilityRetirement() {
  const paused = /admission is paused/;
  const turn = () => new Promise(resolve => setImmediate(resolve));
  async function setup({ kill = 'wait', ack = true, timeout = 1_000, unreported = false } = {}) {
    const events = [];
    let held;
    let blocked = false;
    const owner = {
      portable: true,
      async closePortableGeneration(intent) { events.push(intent); return ack; }
    };
    class PortableUtility extends FakeUtilityProcess {
      postMessage(message) {
        if (unreported && message.method === 'stop') {
          this.emit('message', { type: 'response', id: message.id, ok: true,
            result: { ok: true, cleanup: { clean: true, runtimeCleanupReported: false,
              localService: { closed: true }, managedProcesses: { orphaned: 0 } } } });
          return;
        }
        super.postMessage(message);
      }
      kill() {
        this.killed = true;
        if (kill === 'throw') throw new Error('unavailable');
        if (kill === 'sync' || kill === 'false') this.emit('exit', 0);
        return kill !== 'false';
      }
    }
    const service = createServiceProcessClient({
      installedClipboard: owner, modulePath: 'inert', stopTimeoutMs: timeout,
      isAdmissionPaused: () => blocked,
      utilityProcess: { fork() { held = new PortableUtility(); return held; } },
      onExit() { events.push('unexpected'); }
    });
    await service.start({});
    blocked = true;
    return { service, held, events, unpause() { blocked = false; } };
  }
  const live = await setup();
  await assert.rejects(live.service.closePortableGeneration('restart'), paused);
  await live.service.stop();
  let disposed = false;
  const retiring = live.service.dispose({ stop: false }).then(() => { disposed = true; });
  assert.equal(live.held.killed, true);
  const foreign = new FakeUtilityProcess(); // same fake PID, different object
  foreign.emit('exit', 0);
  await turn();
  assert.equal(disposed, false, 'stop + successful kill + another Utility exit must not release the wrapper');
  await assert.rejects(live.service.closePortableGeneration('restart'), paused);
  live.held.emit('exit', 0);
  await retiring;
  await assert.rejects(live.service.closePortableGeneration('other'), paused);
  assert.equal(await live.service.closePortableGeneration('restart'), true);
  await assert.rejects(live.service.closePortableGeneration('logout'), paused);
  live.unpause();
  await assert.rejects(live.service.start({}), paused);
  assert.deepEqual(live.events, ['restart']);

  for (const ack of [true, false]) {
    const f = await setup({ kill: 'sync', ack });
    await f.service.dispose();
    if (ack) await f.service.closePortableGeneration('logout');
    else await assert.rejects(f.service.closePortableGeneration('logout'), paused);
    await assert.rejects(f.service.closePortableGeneration('logout'), paused);
    assert.deepEqual(f.events, ['logout'], 'an ambiguous close acknowledgement is never retried');
  }
  for (const mode of ['throw', 'false', 'timeout', 'nonzero', 'error', 'no-stop']) {
    const f = await setup({ kill: mode, timeout: mode === 'timeout' ? 25 : 1_000 });
    if (mode !== 'no-stop') await f.service.stop();
    const attempt = f.service.dispose({ stop: false });
    if (mode === 'nonzero') f.held.emit('exit', 1);
    if (mode === 'error') f.held.emit('error', new Error('failed'));
    if (mode === 'no-stop') f.held.emit('exit', 0);
    await assert.rejects(attempt, paused, mode);
    f.held.emit('exit', 0);
    await assert.rejects(f.service.stop(), paused);
    await assert.rejects(f.service.closePortableGeneration('restart'), paused);
    f.unpause();
    await assert.rejects(f.service.start({}), paused);
    assert.deepEqual(f.events, [], mode);
  }
  const lost = await setup();
  lost.held.emit('exit', 0);
  await assert.rejects(lost.service.stop(), paused);
  await assert.rejects(lost.service.closePortableGeneration('restart'), paused);
  assert.deepEqual(lost.events, ['unexpected']);
  const missing = await setup({ unreported: true });
  await assert.rejects(missing.service.stop(), paused);
  await assert.rejects(missing.service.closePortableGeneration('logout'), paused);
  assert.deepEqual(missing.events, []);
}

await verifyPortableUtilityRetirement();
await verifyClipboardAdmissionAndRetirement();
await verifyWithheldInstalledClipboard();
await verifyServiceNativeRequestLifecycle();

const { verifyInstalledClipboardLauncherClaim } = await import('./fixtures/installed-clipboard-launcher-claim.mjs');
await verifyInstalledClipboardLauncherClaim();

console.log('Electron utility-process service bridge contracts passed.');

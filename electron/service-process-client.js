import { applyRuntimeLogChange } from './runtime-log-snapshot.js';

const SPAWN_TIMEOUT_MS = 10_000;
const MAX_CLIPBOARD_CHECKS = 16;
const CLIPBOARD_UNAVAILABLE = 'NATIVE_DESKTOP_TURN_UNAVAILABLE';
const CLIPBOARD_WRITE_UNKNOWN = 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN';
const CLIPBOARD_ERRORS = new Set([
  CLIPBOARD_UNAVAILABLE, CLIPBOARD_WRITE_UNKNOWN, 'NATIVE_DESKTOP_TURN_EXPIRED',
  'CLIPBOARD_UNAVAILABLE', 'AUTHORIZATION_DENIED', 'COMPUTER_CONTROL_DISABLED',
  'INVALID_TOOL_ARGUMENTS'
]);
const admissionPaused = () => new Error('Rel.AI service admission is paused until the previous runtime drains.');

function unconfirmedClipboardStop(result) {
  const cleanup = result?.cleanup || {};
  const errors = Array.isArray(cleanup.errors) ? cleanup.errors : [];
  return {
    ...result, ok: false,
    cleanup: {
      ...cleanup, clean: false,
      errors: errors.some(item => item?.step === 'clipboardRead') ? errors : [
        ...errors, { step: 'clipboardRead', error: 'Native Clipboard Read completion was not confirmed.' }
      ]
    }
  };
}

// The portable wrapper removes the entire extraction when the inner
// launcher exits. A successful kill request is not an observed Utility exit.
async function retirePortableUtility(utility, timeoutMs) {
  const { promise, resolve } = Promise.withResolvers();
  const exited = code => resolve(code === 0);
  const failed = () => resolve(false);
  const timer = setTimeout(failed, timeoutMs);
  utility.once('exit', exited);
  utility.once('error', failed);
  try {
    return utility.kill() === true && await promise;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
    utility.off('exit', exited);
    utility.off('error', failed);
  }
}

function createServiceProcessClient(options = {}) {
  const {
    utilityProcess,
    modulePath,
    cwd,
    env,
    nativeHandlers = {},
    // Supplied only by the held installed launcher integration. An object
    // with no executor still selects fail-closed Clipboard, not Electron.
    installedClipboard = null,
    isAdmissionPaused = () => false,
    onLog = () => {},
    onExit = () => {},
    spawnTimeoutMs = SPAWN_TIMEOUT_MS,
    startTimeoutMs = 60_000,
    stopTimeoutMs = 12_000
  } = options;
  if (!utilityProcess || typeof utilityProcess.fork !== 'function') throw new TypeError('Electron utilityProcess is required.');
  if (!modulePath) throw new TypeError('A service-process module path is required.');

  // Only the Main-owned portable actor selects this barrier, never an env
  // var, path, IPC argument or the ordinary Windows installer. Keep the exact
  // object until both stop and exit are witnessed. Invalidation must NOT
  // turn a discarded Utility handle into a successful no-child stop.
  const portable = installedClipboard?.portable === true;
  let portableUtility = null;
  let portableRuntime = false;
  let portableStopped = false;
  let portableClosing = false;
  let child = null;
  let spawnPromise = null;
  let cancelSpawn = null;
  let requestSequence = 0;
  let activePort = 0;
  let stopGeneration = 0;
  let context = {};
  let currentActivity = emptyActivity();
  const pending = new Map();
  const activeNativeRequests = new Map();
  const activeClipboardReads = new Set();
  const clipboardChecks = new Map();
  let clipboardRetirementUnconfirmed = false;
  const activityListeners = new Set();
  const failedActivityListeners = new WeakSet();

  const activitySource = {
    getToolActivity() { return cloneActivity(currentActivity); },
    onToolActivity(listener) {
      if (typeof listener !== 'function') return () => {};
      activityListeners.add(listener);
      return () => {
        activityListeners.delete(listener);
        failedActivityListeners.delete(listener);
      };
    },
    resetToolActivity() {}
  };

  async function start(payload = {}) {
    const generation = stopGeneration;
    const owned = await ensureChild();
    const assertCurrent = () => {
      if (owned !== child || generation !== stopGeneration) throw new Error('Rel.AI service startup was superseded by a stop or utility replacement.');
    };
    assertCurrent();
    const result = await request('start', payload, startTimeoutMs);
    assertCurrent();
    activePort = Number(result?.port || 0);
    return result;
  }

  async function stop() {
    if (!child) {
      if (portableUtility) throw admissionPaused();
      const absent = { ok: true, cleanup: { clean: true, managedProcesses: { attempted: 0, stopped: 0, orphaned: 0 }, localService: { closed: true, forced: false } } };
      return clipboardRetirementUnconfirmed ? unconfirmedClipboardStop(absent) : absent;
    }
    stopGeneration++;
    activePort = 0;
    const owned = child;
    const expectedStop = requestSequence + 1;
    const reported = await request('stop', {}, stopTimeoutMs);
    const errors = reported?.cleanup?.errors;
    if (activeClipboardReads.size || (Array.isArray(errors) && errors.some(item => item?.step === 'clipboardRead'))) {
      clipboardRetirementUnconfirmed = true;
    }
    const result = clipboardRetirementUnconfirmed ? unconfirmedClipboardStop(reported) : reported;
    if (portable) {
      const cleanup = result?.cleanup;
      if (owned !== child || owned !== portableUtility || expectedStop !== requestSequence
          || result?.ok !== true || cleanup?.clean !== true
          || cleanup.localService?.closed !== true || cleanup.managedProcesses?.orphaned !== 0
          || (portableRuntime && cleanup.runtimeCleanupReported === false)) {
        invalidateChild(owned, admissionPaused());
        throw admissionPaused();
      }
      portableRuntime = false;
      portableStopped = true;
    }
    if (result?.ok === false || result?.cleanup?.clean === false) {
      invalidateChild(owned, new Error('Rel.AI service process could not confirm a clean stop.'));
    }
    return result;
  }

  async function dashboardBootstrap() {
    await ensureChild();
    return request('dashboard-bootstrap', {}, 5_000);
  }

  async function getLocalUsage(month) {
    await ensureChild();
    return request('desktop-local-usage', { month }, 5_000);
  }

  async function markOnboardingHandoff() {
    await ensureChild();
    return request('desktop-onboarding-handoff', {}, 5_000);
  }

  async function getTaskCodeWorkspace(payload) {
    await ensureChild();
    return request('desktop-task-code-workspace', payload || {}, 30_000);
  }

  async function readTaskCodeDiff(payload) {
    await ensureChild();
    return request('desktop-task-code-diff', payload || {}, 30_000);
  }

  async function getTaskCodeWorkspacePath(payload) {
    await ensureChild();
    return request('desktop-task-code-workspace-path', payload || {}, 5_000);
  }

  function updateContext(patch = {}) {
    context = { ...context, ...patch };
    if (patch.runtimeLogChange) {
      context.runtimeLogs = applyRuntimeLogChange(context.runtimeLogs, patch.runtimeLogChange);
      delete context.runtimeLogChange;
    }
    if (patch.transportEvent) delete context.transportEvent;
    sendContext(patch);
  }

  function sendNativeEvent(event) {
    if (isAdmissionPaused() || !child?.pid) return false;
    child.postMessage({ type: 'native-event', event });
    return true;
  }

  async function dispose(options = {}) {
    const owned = child;
    if (!owned) return;
    const startupPending = typeof cancelSpawn === 'function';
    if (startupPending) cancelSpawn();
    if (options.stop !== false && !startupPending) {
      try { await stop(); } catch {}
    }
    if (child !== owned) return;
    const drained = portableStopped && owned === portableUtility && !startupPending
      && !pending.size && !activeNativeRequests.size && !clipboardRetirementUnconfirmed;
    rejectPending(new Error('Rel.AI service process closed.'));
    abortNativeRequests(new Error('Rel.AI service process closed.'));
    owned.removeAllListeners();
    if (!portable) {
      try { owned.kill(); } catch {}
    }
    child = null;
    spawnPromise = null;
    cancelSpawn = null;
    activePort = 0;
    // No current utility is reporting work; this is not a descendant-exit receipt.
    publishActivity({ phase: 'snapshot', snapshot: emptyActivity() });
    if (portable) {
      if (!(await retirePortableUtility(owned, stopTimeoutMs)) || !drained) throw admissionPaused();
      portableUtility = null;
      portableStopped = false;
    }
  }

  async function closePortableGeneration(intent) {
    if (!portable || portableClosing || !isAdmissionPaused() || child || portableUtility
        || clipboardRetirementUnconfirmed || activeNativeRequests.size || clipboardChecks.size
        || !['restart', 'logout'].includes(intent)) throw admissionPaused();
    portableClosing = true;
    if (await installedClipboard.closePortableGeneration?.(intent) !== true) throw admissionPaused();
    return true;
  }

  function isListening() {
    return activePort > 0 && Boolean(child?.pid);
  }

  function port() {
    return activePort;
  }

  async function ensureChild() {
    if (isAdmissionPaused() || portableClosing || (!child && portableUtility)) throw admissionPaused();
    if (child && spawnPromise) {
      const owned = child;
      await spawnPromise;
      return owned;
    }
    const utility = utilityProcess.fork(modulePath, [], {
      serviceName: 'Rel.AI MCP Service',
      stdio: 'pipe',
      ...(cwd ? { cwd } : {}),
      ...(env ? { env } : {})
    });
    child = utility;
    if (portable) portableUtility = utility;
    bindChild(utility);
    spawnPromise = new Promise((resolve, reject) => {
      let settled = false;
      const finish = (action) => {
        if (settled) return;
        settled = true;
        clearTimeout(spawnTimer);
        utility.off('spawn', onSpawn);
        utility.off('exit', onEarlyExit);
        if (cancelSpawn === onCancel) cancelSpawn = null;
        action();
      };
      const onSpawn = () => finish(resolve);
      const onEarlyExit = code => finish(() => reject(new Error(`Rel.AI service process exited during startup with code ${code}.`)));
      const onCancel = () => finish(() => reject(new Error('Rel.AI service process closed during startup.')));
      const waitMs = Math.max(1, Number(spawnTimeoutMs || SPAWN_TIMEOUT_MS));
      const spawnTimer = setTimeout(() => finish(() => {
        const error = new Error(`Rel.AI service process did not spawn within ${Math.round(waitMs / 100) / 10} seconds.`);
        error.code = 'REL_AI_SERVICE_SPAWN_TIMEOUT';
        invalidateChild(utility, error);
        reject(error);
      }), waitMs);
      cancelSpawn = onCancel;
      utility.once('spawn', onSpawn);
      utility.once('exit', onEarlyExit);
    });
    try {
      await spawnPromise;
      sendContext();
      return utility;
    } catch (error) {
      if (child === utility) {
        child = null;
        spawnPromise = null;
      }
      throw error;
    }
  }

  function bindChild(utility) {
    utility.on('message', message => handleMessage(utility, message));
    utility.on('error', error => handleFatalError(utility, error));
    utility.on('exit', code => handleExit(utility, code));
    utility.stdout?.on('data', chunk => logChunk(chunk, 'info'));
    utility.stderr?.on('data', chunk => logChunk(chunk, 'warning'));
  }

  function handleFatalError(utility, error = {}) {
    if (utility !== child) return;
    // Fatal V8 reports can contain process arguments and private paths.
    // Keep only numeric heap measurements, not the raw diagnostic report.
    let heap = null;
    if (typeof error.report === 'string' && error.report.length <= 2_000_000) {
      try { heap = JSON.parse(error.report)?.javascriptHeap; } catch {}
    }
    const details = {};
    for (const field of ['usedMemory', 'totalMemory', 'memoryLimit', 'availableMemory']) {
      if (Number.isFinite(heap?.[field]) && heap[field] >= 0) details[field] = heap[field];
    }
    onLog('Local service encountered a fatal runtime error.', {
      level: 'error', source: 'local-service', code: 'local_service_fatal_error',
      ...(Object.keys(details).length ? { details } : {})
    });
  }

  function handleMessage(utility, message = {}) {
    if (utility !== child) return;
    if (message.type === 'response') {
      settleResponse(message);
      return;
    }
    if (message.type === 'activity') {
      const event = message.event || {};
      // The dashboard receives coalesced live progress from the local service directly.
      // Electron only needs lifecycle edges for native power, notification, and recovery state.
      if (event.phase === 'progress') return;
      publishActivity(event);
      return;
    }
    if (message.type === 'native-cancel') {
      activeNativeRequests.get(String(message.id || ''))?.abort(new Error('Native browser operation cancelled by the service process.'));
      return;
    }
    if (message.type === 'native-clipboard-checked') {
      if (typeof message.id !== 'string' || typeof message.ok !== 'boolean') return;
      const pending = clipboardChecks.get(message.id);
      if (pending && pending.sequence === message.sequence && pending.phase === message.phase) pending.finish(message.ok);
      return;
    }
    if (message.type === 'native-request') void handleNativeRequest(utility, message);
  }

  function handleExit(utility, code) {
    if (utility !== child) return;
    child = null;
    spawnPromise = null;
    activePort = 0;
    currentActivity = emptyActivity();
    publishActivity({ phase: 'snapshot', snapshot: currentActivity });
    rejectPending(new Error(`Rel.AI service process exited with code ${code}.`));
    abortNativeRequests(new Error(`Rel.AI service process exited with code ${code}.`));
    onExit({ code: Number(code || 0) });
  }

  function request(method, payload, timeoutMs) {
    if (method !== 'stop' && isAdmissionPaused()) return Promise.reject(admissionPaused());
    const utility = child;
    if (!utility) return Promise.reject(new Error('Rel.AI service process is not running.'));
    if (portable) {
      portableStopped = false;
      if (method === 'start') portableRuntime = true;
    }
    const id = `request-${++requestSequence}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        const error = new Error(`Rel.AI service request timed out: ${method}`);
        error.code = 'REL_AI_SERVICE_REQUEST_TIMEOUT';
        error.method = method;
        reject(error);
        if (method === 'start' || method === 'stop') invalidateChild(utility, error);
      }, timeoutMs);
      pending.set(id, { resolve, reject, timer });
      utility.postMessage({ type: 'request', id, method, payload });
    });
  }

  function settleResponse(message) {
    const id = String(message.id || '');
    const entry = pending.get(id);
    if (!entry) return;
    pending.delete(id);
    clearTimeout(entry.timer);
    if (message.ok) {
      entry.resolve(message.result);
      return;
    }
    const error = new Error(String(message.error?.message || 'Rel.AI service request failed.'));
    if (message.error?.code) error.code = String(message.error.code);
    entry.reject(error);
  }

  async function handleNativeRequest(utility, message) {
    const id = String(message.id || '');
    const method = String(message.method || '');
    if (activeNativeRequests.has(id)) return;
    const action = method === 'desktopOperation' && typeof message.payload?.action === 'string'
      ? message.payload.action.trim() : '';
    if (installedClipboard !== null && method === 'desktopOperation'
      && (!action || action === 'clipboard_read' || action === 'clipboard_write')) {
      return handleInstalledClipboard(utility, message, action);
    }
    const handler = nativeHandlers[method];
    const clipboardRead = action === 'clipboard_read';
    const controller = new AbortController();
    activeNativeRequests.set(id, controller);
    try {
      if (typeof handler !== 'function') throw new Error(`Unsupported native desktop request: ${method}`);
      if (clipboardRead) {
        if (isAdmissionPaused() || clipboardRetirementUnconfirmed) throw admissionPaused();
        activeClipboardReads.add(controller);
      }
      const result = await handler(message.payload || {}, { signal: controller.signal });
      if (clipboardRead) {
        controller.signal.throwIfAborted();
        if (isAdmissionPaused() || clipboardRetirementUnconfirmed) throw admissionPaused();
      }
      if (utility === child) utility.postMessage({ type: 'native-response', id: message.id, ok: true, result });
    } catch (error) {
      if (utility === child) utility.postMessage({
        type: 'native-response', id: message.id, ok: false,
        error: {
          message: error instanceof Error ? error.message : String(error || 'Native desktop request failed.'),
          ...(error?.code ? { code: String(error.code) } : {})
        }
      });
    } finally {
      if (clipboardRead) activeClipboardReads.delete(controller);
      if (activeNativeRequests.get(id) === controller) activeNativeRequests.delete(id);
    }
  }

  async function handleInstalledClipboard(utility, message, action) {
    const { id, clipboardTurn, payload } = message;
    if (typeof id !== 'string' || !/^native-[1-9]\d{0,15}$/.test(id) || activeNativeRequests.has(id)) return;
    const controller = new AbortController();
    const generation = stopGeneration;
    const isLive = () => utility === child && generation === stopGeneration
      && !controller.signal.aborted && !isAdmissionPaused() && !clipboardRetirementUnconfirmed;
    const write = action === 'clipboard_write';
    let dispatched = false;
    let retired = true;
    let rechecked = false;
    let started = false;
    let denied = false;
    let sequence = 0;
    let result;
    const lostCode = () => write && started ? CLIPBOARD_WRITE_UNKNOWN : CLIPBOARD_UNAVAILABLE;
    let errorCode = CLIPBOARD_UNAVAILABLE;
    const check = phase => new Promise((resolve, reject) => {
      const refusal = () => reject(Object.assign(new Error(CLIPBOARD_UNAVAILABLE), { code: CLIPBOARD_UNAVAILABLE }));
      if (!isLive() || denied || clipboardChecks.has(id) || sequence >= MAX_CLIPBOARD_CHECKS
        || (phase === 'started' && (started || !rechecked))) {
        denied = true;
        refusal();
        return;
      }
      const current = ++sequence;
      const finish = allowed => {
        if (clipboardChecks.get(id)?.sequence !== current) return;
        clipboardChecks.delete(id);
        controller.signal.removeEventListener('abort', abort);
        if (!allowed || !isLive()) {
          denied = true;
          refusal();
          return;
        }
        if (phase === 'started') started = true;
        else rechecked = true;
        resolve();
      };
      const abort = () => finish(false);
      clipboardChecks.set(id, { sequence: current, phase, finish });
      controller.signal.addEventListener('abort', abort, { once: true });
      try { utility.postMessage({ type: 'native-clipboard-check', id, sequence: current, phase }); }
      catch { abort(); }
    });
    try {
      if ((!write && action !== 'clipboard_read') || !isLive()
        || clipboardTurn?.version !== 1 || typeof clipboardTurn.workspace !== 'string'
        || !clipboardTurn.workspace.trim() || clipboardTurn.workspace.length > 1_000
        || payload?.action !== action || (write && typeof payload.text !== 'string')
        || typeof installedClipboard.execute !== 'function') return;
      activeNativeRequests.set(id, controller);
      activeClipboardReads.add(controller);
      dispatched = true;
      const terminal = await installedClipboard.execute(
        { action, workspace: clipboardTurn.workspace, ...(write ? { text: payload.text } : {}) },
        { signal: controller.signal, recheck: () => check('recheck'), started: () => check('started') }
      );
      retired = terminal?.retired === true;
      errorCode = lostCode();
      const outcome = terminal?.outcome;
      if (!retired) return;
      if (outcome?.ok === true && started && outcome.result?.ok === true && outcome.result.platform === 'win32'
        && (write || (!denied && isLive() && typeof outcome.result.text === 'string'))) {
        result = { ok: true, platform: 'win32', ...(!write ? { text: outcome.result.text } : {}) };
      } else if (outcome?.ok === false && CLIPBOARD_ERRORS.has(outcome.errorCode)) {
        errorCode = outcome.errorCode;
      }
    } catch {
      retired = !dispatched;
      errorCode = lostCode();
    } finally {
      clipboardChecks.get(id)?.finish(false);
      if (!retired) clipboardRetirementUnconfirmed = true;
      activeClipboardReads.delete(controller);
      if (activeNativeRequests.get(id) === controller) activeNativeRequests.delete(id);
      if (utility === child) {
        try {
          utility.postMessage({
            type: 'native-response', id, ok: Boolean(result), clipboardRetired: retired,
            ...(result ? { result } : { error: { message: errorCode, code: errorCode } })
          });
        } catch {
          invalidateChild(utility, new Error(CLIPBOARD_UNAVAILABLE));
        }
      }
    }
  }

  function abortNativeRequests(reason) {
    // Losing the utility/response path is not a terminal from the clipboard
    // handler. Preserve the uncertainty through ordinary no-child retirement.
    if (activeClipboardReads.size) clipboardRetirementUnconfirmed = true;
    for (const controller of activeNativeRequests.values()) controller.abort(reason);
    activeNativeRequests.clear();
  }

  function publishActivity(event = {}) {
    if (event.phase === 'snapshot' && event.snapshot) currentActivity = cloneActivity(event.snapshot);
    for (const listener of [...activityListeners]) {
      try {
        listener(event);
        failedActivityListeners.delete(listener);
      } catch (error) {
        if (failedActivityListeners.has(listener)) continue;
        failedActivityListeners.add(listener);
        const activityEvent = event.activityEvent || {};
        const snapshotTasks = Array.isArray(event.snapshot?.tasks) ? event.snapshot.tasks : [];
        const relatedTask = event.task || (snapshotTasks.length === 1 ? snapshotTasks[0] : null);
        onLog(`Task activity subscriber failed: ${error instanceof Error ? error.message : String(error || 'Unknown listener error')}`, {
          level: 'warning',
          source: 'desktop-observability',
          code: 'activity_listener_failed',
          taskId: event.taskId || relatedTask?.taskId || relatedTask?.id || '',
          eventId: activityEvent.eventId || activityEvent.operationId || event.operationId || '',
          workspace: event.workspace || relatedTask?.workspace || '',
          tool: event.tool || relatedTask?.lastTool || relatedTask?.tool || '',
          operation: event.operation || relatedTask?.operation || relatedTask?.lastOperation || ''
        });
      }
    }
  }

  function sendContext(patch = context) {
    if (isAdmissionPaused() || !child?.pid) return;
    child.postMessage({
      type: 'context', context: patch,
      ...(installedClipboard !== null ? { installedClipboard: true } : {})
    });
  }

  function rejectPending(error) {
    for (const entry of pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(error);
    }
    pending.clear();
  }

  function invalidateChild(utility, reason) {
    if (utility !== child) return;
    child = null;
    spawnPromise = null;
    cancelSpawn = null;
    activePort = 0;
    currentActivity = emptyActivity();
    publishActivity({ phase: 'snapshot', snapshot: currentActivity });
    rejectPending(reason instanceof Error ? reason : new Error(String(reason || 'Rel.AI service process invalidated.')));
    abortNativeRequests(reason);
    utility.removeAllListeners();
    try { utility.kill(); } catch {}
  }

  function logChunk(chunk, level) {
    const text = String(chunk || '').trim();
    if (!text) return;
    onLog(text, { level, source: 'local-service' });
  }

  return {
    start,
    stop,
    dispose,
    ...(portable ? { closePortableGeneration } : {}),
    dashboardBootstrap,
    getLocalUsage,
    markOnboardingHandoff,
    getTaskCodeWorkspace,
    readTaskCodeDiff,
    getTaskCodeWorkspacePath,
    updateContext,
    sendNativeEvent,
    isListening,
    port,
    activitySource
  };
}

function emptyActivity() {
  return { state: 'idle', activeConnectorCalls: 0, activeCalls: 0, activeTaskCount: 0, tasks: [], taskId: '', workspace: '', tool: '', operation: '', startedAt: null, lastTask: null };
}

function cloneActivity(activity = {}) {
  return {
    ...activity,
    tasks: Array.isArray(activity.tasks) ? activity.tasks.map(task => ({ ...task })) : [],
    lastTask: activity.lastTask ? { ...activity.lastTask } : null
  };
}

export { createServiceProcessClient };

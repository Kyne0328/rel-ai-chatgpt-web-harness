import process from 'node:process';

// The local HTTP listener has the same close contract in either desktop host or CLI.
function closeHttpServer(server, options = {}) {
  if (!server) return Promise.resolve({ closed: true, forced: false });
  const timeoutMs = Number(options.timeoutMs || 2500);
  return new Promise(resolve => {
    let settled = false;
    let forced = false;
    const finish = value => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(value);
    };
    const timer = setTimeout(() => {
      forced = true;
      try { server.closeAllConnections?.(); } catch {}
      finish({
        closed: false,
        forced: true,
        error: `Local HTTP server did not close within ${formatSeconds(timeoutMs)} seconds.`
      });
    }, timeoutMs);
    try {
      server.close(error => finish({
        closed: !error,
        forced,
        ...(error ? { error: errorMessage(error) } : {})
      }));
      server.closeIdleConnections?.();
    } catch (error) {
      finish({ closed: false, forced, error: errorMessage(error) });
    }
  });
}

function formatSeconds(timeoutMs) {
  return Math.round(Number(timeoutMs || 0) / 100) / 10;
}

function errorMessage(error) {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}

// The cleanup paths already return these fixed step IDs. Never log their
// associated errors, process IDs, counts, receipt data, or unknown strings.
const HTTP_SHUTDOWN_OWNER_STEPS = Object.freeze([
  'httpRequest', 'mcpTransport', 'mcpConnectionManager', 'httpShutdown',
  'fallbackResults', 'managedProcesses', 'browserSessions', 'uiSessions',
  'repositoryIntelligence', 'goalMonitor', 'mutationRecovery', 'audit',
  'taskHistory', 'analytics', 'telemetry', 'stateMaintenance',
  'knowledgeMaintenance', 'coreRuntime', 'other'
]);

function classifyHttpShutdownOwnerSteps(cleanup) {
  if (cleanup?.clean !== false) return [];
  const failures = new Set();
  for (const item of Array.isArray(cleanup.errors) ? cleanup.errors : []) {
    const step = item?.step;
    failures.add(HTTP_SHUTDOWN_OWNER_STEPS.includes(step) ? step : 'other');
  }
  const managed = cleanup.managedProcesses;
  if (managed && (managed.complete !== true || managed.unresolved > 0 || managed.orphaned > 0)) {
    failures.add('managedProcesses');
  }
  if (cleanup.repositoryIntelligence?.closed === false) failures.add('repositoryIntelligence');
  if (failures.size === 0) failures.add('other');
  return HTTP_SHUTDOWN_OWNER_STEPS.filter(step => failures.has(step));
}

const defaultPlaywrightSignals = Object.freeze({});
const httpCliPlaywrightSignals = Object.freeze({handleSIGINT:false,handleSIGTERM:false});
let playwrightSignals = defaultPlaywrightSignals;

function registerHttpCliShutdownSignals(stop) {
  process.on('SIGTERM', () => void stop('SIGTERM'));
  process.on('SIGINT', () => void stop('SIGINT'));
  // The installed HTTP CLI owns these signals and joins both browser
  // registries after transport drain. Playwright's signal handler is
  // process-global. Two owners can concurrently close the same context,
  // and a duplicate graceful close can force-kill the browser.
  playwrightSignals = httpCliPlaywrightSignals;
}

function httpCliPlaywrightShutdownOptions() {
  return playwrightSignals;
}

const HTTP_SHUTDOWN_PROGRESS = Object.freeze([
  'entered', 'listener-closed', 'requests-settled', 'transport-settled', 'core-settled', 'exit-ready'
]);
const shutdownResourceGroups = [
  ['timer','Timeout'], ['immediate','Immediate'], ['process','ProcessWrap'],
  ['pipe','PipeWrap','PipeConnectWrap','PipeServerWrap'], ['tcp','TCPServerWrap','TCPSocketWrap','TCPConnectWrap'],
  ['udp','UDPWrap'], ['worker','MessagePort'], ['signal','SignalWrap'],
  ['file','FSReqCallback','FSReqPromise','FileHandleCloseReq','FSEventWrap','StatWatcher']
];
const HTTP_SHUTDOWN_RESOURCE_KINDS = Object.freeze([...shutdownResourceGroups.map(([kind]) => kind), 'other']);
const shutdownResourceKind = new Map(shutdownResourceGroups.flatMap(([kind,...types]) => types.map(type => [type,kind])));

// Counts describe one Node event-loop snapshot, not the owner, duration,
// path, or identity of any process, pipe, timer or worker.
function classifyHttpShutdownResources(resources) {
  const counts = new Map();
  for (const type of resources) {
    const kind = shutdownResourceKind.get(type) ?? 'other';
    counts.set(kind,Math.min(3,(counts.get(kind) ?? 0) + 1));
  }
  return HTTP_SHUTDOWN_RESOURCE_KINDS.filter(kind => counts.has(kind))
    .map(kind => kind + ':' + (counts.get(kind) === 3 ? '3plus' : counts.get(kind))).join('|') || 'none';
}

let observeShutdown = false;
function recordHttpCliShutdownProgress(stage) {
  if (stage === 'entered') {
    observeShutdown = playwrightSignals === httpCliPlaywrightSignals
      && process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1';
  }
  if (observeShutdown && (HTTP_SHUTDOWN_PROGRESS.includes(stage) || stage === 'listener-failed')) {
    // Sample before writing to stderr so the observation doesn't add its own pipe.
    let resources = null;
    if (stage === 'exit-ready') {
      try { resources = classifyHttpShutdownResources(process.getActiveResourcesInfo()); } catch {}
    }
    try {
      console.error('RELAI_HTTP_SHUTDOWN_PROGRESS=' + stage);
      if (resources !== null) console.error('RELAI_HTTP_SHUTDOWN_REFS=' + resources);
    } catch {}
  }
}

export { closeHttpServer, classifyHttpShutdownOwnerSteps, HTTP_SHUTDOWN_OWNER_STEPS, HTTP_SHUTDOWN_PROGRESS,
  HTTP_SHUTDOWN_RESOURCE_KINDS, classifyHttpShutdownResources, registerHttpCliShutdownSignals,
  httpCliPlaywrightShutdownOptions, recordHttpCliShutdownProgress };

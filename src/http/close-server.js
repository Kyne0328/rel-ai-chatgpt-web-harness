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

export { closeHttpServer, classifyHttpShutdownOwnerSteps, HTTP_SHUTDOWN_OWNER_STEPS };

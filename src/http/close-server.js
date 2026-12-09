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

export { closeHttpServer };

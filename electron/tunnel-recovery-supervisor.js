import fs from 'node:fs';
import { resolveResourcePath } from './resource-path.js';

// Mandatory packaged Rust; only timer handles, promises and the application's
// existing restart callback live here. Each tunnel gets its own policy instance.
let compiled;
function owner() {
  compiled ??= new WebAssembly.Module(fs.readFileSync(resolveResourcePath('bin/relai-native/tunnel-recovery/project.wasm')));
  const { exports: r } = new WebAssembly.Instance(compiled);
  if (r.abi_version() !== 1 || r.event.length !== 6 || r.input_ptr() + 384 > r.memory.buffer.byteLength) {
    throw new Error('Incompatible Secure MCP Tunnel recovery runtime.');
  }
  return r;
}

function createTunnelRecoverySupervisor({
  restartConnection, onSchedule = () => {}, retryDelaysMs,
  now = Date.now, setTimer = setTimeout, clearTimer = clearTimeout
} = {}) {
  if (typeof restartConnection !== 'function') throw new TypeError('restartConnection is required.');
  if (typeof onSchedule !== 'function') throw new TypeError('onSchedule must be a function.');
  const r = owner(), input = new Uint8Array(r.memory.buffer, r.input_ptr(), 384);
  const delays = Array.isArray(retryDelaysMs) ? retryDelaysMs.map(Number).filter(n => Number.isFinite(n) && n >= 0) : [];
  const flights = new Map();
  let timer = null, remembered = '';

  function field(offset, value) {
    // Enums are ASCII. Unknown or oversized values stay unknown rather than
    // being truncated into a supported status. No keys, log text or IDs enter.
    if (typeof value !== 'string' || value.length > 128) return 0;
    for (let i = 0; i < value.length; i++) {
      const c = value.charCodeAt(i);
      if (c > 127) return 0;
      input[offset + i] = c;
    }
    return value.length;
  }
  function step(kind, ticket = 0n, status = {}) {
    const finishing = kind === 4;
    const state = finishing ? status?.tunnelStatus || status?.state : status?.state || status?.tunnelStatus;
    const mode = finishing ? status?.tunnelRecoveryMode || status?.recoveryMode : status?.recoveryMode || status?.tunnelRecoveryMode;
    const action = r.event(kind, ticket, field(0, state), field(128, mode),
      field(256, status?.errorCode), Number(status?.serverRunning !== false));
    const queued = r.queued();
    if (timer && timer.id !== queued) { clearTimer(timer.handle); timer = null; }
    const outage = String(status?.error || (finishing ? 'The Secure MCP Tunnel is still unavailable.'
      : state === 'degraded' ? 'The Secure MCP Tunnel is degraded.' : 'The Secure MCP Tunnel stopped unexpectedly.'));
    if (action === 4) remembered = outage;
    if (action === 1 || action === 5) {
      const attempt = r.attempt() >>> 0;
      const delayMs = delays.length ? delays[Math.min(attempt - 1, delays.length - 1)] : r.default_delay(attempt);
      const nextRetryAt = now() + delayMs;
      const pending = { id: queued, handle: null, nextRetryAt };
      timer = pending;
      pending.handle = setTimer(() => step(3, queued), delayMs);
      pending.handle?.unref?.();
      onSchedule({ attempt, delayMs, nextRetryAt, lastError: action === 5 ? remembered : outage });
      remembered = '';
    }
    if (action === 3) return flights.get(r.active());
    if (action !== 2) return;
    const active = r.active();
    let resolve, reject;
    const result = new Promise((yes, no) => { resolve = yes; reject = no; });
    flights.set(active, result);
    const run = async () => {
      let status;
      try { status = await restartConnection(); }
      catch (error) {
        status = { serverRunning: true, tunnelStatus: 'failed', errorCode: String(error?.code || 'secure_tunnel_failed'),
          error: error instanceof Error ? error.message : String(error || 'Secure MCP Tunnel retry failed.') };
      }
      try { step(4, active, status); resolve(status); }
      catch (error) { reject(error); }
      finally { flights.delete(active); }
    };
    void run();
    return result;
  }

  function snapshot() {
    return Object.freeze({ attempt: r.attempt() >>> 0, nextRetryAt: timer?.nextRetryAt ?? null,
      scheduled: r.queued() !== 0n, inFlight: r.active() !== 0n });
  }
  return Object.freeze({
    observe(status = {}) { step(1, 0n, status); return snapshot(); },
    retryNow() { return step(2); },
    cancel() { step(5); return snapshot(); },
    snapshot
  });
}

export { createTunnelRecoverySupervisor };

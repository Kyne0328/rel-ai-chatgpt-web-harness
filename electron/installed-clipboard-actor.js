import { randomUUID } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { acknowledgePortableClose, claimInstalledClipboardLauncher } from './installed-clipboard-launcher.js';

const NATIVE_DENIED = 'NATIVE_DESKTOP_TURN_UNAVAILABLE';
const WRITE_UNKNOWN = 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN';
const MAX_REQUEST = 400 * 1024;
const MAX_FRAME = MAX_REQUEST + 256;
const MAX_CHECKS = 16;
const TURN_MS = 8_000;
const RECEIVE_MS = 13_000;
const MAX_TEXT = 64 * 1024;
const LOST = Object.freeze({ retired: false, outcome: null });
const DENIED = Object.freeze({ retired: true, outcome: Object.freeze({ ok: false, errorCode: NATIVE_DENIED }) });
const ERRORS = new Set([
  NATIVE_DENIED, WRITE_UNKNOWN, 'NATIVE_DESKTOP_TURN_EXPIRED', 'CLIPBOARD_UNAVAILABLE',
  'AUTHORIZATION_DENIED', 'COMPUTER_CONTROL_DISABLED', 'INVALID_TOOL_ARGUMENTS'
]);
const frame = value => Buffer.from(JSON.stringify(value) + '\n');

function hasExactKeys(value, keys) {
  return value && typeof value === 'object' && !Array.isArray(value)
    && Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key));
}

function retiredOutcome(reply, requestId, backendSha256, write, started) {
  const worker = reply?.worker;
  const keys = ['phase', 'requestId', 'retired', 'terminal', ...(worker === undefined ? [] : ['worker'])];
  if (!hasExactKeys(reply, keys) || reply.phase !== 'retired' || reply.requestId !== requestId
    || typeof reply.retired !== 'boolean') return null;
  if (!reply.retired || reply.terminal === null) {
    return reply.terminal === null && worker === undefined ? { retired: reply.retired, outcome: null } : null;
  }
  const terminal = reply.terminal;
  const workerVerified = hasExactKeys(worker, ['pid', 'sha256'])
    && Number.isInteger(worker.pid) && worker.pid > 0 && worker.pid <= 0xffff_ffff
    && worker.sha256 === backendSha256;
  if (terminal?.phase !== 'result' || terminal.requestId !== requestId) return null;
  if (terminal.ok === true) {
    const value = terminal.result;
    if (!started || !workerVerified || !hasExactKeys(terminal, ['phase', 'requestId', 'ok', 'result'])
      || !hasExactKeys(value, write ? ['ok', 'platform'] : ['ok', 'platform', 'text'])
      || value.ok !== true || value.platform !== 'win32'
      || (!write && (typeof value.text !== 'string' || Buffer.byteLength(value.text) > MAX_TEXT))) return null;
    return { retired: true, outcome: { ok: true, result: value } };
  }
  if (!hasExactKeys(terminal, ['phase', 'requestId', 'ok', 'error'])
    || terminal.ok !== false || !ERRORS.has(terminal.error)) return null;
  if (terminal.error === WRITE_UNKNOWN) {
    if (!write || worker !== undefined) return null;
  } else if (!workerVerified && worker !== undefined) return null;
  return { retired: true, outcome: { ok: false, errorCode: terminal.error } };
}

function createClipboardExecutor(endpoint, backendSha256) {
  let active = false;
  let revoked = false;
  function execute({ action, workspace, text }, { signal, recheck, started }) {
    const write = action === 'clipboard_write';
    if (revoked || !endpoint.isLive()) return Promise.resolve(DENIED);
    if (active || signal?.aborted || (!write && action !== 'clipboard_read')
      || typeof workspace !== 'string' || !workspace.trim() || workspace.length > 1_000
      || typeof recheck !== 'function' || typeof started !== 'function'
      || (write && (typeof text !== 'string' || Buffer.byteLength(text) > MAX_TEXT))) return Promise.resolve(DENIED);

    const requestId = randomUUID();
    const wire = frame({
      version: 1, requestId, workspace, action, arguments: { action, ...(write ? { text } : {}) },
      timeoutMs: TURN_MS
    });
    if (wire.length > MAX_REQUEST) return Promise.resolve(DENIED);
    active = true;
    return new Promise(resolve => {
      const { input, output } = endpoint;
      let settled = false;
      let terminalReceived = false;
      let retirementProved = false;
      let cancelled = false;
      let admitted = false;
      let didStart = false;
      let checkCount = 0;
      let pendingCheck;
      let chunks = [];
      let bytes = 0;
      const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
      const timer = setTimeout(failed, RECEIVE_MS);

      function settle(terminal, reusable) {
        if (settled) return;
        settled = true;
        active = false;
        clearTimeout(timer);
        signal?.removeEventListener('abort', cancel);
        input.pause();
        input.removeListener('data', receive);
        input.removeListener('end', failed);
        input.removeListener('close', failed);
        input.removeListener('error', failed);
        output.removeListener('close', failed);
        output.removeListener('error', failed);
        if (!reusable) {
          revoked = true;
          endpoint.dispose();
        }
        resolve(terminal);
      }

      function send(value, sent = () => {}) {
        try { output.write(frame(value), error => error ? failed() : sent()); }
        catch { failed(); }
      }

      function failed() {
        if (settled) return;
        // Dispose closes the sole private writer. Launcher revokes even
        // when no cancellation bytes are delivered; never retry the effect.
        settle(retirementProved ? { retired: true, outcome: null } : LOST, false);
      }

      function cancel() {
        if (settled || cancelled || terminalReceived) return;
        cancelled = true;
        const waiting = pendingCheck;
        pendingCheck = null;
        send(waiting ? { phase: waiting.phase, requestId, ok: false } : { phase: 'cancel', requestId });
      }

      async function decide(phase) {
        const current = { phase };
        pendingCheck = current;
        let ok = false;
        try {
          signal?.throwIfAborted();
          await (phase === 'started' ? started() : recheck());
          signal?.throwIfAborted();
          ok = true;
        } catch {}
        if (settled || terminalReceived || pendingCheck !== current) return;
        pendingCheck = null;
        if (ok) {
          if (phase === 'started') didStart = true;
          else admitted = true;
        } else cancelled = true;
        send({ phase, requestId, ok });
      }

      function receive(chunk) {
        if (settled) return;
        if (terminalReceived || !Buffer.isBuffer(chunk) || bytes + chunk.length > MAX_FRAME) { failed(); return; }
        bytes += chunk.length;
        chunks.push(chunk);
        const end = chunk.indexOf(0x0a);
        if (end === -1) return;
        if (end !== chunk.length - 1) { failed(); return; }
        let reply;
        try { reply = JSON.parse(decoder.decode(Buffer.concat(chunks, bytes).subarray(0, bytes - 1))); }
        catch { failed(); return; }
        chunks = [];
        bytes = 0;
        if (reply?.requestId !== requestId) { failed(); return; }
        if (reply.phase === 'retired') {
          const known = retiredOutcome(reply, requestId, backendSha256, write, didStart);
          if (!known || (known.outcome?.ok && pendingCheck)) { failed(); return; }
          terminalReceived = true;
          retirementProved = known.retired;
          pendingCheck = null;
          const reusable = known.retired && known.outcome !== null && reply.worker !== undefined
            && known.outcome.errorCode !== WRITE_UNKNOWN && !cancelled;
          // Receipt follows the launcher's already-validated Job/exit/EOF,
          // not a worker-produced retirement flag. FIFO retains it before
          // any next request. The launcher owns private observation itself.
          send({ phase: 'received', requestId }, () => settle(known, reusable && endpoint.isLive()));
          return;
        }
        if (!hasExactKeys(reply, ['phase', 'requestId']) || pendingCheck || cancelled
          || ++checkCount > MAX_CHECKS || !['recheck', 'started'].includes(reply.phase)
          || (reply.phase === 'started' && (!admitted || didStart))) { failed(); return; }
        void decide(reply.phase);
      }

      input.on('data', receive);
      input.once('end', failed);
      input.once('close', failed);
      input.once('error', failed);
      output.once('close', failed);
      output.once('error', failed);
      signal?.addEventListener('abort', cancel, { once: true });
      if (!endpoint.isLive() || signal?.aborted) { settle(DENIED, endpoint.isLive()); return; }
      sendRequest();
      if (!settled) input.resume();

      function sendRequest() {
        try { output.write(wire, error => { if (error) failed(); }); }
        catch { failed(); }
      }
    });
  }

  async function closePortableGeneration(intent) {
    if (revoked || active || !endpoint.isLive()) return false;
    // No next operation on this channel even if the acknowledgement fails.
    revoked = true;
    const accepted = await acknowledgePortableClose(endpoint, intent);
    endpoint.dispose();
    return accepted;
  }

  return { execute, closePortableGeneration, isCurrent: () => !revoked && !active && endpoint.isLive() };
}

function packagedClipboardPin(app, files) {
  const file = path.join(app.getAppPath(), 'build', 'installed-clipboard-backend-pin.json');
  const stats = files.statSync(file);
  if (!stats.isFile() || stats.size < 5 || stats.size > 160) throw new Error(NATIVE_DENIED);
  const bytes = files.readFileSync(file);
  if (bytes.length !== stats.size) throw new Error(NATIVE_DENIED);
  const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
  if (text === 'null\n') return null;
  const pin = JSON.parse(text);
  if (!hasExactKeys(pin, ['size', 'sha256']) || !Number.isSafeInteger(pin.size) || pin.size <= 0 || pin.size > 512 * 1024 * 1024
    || typeof pin.sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(pin.sha256)
    || text !== JSON.stringify({ size: pin.size, sha256: pin.sha256 }) + '\n') throw new Error(NATIVE_DENIED);
  return Object.freeze(pin);
}

function createInstalledClipboardOwner({
  app, activationExecPath, utilityConfigPath, portable = false, platform = process.platform,
  files = fs, claim = claimInstalledClipboardLauncher, onPreAcceptFailure
}) {
  const windowsPackage = platform === 'win32' && app.isPackaged === true;
  if (!activationExecPath && !portable && !windowsPackage) return null;
  const refused = Object.freeze(portable ? { portable: true } : {});
  if (portable && activationExecPath) return refused;
  let pin;
  try { pin = packagedClipboardPin(app, files); }
  catch { return refused; }
  const split = Boolean(activationExecPath) || portable;
  // Only an exact null-pin development archive without a split can use the
  // Electron effect. A release payload opened directly has no trusted issuer.
  if (!pin) return split ? refused : null;
  if (!split) return refused;
  const admitted = Promise.resolve().then(() => claim({ app, packagedPin: pin, utilityConfigPath, portable, onPreAcceptFailure }))
    .then(result => result?.endpoint ? createClipboardExecutor(result.endpoint, pin.sha256) : null, () => null);
  return Object.freeze({
    ...(portable ? {
      portable: true,
      async isPortableCurrent() {
        return (await admitted)?.isCurrent() === true;
      },
      async portableInitialViewWitness() {
        // No new turn, claim, or close authority. Let the local view recorder
        // recheck this exact already-admitted generation at publication.
        return (await admitted)?.isCurrent ?? null;
      },
      async closePortableGeneration(intent) {
        const executor = await admitted;
        return executor ? executor.closePortableGeneration(intent) : false;
      }
    } : {}),
    async execute(request, lease) {
      const executor = await admitted;
      return executor ? executor.execute(request, lease) : DENIED;
    }
  });
}

export { createInstalledClipboardOwner };

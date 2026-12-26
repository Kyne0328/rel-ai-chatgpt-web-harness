import { spawn } from 'node:child_process';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import fs from 'node:fs';
import { createConnection, Socket } from 'node:net';
import path from 'node:path';

import { installedWindowsActivationPath } from './desktop-lifecycle.js';

const PROBE_MODE = '--desktop-clipboard-verify-launcher';
const PROBE_RECEIPT = Buffer.from('RELAI_WINDOWS_CLIPBOARD_LAUNCHER_PROVENANCE=verified\n');
const PIPE_ACCEPTED = Buffer.from('claim-pipe accepted\n');
const CLAIM_RECEIPT = Buffer.from('{"phase":"claimed","version":1}\n');
const SELECTED_UNAVAILABLE = Object.freeze({ required: true });
const MAX_BACKEND_BYTES = 512 * 1024 * 1024;
const PROBE_MS = 8_000;
const CLAIM_MS = 4_000;
const PROBE_KILL_GRACE_MS = 750;
const usedInputs = new WeakSet();
let inheritedInputAttempted = false;

function openInheritedWindowsMainInput() {
  if (process.platform !== 'win32' || process.type !== 'browser' || inheritedInputAttempted) return null;
  inheritedInputAttempted = true;
  // Pinned Electron's Windows Main replaces process.stdin with an EOF
  // facade. Wrap the original launcher-inherited CRT fd 0 instead.
  // Windows libuv duplicates stdio pipe handles without inheritance, so
  // closing this Socket retires only the wrapper, never the original fd.
  // Do not start a read until the pinned backend has attested this object.
  const input = new Socket({ fd: 0, readable: true, writable: false, manualStart: true });
  input.unref();
  return input;
}

function removeErrorAfterClose(stream, listener) {
  if (stream.closed) stream.removeListener('error', listener);
  else stream.once('close', () => stream.removeListener('error', listener));
}

function sameOpenFile(before, after) {
  return after.isFile() && after.nlink === 1n
    && ['dev', 'ino', 'size', 'mtimeNs', 'ctimeNs'].every(field => before[field] === after[field]);
}

async function measuredBackend(file, pin, files) {
  if (!Number.isSafeInteger(pin?.size) || pin.size <= 0 || pin.size > MAX_BACKEND_BYTES
    || typeof pin.sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(pin.sha256)) return null;
  if (files.realpathSync.native(file) !== file) return null;
  const before = files.lstatSync(file, { bigint: true });
  if (!before.isFile() || before.nlink !== 1n || before.size !== BigInt(pin.size)) return null;
  const handle = await files.promises.open(file, 'r');
  let retained = false;
  try {
    const unchanged = async () => sameOpenFile(before, await handle.stat({ bigint: true }))
      && sameOpenFile(before, files.lstatSync(file, { bigint: true }))
      && files.realpathSync.native(file) === file;
    if (!(await unchanged())) return null;
    const digest = createHash('sha256');
    let bytes = 0;
    for await (const chunk of handle.createReadStream({ autoClose: false })) {
      bytes += chunk.length;
      if (bytes > pin.size) return null;
      digest.update(chunk);
    }
    if (bytes !== pin.size || digest.digest('hex') !== pin.sha256 || !(await unchanged())) return null;
    retained = true;
    return { unchanged, close: () => handle.close() };
  } catch {
    return null;
  } finally {
    // Transfer the same descriptor to the caller only after verification.
    // A racing writable image is not safe to execute based on a JS digest
    // alone; the genuine launcher holds its no-write/delete pin through claim.
    if (!retained) await handle.close().catch(() => {});
  }
}

async function verifyInheritedEndpoint(executable, spawnChild, retain) {
  return new Promise(resolve => {
    let probe;
    try {
      // Borrow the original readable stream object, not an ambient CRT
      // slot. No child, including this verifier, receives the reply socket.
      probe = spawnChild(executable, [PROBE_MODE], {
        shell: false, windowsHide: true, stdio: [retain.input, 'ignore', 'pipe'], env: {}
      });
    } catch { resolve(false); return; }
    let off = 0;
    let valid = true;
    let settled = false;
    let timeout;
    let killGrace;
    const done = ok => {
      if (settled) return;
      settled = true;
      clearTimeout(timeout);
      clearTimeout(killGrace);
      resolve(ok);
    };
    const stop = () => {
      if (!valid || settled) return;
      valid = false;
      clearTimeout(timeout);
      killGrace = setTimeout(() => done(false), PROBE_KILL_GRACE_MS);
      try { probe.kill(); } catch {}
    };
    probe.once('error', stop);
    probe.once('close', (code, signal) => done(valid && off === PROBE_RECEIPT.length
      && code === 0 && signal === null && retain.isLive()));
    probe.stderr?.once('error', stop);
    probe.stderr?.on('data', bytes => {
      if (!valid || settled) return;
      if (!Buffer.isBuffer(bytes) || off + bytes.length > PROBE_RECEIPT.length
        || !bytes.equals(PROBE_RECEIPT.subarray(off, off + bytes.length))) {
        stop();
        return;
      }
      off += bytes.length;
    });
    timeout = setTimeout(stop, PROBE_MS);
    if (!probe.stderr) stop();
  });
}

function retainOriginalStreams(input, output, ownsInput, observeLoss) {
  let live = true;
  const revoke = () => {
    if (!live) return;
    live = false;
    input.pause();
    if (ownsInput) input.destroy();
    output.destroy();
  };
  const retire = reason => !observeLoss ? revoke : () => {
    if (live) observeLoss(reason);
    revoke();
  };
  const inletEnd = retire('inlet-end');
  const inletClose = retire('inlet-close');
  const inletError = retire('inlet-error');
  const replyFinish = retire('reply-finish');
  const replyClose = retire('reply-close');
  const replyError = retire('reply-error');
  input.once('end', inletEnd);
  input.once('close', inletClose);
  input.on('error', inletError);
  output.once('finish', replyFinish);
  output.once('close', replyClose);
  output.on('error', replyError);
  return Object.freeze({
    input, output,
    isLive: () => live && input.readable && output.writable && !input.destroyed && !output.destroyed,
    dispose() {
      revoke();
      input.removeListener('end', inletEnd);
      input.removeListener('close', inletClose);
      if (ownsInput) removeErrorAfterClose(input, inletError);
      else input.removeListener('error', inletError);
      output.removeListener('finish', replyFinish);
      output.removeListener('close', replyClose);
      // Pending I/O may complete with an error during destroy.
      removeErrorAfterClose(output, replyError);
    }
  });
}

function expectFrame(endpoint, length, acceptChunk, write, onFailure) {
  return new Promise(resolve => {
    const { input, output } = endpoint;
    let offset = 0;
    let wrote = !write;
    let settled = false;
    const finish = (ok, reason) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      input.pause();
      input.removeListener('data', consume);
      input.removeListener('end', failed);
      input.removeListener('close', failed);
      input.removeListener('error', failed);
      output?.removeListener('close', failed);
      output?.removeListener('error', failed);
      const accepted = ok && endpoint.isLive();
      if (!accepted) onFailure?.(reason ?? 'not-live');
      resolve(accepted);
    };
    const failed = () => finish(false, 'stream-closed');
    const consume = bytes => {
      if (!Buffer.isBuffer(bytes) || offset + bytes.length > length || !acceptChunk(bytes, offset)) {
        finish(false, 'bad-frame');
        return;
      }
      offset += bytes.length;
      if (offset === length && wrote) finish(true);
    };
    const timer = setTimeout(() => finish(false, 'timeout'), CLAIM_MS);
    if (!endpoint.isLive()) { finish(false, 'not-live'); return; }
    input.once('end', failed);
    input.once('close', failed);
    input.once('error', failed);
    output?.once('close', failed);
    output?.once('error', failed);
    if (write) {
      try {
        output.write(write, error => {
          if (error) { failed(); return; }
          wrote = true;
          if (offset === length) finish(true);
        });
      } catch { failed(); return; }
    }
    if (!settled) {
      input.on('data', consume);
      input.resume();
    }
  });
}

function expectExactFrame(endpoint, expected, write, onFailure) {
  return expectFrame(endpoint, expected.length,
    (bytes, offset) => bytes.equals(expected.subarray(offset, offset + bytes.length)), write, onFailure);
}

async function readPipeOffer(endpoint, role, pid) {
  if (!Number.isSafeInteger(pid) || pid <= 0) return null;
  const start = Buffer.from(`{"version":1,"installedBootstrap":{"role":"${role}","electronPid":${pid},"claimPipe":"`);
  const end = Buffer.from('"}}\n');
  const frame = Buffer.alloc(start.length + 32 + end.length);
  if (!(await expectFrame(endpoint, frame.length, (bytes, offset) => { bytes.copy(frame, offset); return true; }))
      || !frame.subarray(0, start.length).equals(start)
      || !frame.subarray(-end.length).equals(end)) return null;
  const id = frame.subarray(start.length, start.length + 32).toString('latin1');
  // The attested launcher sends only an ID for a local, fixed role endpoint.
  // No environment, arbitrary path, UNC host, or JavaScript PID is authority.
  return /^[0-9a-f]{32}$/.test(id) ? String.raw`\\.\pipe\RelAiDesktop-${id}-claim` : null;
}

function waitConnected(endpoint, onFailure) {
  const { output } = endpoint;
  return new Promise(resolve => {
    const finish = (value, reason) => {
      clearTimeout(timer);
      output.removeListener('connect', connected);
      output.removeListener('close', failed);
      output.removeListener('error', failed);
      const connectedAndLive = value && endpoint.isLive();
      if (!connectedAndLive) onFailure?.(reason ?? 'not-live');
      resolve(connectedAndLive);
    };
    const connected = () => finish(true);
    const failed = () => finish(false, 'stream-closed');
    const timer = setTimeout(() => finish(false, 'timeout'), CLAIM_MS);
    const pending = output.connecting === true;
    if (!pending || !endpoint.isLive()) {
      finish(false, pending ? 'not-live' : 'not-pending');
      return;
    }
    output.once('connect', connected);
    output.once('close', failed);
    output.once('error', failed);
  });
}

// The extraction path and environment identify legacy lifecycle behavior
// only. Authority still requires the same held backend, inherited kernel
// endpoints and exact, role-specific launcher claim below.
function portableLayout(app, execPath, resourcesPath, files, env) {
  const win = path.win32;
  const root = win.dirname(execPath);
  if (!/^[a-z]:[\\/]/i.test(execPath) || win.basename(execPath) !== 'Rel.AI MCP Portable Electron.exe'
      || resourcesPath !== win.join(root, 'resources') || app.getAppPath() !== win.join(resourcesPath, 'app.asar')
      || !env.PORTABLE_EXECUTABLE_DIR || !env.PORTABLE_EXECUTABLE_FILE || !env.PORTABLE_EXECUTABLE_APP_FILENAME
      || win.dirname(env.PORTABLE_EXECUTABLE_FILE) !== env.PORTABLE_EXECUTABLE_DIR) return false;
  for (const entry of [execPath, win.join(root, 'Rel.AI MCP.exe')]) {
    const info = files.lstatSync(entry);
    if (!info.isFile() || info.nlink !== 1 || files.realpathSync.native(entry) !== entry) return false;
  }
  try {
    files.lstatSync(win.join(resourcesPath, 'app-update.yml'));
    return false;
  } catch (error) {
    return error?.code === 'ENOENT';
  }
}

// Terminal only. No executable, arguments, data, or Work authority crosses
// this boundary. The held launcher, not Main, owns the original argument tail.
async function acknowledgePortableClose(endpoint, intent) {
  if (!['restart', 'logout'].includes(intent) || !endpoint.isLive()) return false;
  const requestId = randomUUID();
  const line = phase => Buffer.from(JSON.stringify({ phase, intent, requestId }) + '\n');
  return expectExactFrame(endpoint, line('portableClosing'), line('portableClose'));
}

/**
 * Main-only selection. The final NSIS backend pin must come from the sealed
 * application build, never the outer bootstrap inventory, environment or
 * RPC input. No Clipboard work is submitted as part of this handshake.
 */
async function claimInstalledClipboardLauncher({
  app, packagedPin, utilityConfigPath, portable = false, platform = process.platform, env = process.env,
  execPath = process.execPath, resourcesPath = process.resourcesPath, files = fs,
  spawnChild = spawn, stdin, connectOutput = createConnection, selfPid = process.pid, onPreAcceptFailure
} = {}) {
  if (!packagedPin || platform !== 'win32' || app?.isPackaged !== true) return null;
  let stable;
  try {
    stable = portable ? portableLayout(app, execPath, resourcesPath, files, env)
      : installedWindowsActivationPath({ app, platform, env, execPath, resourcesPath, files });
  }
  catch { return SELECTED_UNAVAILABLE; }
  if (!stable) return portable ? SELECTED_UNAVAILABLE : null;
  if (typeof utilityConfigPath !== 'string' || !path.win32.isAbsolute(utilityConfigPath)) return SELECTED_UNAVAILABLE;

  const ownsInput = stdin === undefined;
  let input;
  let alive = true;
  const inputFailed = () => { alive = false; };
  let endpoint;
  let backend;
  let claimed = false;
  let carrierLoss;
  let preAcceptFailure;
  const observeLoss = onPreAcceptFailure ? reason => { carrierLoss ??= reason; } : undefined;
  const failedAt = stage => onPreAcceptFailure ? reason => {
    preAcceptFailure ??= { stage, reason: carrierLoss ?? reason };
  } : undefined;
  try {
    input = ownsInput ? openInheritedWindowsMainInput() : stdin();
    if (!input) return SELECTED_UNAVAILABLE;
    if (ownsInput) input.on('error', inputFailed);
    if (input.isTTY || usedInputs.has(input)
        || (ownsInput ? input.writable !== false : input.fd !== 0)) return SELECTED_UNAVAILABLE;
    usedInputs.add(input);
    if (!ownsInput) input.on('error', inputFailed);
    const inherited = { input, isLive: () => alive && input.readable && !input.destroyed };
    const file = path.win32.join(resourcesPath, 'bin', 'relai-native', 'desktop-backend', 'relai-mcp.exe');
    backend = await measuredBackend(file, packagedPin, files);
    if (!backend || !inherited.isLive() || !(await verifyInheritedEndpoint(file, spawnChild, inherited))
      || !(await backend.unchanged())) return SELECTED_UNAVAILABLE;

    const role = portable ? 'windows-portable-electron' : 'windows-installed-electron';
    const claimPath = await readPipeOffer(inherited, role, selfPid);
    if (!claimPath || !inherited.isLive()) return SELECTED_UNAVAILABLE;

    // libuv opens the named client with null security attributes. Do not pass
    // this socket to any child or use stdout as a fallback. A write-only
    // server has immediate read EOF; keep the writable half alive.
    const output = connectOutput({ path: claimPath, allowHalfOpen: true });
    endpoint = retainOriginalStreams(input, output, ownsInput, observeLoss);
    if (!(await waitConnected(endpoint, failedAt('connect')))
        || !(await expectExactFrame(endpoint, PIPE_ACCEPTED, undefined, failedAt('accept')))) {
      return SELECTED_UNAVAILABLE;
    }
    // No write precedes acceptance from the independently attested input.
    // Bind this exact client to that channel before exposing profile bytes.
    const probe = randomBytes(16).toString('hex');
    if (!(await expectExactFrame(endpoint, Buffer.from(`claim-pipe bound ${probe}\n`),
      Buffer.from(`claim-pipe probe ${probe}\n`))) || !(await backend.unchanged())) return SELECTED_UNAVAILABLE;
    output.unref();
    const profileSha256 = createHash('sha256').update(utilityConfigPath, 'utf8').digest('hex');
    const claim = Buffer.from(JSON.stringify({ phase: 'claim', version: 1, profileSha256 }) + '\n');
    if (!(await expectExactFrame(endpoint, CLAIM_RECEIPT, claim))) return SELECTED_UNAVAILABLE;
    claimed = true;
    return Object.freeze({ required: true, endpoint });
  } catch {
    return SELECTED_UNAVAILABLE;
  } finally {
    if (input && ownsInput && !endpoint) {
      // The handoff never took ownership. Do not keep or reopen the duplicate.
      removeErrorAfterClose(input, inputFailed);
      input.destroy();
    } else input?.removeListener('error', inputFailed);
    if (!claimed) endpoint?.dispose();
    await backend?.close().catch(() => {});
    if (preAcceptFailure) {
      // Observation only, after carrier disposal and backend pin cleanup.
      try { onPreAcceptFailure(preAcceptFailure); } catch {}
    }
  }
}

export { acknowledgePortableClose, claimInstalledClipboardLauncher };

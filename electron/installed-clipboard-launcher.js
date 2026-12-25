import { spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

import { installedWindowsActivationPath } from './desktop-lifecycle.js';

const PROBE_MODE = '--desktop-clipboard-verify-launcher';
const PROBE_RECEIPT = Buffer.from('RELAI_WINDOWS_CLIPBOARD_LAUNCHER_PROVENANCE=verified\n');
const CLAIM_RECEIPT = Buffer.from('{"phase":"claimed","version":1}\n');
const SELECTED_UNAVAILABLE = Object.freeze({ required: true });
const MAX_BACKEND_BYTES = 512 * 1024 * 1024;
const PROBE_MS = 8_000;
const CLAIM_MS = 4_000;
const PROBE_KILL_GRACE_MS = 750;
const usedStreams = new WeakSet();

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
      // Do not use 'pipe' for 0 or 1. Windows libuv duplicates these
      // descriptor objects; only the verifier's diagnostic fd 2 is new.
      probe = spawnChild(executable, [PROBE_MODE], {
        shell: false, windowsHide: true, stdio: [0, 1, 'pipe'], env: {}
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

function retainOriginalStreams(input, output) {
  let live = true;
  const revoke = () => {
    if (!live) return;
    live = false;
    input.pause();
  };
  input.once('end', revoke);
  input.once('close', revoke);
  input.on('error', revoke);
  output.once('finish', revoke);
  output.once('close', revoke);
  output.on('error', revoke);
  return Object.freeze({
    input, output,
    isLive: () => live && input.readable && output.writable && !input.destroyed && !output.destroyed,
    dispose() {
      revoke();
      input.removeListener('end', revoke);
      input.removeListener('close', revoke);
      input.removeListener('error', revoke);
      output.removeListener('finish', revoke);
      output.removeListener('close', revoke);
      output.removeListener('error', revoke);
    }
  });
}

function expectExactFrame(endpoint, expected, write) {
  return new Promise(resolve => {
    const { input, output } = endpoint;
    let offset = 0;
    let wrote = !write;
    let settled = false;
    const finish = ok => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      input.pause();
      input.removeListener('data', consume);
      input.removeListener('end', failed);
      input.removeListener('close', failed);
      input.removeListener('error', failed);
      output.removeListener('close', failed);
      output.removeListener('error', failed);
      resolve(ok && endpoint.isLive());
    };
    const failed = () => finish(false);
    const consume = bytes => {
      if (!Buffer.isBuffer(bytes) || offset + bytes.length > expected.length
        || !bytes.equals(expected.subarray(offset, offset + bytes.length))) {
        failed();
        return;
      }
      offset += bytes.length;
      if (offset === expected.length && wrote) finish(true);
    };
    const timer = setTimeout(failed, CLAIM_MS);
    if (!endpoint.isLive()) { failed(); return; }
    input.once('end', failed);
    input.once('close', failed);
    input.once('error', failed);
    output.once('close', failed);
    output.once('error', failed);
    if (write) {
      try {
        output.write(write, error => {
          if (error) { failed(); return; }
          wrote = true;
          if (offset === expected.length) finish(true);
        });
      } catch { failed(); return; }
    }
    if (!settled) {
      input.on('data', consume);
      input.resume();
    }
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
  spawnChild = spawn, stdio = () => [process.stdin, process.stdout], selfPid = process.pid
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

  let endpoint;
  let backend;
  let claimed = false;
  try {
    const [input, output] = stdio();
    if (!input || !output || input === output || input.fd !== 0 || output.fd !== 1
      || input.isTTY || output.isTTY || usedStreams.has(input) || usedStreams.has(output)) return SELECTED_UNAVAILABLE;
    usedStreams.add(input);
    usedStreams.add(output);
    endpoint = retainOriginalStreams(input, output);
    if (!endpoint.isLive()) return SELECTED_UNAVAILABLE;

    const file = path.win32.join(resourcesPath, 'bin', 'relai-native', 'desktop-backend', 'relai-mcp.exe');
    backend = await measuredBackend(file, packagedPin, files);
    if (!backend || !endpoint.isLive() || !(await verifyInheritedEndpoint(file, spawnChild, endpoint))
      || !(await backend.unchanged())) return SELECTED_UNAVAILABLE;

    // The old startup frame is diagnostic only. It is consumed only after
    // the exact executable attested both actual inherited kernel endpoints.
    const startup = Buffer.from(JSON.stringify({
      version: 1, installedBootstrap: { role: portable ? 'windows-portable-electron' : 'windows-installed-electron', electronPid: selfPid }
    }) + '\n');
    if (!(await expectExactFrame(endpoint, startup))) return SELECTED_UNAVAILABLE;
    const profileSha256 = createHash('sha256').update(utilityConfigPath, 'utf8').digest('hex');
    const claim = Buffer.from(JSON.stringify({ phase: 'claim', version: 1, profileSha256 }) + '\n');
    if (!(await expectExactFrame(endpoint, CLAIM_RECEIPT, claim))) return SELECTED_UNAVAILABLE;
    claimed = true;
    return Object.freeze({ required: true, endpoint });
  } catch {
    return SELECTED_UNAVAILABLE;
  } finally {
    await backend?.close().catch(() => {});
    if (!claimed) endpoint?.dispose();
  }
}

export { acknowledgePortableClose, claimInstalledClipboardLauncher };

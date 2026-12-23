// Private Electron main adapter only. The installed backend owns the fixed
// journal and every decision; there is no repository or JS persistence fallback.
import { execFile, spawnSync } from 'node:child_process';
import * as path from 'node:path';

const COMMAND = ['--desktop-update-handoff'];
const LINUX_CHECK = ['--desktop-window-session', 'update-check'];

// One awaited eligibility snapshot at construction, before any update
// timer or feed request. Only the installed shell selects the resource root.
async function linuxUpdateSupported(appImage) {
  try {
    const cwd = process.resourcesPath;
    if (process.platform !== 'linux' || !path.isAbsolute(cwd)) return null;
    const binary = path.join(cwd, 'bin/relai-native/desktop-backend/relai-mcp');
    const state = await invoke(binary, LINUX_CHECK, {
      cwd, env:{}, shell:false, timeout:4000, maxBuffer:4096, killSignal:'SIGKILL', encoding:'utf8'
    }, { op:'checkSupport', appImage }, true);
    return typeof state?.supported === 'boolean' && Object.keys(state).length === 1 ? state.supported : null;
  } catch {
    return null;
  }
}

function updateInstallMarkerPath(app) {
  if (!app || typeof app.getPath !== 'function') throw new TypeError('Electron app path access is required.');
  return path.join(app.getPath('userData'), 'update-installing.json');
}

function invocation(app, linuxCheck = false) {
  const cwd = path.dirname(updateInstallMarkerPath(app));
  if (!path.isAbsolute(cwd) || !path.isAbsolute(process.resourcesPath)) throw new Error('Desktop profile unavailable.');
  const binary = path.join(process.resourcesPath, 'bin/relai-native/desktop-backend',
    linuxCheck ? 'relai-mcp' : 'relai-mcp.exe');
  const env = process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {};
  return { binary, options:{ cwd, env, shell:false, windowsHide:true, timeout:4000,
    maxBuffer:16 * 1024, killSignal:'SIGKILL', encoding:'utf8' } };
}

function unavailable(linuxCheck = false) {
  return new Error(linuxCheck ? 'The update-check time store is unavailable.' : 'The Windows update handoff is unavailable.');
}

// The launch guard and the user's explicit discard run synchronously before
// the single-instance lock. No async launch can race that decision.
function sync(app, request) {
  const { binary, options } = invocation(app);
  const result = spawnSync(binary, COMMAND, { ...options, input:JSON.stringify(request) });
  if (result.error || result.status !== 0 || result.stderr) throw unavailable();
  return JSON.parse(result.stdout);
}

function invoke(binary, args, options, request, linuxCheck) {
  return new Promise((resolve, reject) => {
    let inputFailed = false;
    const child = execFile(binary, args, options, (error, stdout, stderr) => {
      if (inputFailed || error || stderr) return reject(unavailable(linuxCheck));
      try { resolve(JSON.parse(stdout)); } catch { reject(unavailable(linuxCheck)); }
    });
    // An input error must not let the next queued operation overlap a
    // possibly still-running writer. Settle only on execFile completion.
    if (!child.stdin) { inputFailed = true; return; }
    child.stdin.on('error', () => { inputFailed = true; });
    child.stdin.end(JSON.stringify(request));
  });
}

// Preserve write ordering through shutdown and updater failure callbacks.
// Await process close before returning control to quitAndInstall.
let pending = Promise.resolve();
function write(app, request, linuxCheck = false) {
  const { binary, options } = invocation(app, linuxCheck);
  const args = linuxCheck ? LINUX_CHECK : COMMAND;
  const call = () => invoke(binary, args, options, request, linuxCheck);
  const current = pending.then(call);
  pending = current.catch(() => {});
  return current;
}

// A single queue also orders event and explicit update-check writes. No
// timestamp request can select an installation phase, path, or launch clock.
async function updateCheckTime(app, lastCheckAt) {
  const linuxCheck = process.platform === 'linux' && app.isPackaged === true;
  const save = lastCheckAt !== undefined;
  if (save && (!Number.isSafeInteger(lastCheckAt) || lastCheckAt < 0)) throw unavailable(linuxCheck);
  const state = await write(app, save ? { op:'saveCheck', lastCheckAt } : { op:'readCheck' }, linuxCheck);
  if (!Number.isSafeInteger(state?.lastCheckAt) || state.lastCheckAt < 0 || Object.keys(state).length !== 1
    || (save && state.lastCheckAt !== lastCheckAt)) throw unavailable(linuxCheck);
  return state;
}

function withPath(app, marker) {
  return marker && { ...marker, path:updateInstallMarkerPath(app) };
}

async function createUpdateInstallMarker(app, options = {}) {
  return withPath(app, await write(app, {
    op:'create', targetVersion:String(options.targetVersion || ''), sourcePid:process.pid
  }));
}

async function markUpdateInstallPhase(app, phase, options = {}) {
  return withPath(app, await write(app, { op:'mark', phase, message:String(options.message || '') }));
}

async function clearUpdateInstallMarker(app) {
  return write(app, { op:'clear' });
}

function clearUpdateInstallMarkerSync(app) {
  return sync(app, { op:'clear' });
}

function readUpdateInstallMarker(app) {
  return withPath(app, sync(app, { op:'read' }));
}

function updateInstallLaunchGuard(app, options = {}) {
  if (options.platform !== 'win32' || options.packaged !== true) return { blocked:false, marker:null, reason:'' };
  const updated = Array.isArray(options.argv) && options.argv.includes('--updated');
  const result = sync(app, { op:'guard', updated });
  if (typeof result?.blocked !== 'boolean' || typeof result.reason !== 'string') throw unavailable();
  return { ...result, marker:withPath(app, result.marker) };
}

const timingFields = new Set([
  'totalMs', 'preparingMs', 'stoppingMs', 'closingMs', 'installingMs', 'startingMs', 'completeMs'
]);

async function completeUpdateInstallMarker(app, { phase, startedAt, events }) {
  const result = await write(app, { op:'complete', previous:{ phase, startedAt, events } });
  const timing = result?.timing;
  if (!result || Object.keys(result).length !== 2
    || (result.targetVersion !== null && typeof result.targetVersion !== 'string')
    || !timing || typeof timing !== 'object' || Array.isArray(timing) || !Object.hasOwn(timing, 'totalMs')
    || Object.entries(timing).some(([field, ms]) => !timingFields.has(field) || !Number.isSafeInteger(ms) || ms < 0)) {
    throw unavailable();
  }
  return result;
}

export {
  linuxUpdateSupported, clearUpdateInstallMarker, clearUpdateInstallMarkerSync, createUpdateInstallMarker, markUpdateInstallPhase, readUpdateInstallMarker, updateCheckTime, updateInstallLaunchGuard, updateInstallMarkerPath, completeUpdateInstallMarker
};

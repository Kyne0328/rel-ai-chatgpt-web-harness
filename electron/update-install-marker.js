// Private Electron main adapter only. The installed backend owns the fixed
// journal and every decision; there is no repository or JS persistence fallback.
import { execFile, spawnSync } from 'node:child_process';
import * as path from 'node:path';

const COMMAND = ['--desktop-update-handoff'];

function updateInstallMarkerPath(app) {
  if (!app || typeof app.getPath !== 'function') throw new TypeError('Electron app path access is required.');
  return path.join(app.getPath('userData'), 'update-installing.json');
}

function invocation(app) {
  const cwd = path.dirname(updateInstallMarkerPath(app));
  if (!path.isAbsolute(cwd) || !path.isAbsolute(process.resourcesPath)) throw new Error('Desktop profile unavailable.');
  const binary = path.join(process.resourcesPath, 'bin/relai-native/desktop-backend/relai-mcp.exe');
  const env = process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {};
  return { binary, options:{ cwd, env, shell:false, windowsHide:true, timeout:4000,
    maxBuffer:16 * 1024, killSignal:'SIGKILL', encoding:'utf8' } };
}

function unavailable() {
  return new Error('The Windows update handoff is unavailable.');
}

// The launch guard and the user's explicit discard run synchronously before
// the single-instance lock. No async launch can race that decision.
function sync(app, request) {
  const { binary, options } = invocation(app);
  const result = spawnSync(binary, COMMAND, { ...options, input:JSON.stringify(request) });
  if (result.error || result.status !== 0 || result.stderr) throw unavailable();
  return JSON.parse(result.stdout);
}

// Preserve write ordering through shutdown and updater failure callbacks.
// Await process close before returning control to quitAndInstall.
let pending = Promise.resolve();
function write(app, request) {
  const { binary, options } = invocation(app);
  const call = () => new Promise((resolve, reject) => {
    let inputFailed = false;
    const child = execFile(binary, COMMAND, options, (error, stdout, stderr) => {
      if (inputFailed || error || stderr) return reject(unavailable());
      try { resolve(JSON.parse(stdout)); } catch { reject(unavailable()); }
    });
    // An input error must not let the next queued operation overlap a
    // possibly still-running writer. Settle only on execFile completion.
    if (!child.stdin) { inputFailed = true; return; }
    child.stdin.on('error', () => { inputFailed = true; });
    child.stdin.end(JSON.stringify(request));
  });
  const current = pending.then(call);
  pending = current.catch(() => {});
  return current;
}

// A single queue also orders event and explicit update-check writes. No
// timestamp request can select an installation phase, path, or launch clock.
async function updateCheckTime(app, lastCheckAt) {
  const save = lastCheckAt !== undefined;
  if (save && (!Number.isSafeInteger(lastCheckAt) || lastCheckAt < 0)) throw unavailable();
  const state = await write(app, save ? { op:'saveCheck', lastCheckAt } : { op:'readCheck' });
  if (!Number.isSafeInteger(state?.lastCheckAt) || state.lastCheckAt < 0 || Object.keys(state).length !== 1
    || (save && state.lastCheckAt !== lastCheckAt)) throw unavailable();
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

function updateInstallTiming(marker, nowMs = Date.now()) {
  const source = marker && typeof marker === 'object' ? marker : {};
  const events = normalizeEvents(source.events, source.startedAt, source.phase);
  const ordered = ['preparing', 'stopping', 'closing', 'installing', 'starting', 'complete'];
  const timestamps = ordered
    .map(phase => ({ phase, ms: Date.parse(events[phase] || '') }))
    .filter(entry => Number.isFinite(entry.ms));
  const durations = {};
  for (let index = 0; index < timestamps.length; index += 1) {
    const current = timestamps[index];
    const next = timestamps[index + 1];
    const end = next?.ms ?? (source.phase === 'complete' ? current.ms : Number(nowMs));
    if (Number.isFinite(end) && end >= current.ms) durations[`${current.phase}Ms`] = end - current.ms;
  }
  const started = Date.parse(source.startedAt || events.preparing || '');
  const completed = Date.parse(events.complete || '');
  const end = Number.isFinite(completed) ? completed : Number(nowMs);
  return {
    totalMs: Number.isFinite(started) && Number.isFinite(end) && end >= started ? end - started : 0,
    ...durations
  };
}

function normalizeEvents(value, startedAt, phase) {
  const source = value && typeof value === 'object' ? value : {};
  const events = {};
  for (const candidate of ['preparing', 'stopping', 'closing', 'installing', 'starting', 'complete', 'failed']) {
    const timestamp = cleanTimestamp(source[candidate]);
    if (timestamp) events[candidate] = timestamp;
  }
  if (!events.preparing && startedAt) events.preparing = startedAt;
  if (!events[phase] && startedAt) events[phase] = startedAt;
  return events;
}

function cleanTimestamp(value) {
  const text = String(value || '').trim();
  return Number.isFinite(Date.parse(text)) ? new Date(text).toISOString() : '';
}

export {
  clearUpdateInstallMarker, clearUpdateInstallMarkerSync, createUpdateInstallMarker, markUpdateInstallPhase, readUpdateInstallMarker, updateCheckTime, updateInstallLaunchGuard, updateInstallMarkerPath, updateInstallTiming
};

import { randomUUID } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const MARKER_FILE = 'controller-runtime.json';
const WINDOWS_VIEW_RENAME_DELAYS_MS = [20, 40, 80, 160];
const INITIAL_VIEWS = new Set([
  'configured', 'update', 'normal-loading', 'normal-load-failed', 'normal-response-invalid',
  'normal-dom-unverified', 'normal-window-unavailable', 'normal-ready'
]);
let activeInitialView = null;
let initialViewEpoch = 0;

function controllerRuntimeMarkerPath() {
  const stateDir = process.env.REL_AI_MCP_STATE_DIR || path.join(os.homedir(), '.rel-ai-mcp');
  return path.join(path.resolve(stateDir), MARKER_FILE);
}

async function writeControllerRuntimeMarker(app, { initialViewDiagnostics = false } = {}) {
  activeInitialView = null;
  const epoch = ++initialViewEpoch;
  const markerPath = controllerRuntimeMarkerPath();
  const marker = {
    schemaVersion: 1,
    pid: process.pid,
    version: String(app.getVersion() || ''),
    packaged: app.isPackaged === true,
    execPath: process.execPath,
    resourcesPath: process.resourcesPath || '',
    appPath: app.getAppPath(),
    cwd: process.cwd(),
    startedAt: new Date().toISOString()
  };
  await fs.promises.mkdir(path.dirname(markerPath), { recursive: true, mode: 0o700 });
  const temporary = `${markerPath}.${process.pid}.tmp`;
  try {
    await fs.promises.writeFile(temporary, `${JSON.stringify(marker, null, 2)}\n`, { mode: 0o600 });
    await fs.promises.rename(temporary, markerPath);
  } catch (error) {
    await fs.promises.rm(temporary, { force: true }).catch(() => {});
    throw error;
  }
  // The temporary name no longer exists after rename. Startup can use the
  // committed marker without waiting on another filesystem operation.
  const portableWitness = typeof initialViewDiagnostics === 'function' ? initialViewDiagnostics : null;
  if ((initialViewDiagnostics === true || portableWitness) && marker.packaged && epoch === initialViewEpoch) {
    activeInitialView = { markerPath, marker: Object.freeze(marker), revision: 0, portableWitness };
  }
  return marker;
}

// Installed and measured Portable split diagnostics. Prepare the payload
// independently of startup/shutdown and commit only while this exact owner
// and its most recent observation are still current.
async function recordControllerInitialView(launch, phase, hwnd = '') {
  const owner = activeInitialView;
  if (!owner || owner.marker !== launch) return false;
  if (!INITIAL_VIEWS.has(phase) || (phase === 'normal-ready'
    ? typeof hwnd !== 'string' || !/^[1-9][0-9]{0,18}$/.test(hwnd)
    : hwnd !== '')) throw new TypeError('Invalid initial desktop view.');
  const revision = ++owner.revision;
  const currentPortableMain = owner.portableWitness ? await owner.portableWitness() : null;
  if (owner.portableWitness && typeof currentPortableMain !== 'function') return false;
  const isCurrent = () => activeInitialView === owner && owner.revision === revision
    && (!currentPortableMain || currentPortableMain() === true);
  if (!isCurrent()) return false;
  const temporary = `${owner.markerPath}.${process.pid}.${randomUUID()}.view.tmp`;
  const payload = {
    ...launch,
    initialView: phase === 'normal-ready' ? { phase, hwnd } : { phase }
  };
  const file = await fs.promises.open(temporary, 'wx', 0o600);
  try {
    try {
      await file.writeFile(`${JSON.stringify(payload, null, 2)}\n`);
    } finally {
      await file.close();
    }
    for (let attempt = 0; ; attempt++) {
      if (!isCurrent() || !await currentMarkerMatches(owner.markerPath, launch) || !isCurrent()) return false;
      try {
        // No await between the owner recheck and the atomic rename: normal
        // removal can retire the owner immediately without waiting for telemetry.
        fs.renameSync(temporary, owner.markerPath);
        return true;
      } catch (error) {
        const delay = WINDOWS_VIEW_RENAME_DELAYS_MS[attempt];
        if (process.platform !== 'win32' || delay === undefined || !['EPERM', 'EBUSY'].includes(error?.code)) {
          throw error;
        }
        // MoveFileExW cannot replace a destination while another process has
        // it open, even if the reader allowed shared delete. Retry only this
        // receipt's replace; both owner and on-disk identity are checked again.
        await sleep(delay);
      }
    }
  } finally {
    await fs.promises.rm(temporary, { force: true }).catch(() => {});
  }
}

async function currentMarkerMatches(markerPath, launch) {
  const file = await fs.promises.open(markerPath, 'r');
  try {
    const { size } = await file.stat();
    if (!(size > 0 && size <= 4096)) return false;
    const bytes = Buffer.alloc(size + 1);
    const { bytesRead } = await file.read(bytes, 0, bytes.length, 0);
    if (bytesRead !== size) return false;
    const marker = JSON.parse(bytes.toString('utf8', 0, bytesRead));
    return marker?.pid === launch.pid && marker.startedAt === launch.startedAt
      && marker.execPath === launch.execPath && marker.appPath === launch.appPath;
  } finally {
    await file.close();
  }
}

async function removeControllerRuntimeMarker() {
  activeInitialView = null;
  const markerPath = controllerRuntimeMarkerPath();
  try {
    const marker = JSON.parse(await fs.promises.readFile(markerPath, 'utf8'));
    if (Number(marker.pid || 0) !== process.pid) return false;
    await fs.promises.rm(markerPath, { force: true });
    return true;
  } catch {
    return false;
  }
}

export { recordControllerInitialView, removeControllerRuntimeMarker, writeControllerRuntimeMarker };

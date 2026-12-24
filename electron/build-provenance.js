import { spawnSync } from 'node:child_process';
import path from 'node:path';

const unavailable = Object.freeze({ state: 'unavailable' });
// Only macOS and plain Node source tests retain the JS receipt reader.
// Installed Windows and Linux packages omit that module entirely.
const nativeDesktop = (process.platform === 'win32' || process.platform === 'linux')
  && (process.versions.electron !== undefined || Object.hasOwn(process, 'resourcesPath'));
const legacy = nativeDesktop ? null : await import('./legacy-build-provenance-reader.js');

function readBuildStatus({ app, resourcesPath = process.resourcesPath } = {}) {
  if (app?.isPackaged !== true) return Object.freeze({ state: 'development' });
  if (nativeDesktop) return nativeBuildStatus(app);
  return legacy.readLegacyBuildStatus({ app, resourcesPath });
}

function nativeBuildStatus(app) {
  try {
    // This is the single startup read, not a polling path. Pass no path,
    // profile or payload; only the installed executable selects its receipt.
    const cwd = process.resourcesPath;
    if (!path.isAbsolute(cwd)) return unavailable;
    const windows = process.platform === 'win32';
    const backend = path.join(cwd, 'bin/relai-native/desktop-backend', windows ? 'relai-mcp.exe' : 'relai-mcp');
    const env = windows && process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {};
    const command = windows ? ['--desktop-build-status'] : ['--desktop-window-session', 'build-status'];
    const result = spawnSync(backend, command, {
      cwd, env, shell:false, windowsHide:true, timeout:4000, maxBuffer:4096,
      killSignal:'SIGKILL', encoding:'utf8', stdio:['ignore', 'pipe', 'pipe']
    });
    if (result.error || result.status !== 0 || result.stderr) return unavailable;
    const status = JSON.parse(result.stdout);
    if (status?.state !== 'recorded' || Object.keys(status).length !== 7
      || status.version !== app.getVersion().trim() || typeof status.sourceDirty !== 'boolean'
      || typeof status.builtAt !== 'string' || !Number.isFinite(Date.parse(status.builtAt))
      || typeof status.sourceRevision !== 'string' || !/^[a-f0-9]{40,64}$/.test(status.sourceRevision)
      || typeof status.sourceFingerprint !== 'string' || !/^[a-f0-9]{64}$/.test(status.sourceFingerprint)
      || status.buildId !== status.sourceFingerprint.slice(0, 12)) return unavailable;
    return Object.freeze(status);
  } catch {
    return unavailable;
  }
}

export { readBuildStatus };

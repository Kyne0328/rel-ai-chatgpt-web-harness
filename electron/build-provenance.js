import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { importResourceModule } from './resource-path.js';

const unavailable = Object.freeze({ state: 'unavailable' });
// Only the non-Windows shells and plain Node source tests read the old
// resource format. An Electron Windows build never loads that reader.
const windowsDesktop = process.platform === 'win32'
  && (process.versions.electron !== undefined || Object.hasOwn(process, 'resourcesPath'));
const legacy = windowsDesktop ? null : await importResourceModule('src/buildProvenance.js');

function readBuildStatus({ app, resourcesPath = process.resourcesPath } = {}) {
  if (app?.isPackaged !== true) return Object.freeze({ state: 'development' });
  if (windowsDesktop) return windowsBuildStatus(app);
  const provenance = readPackagedProvenance(resourcesPath);
  if (!provenance || String(app?.getVersion?.() || '').trim() !== provenance.version) return unavailable;

  return Object.freeze({
    state: 'recorded',
    version: provenance.version,
    buildId: legacy.buildIdFromFingerprint(provenance.sourceFingerprint),
    builtAt: provenance.builtAt,
    sourceRevision: provenance.sourceRevision,
    sourceFingerprint: provenance.sourceFingerprint,
    sourceDirty: provenance.dirty
  });
}

function windowsBuildStatus(app) {
  try {
    // This is the single startup read, not a polling path. Pass no path,
    // profile or payload; only the installed executable selects its receipt.
    const cwd = process.resourcesPath;
    if (!path.isAbsolute(cwd)) return unavailable;
    const backend = path.join(cwd, 'bin/relai-native/desktop-backend/relai-mcp.exe');
    const env = process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {};
    const result = spawnSync(backend, ['--desktop-build-status'], {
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

function readPackagedProvenance(resourcesPath) {
  try {
    const file = path.join(String(resourcesPath || ''), 'build-provenance.json');
    return legacy.normalizeBuildProvenance(JSON.parse(fs.readFileSync(file, 'utf8')));
  } catch {
    return null;
  }
}

export { readBuildStatus };

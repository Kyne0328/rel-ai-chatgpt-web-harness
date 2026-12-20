// Desktop profile state remains in JavaScript only in development and
// non-Windows Electron packages. The ordinary Windows ASAR omits this module.
import * as fs from 'node:fs';
import * as path from 'node:path';
import { fileURLToPath } from 'node:url';
import { importResourceModule } from './resource-path.js';

function createLegacyLifecycleState({ app, readStateFile, writeStateFile, connectorRevision, cleanText, cleanVersion }) {
  const statePath = path.join(safeUserDataPath(app), 'desktop-lifecycle.json');
  const revision = cleanText(connectorRevision === undefined
    ? readConnectorRevision(app, cleanVersion, cleanText)
    : connectorRevision, 240);
  return {
    connectorRevision: revision,
    startupDecision: (previous, currentVersion) => startupDecision(previous, currentVersion, revision, cleanText),
    async read() {
      const read = readStateFile ?? (await importResourceModule('src/durableState.ts')).readJsonFileAsync;
      return read(statePath, { backup: true, fallback: {} });
    },
    async write(value) {
      const write = writeStateFile ?? (await importResourceModule('src/durableState.ts')).writeJsonAtomicAsync;
      await write(statePath, value, { mode: 0o600, backup: true });
    }
  };
}

function startupDecision(previous, currentVersion, currentConnectorRevision, cleanText) {
  const previousConnectorRevision = cleanText(previous.connectorRevision, 240);
  const previousPendingConnectorRevision = cleanText(previous.pendingConnectorRefreshRevision, 240);
  const hasDurableConnectorRefreshState = Object.hasOwn(previous, 'pendingConnectorRefreshRevision');
  const updated = Boolean(previous.version && previous.version !== currentVersion);
  const connectorChanged = Boolean(previous.version && currentConnectorRevision && (
    previousConnectorRevision
      ? previousConnectorRevision !== currentConnectorRevision
      : updated
  ));
  const migrateUntrackedConnectorRefresh = Boolean(previous.version && currentConnectorRevision && !hasDurableConnectorRefreshState);
  const pendingConnectorRefreshRevision = connectorChanged || migrateUntrackedConnectorRefresh
    ? currentConnectorRevision
    : previousPendingConnectorRevision === currentConnectorRevision
      ? currentConnectorRevision
      : '';
  return {
    firstLaunch: !previous.version,
    updated,
    recoveredAfterUncleanShutdown: previous.running === true && !updated,
    pendingConnectorRefreshRevision
  };
}

function readConnectorRevision(app, cleanVersion, cleanText) {
  const currentVersion = cleanVersion(app?.getVersion?.());
  const moduleRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const candidates = [];
  if (app?.isPackaged && typeof process.resourcesPath === 'string' && process.resourcesPath) {
    candidates.push(path.join(process.resourcesPath, 'release-manifest.json'));
  }
  candidates.push(path.join(moduleRoot, 'release-manifest.json'));
  for (const manifestPath of candidates) {
    try {
      const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
      if (cleanVersion(manifest.applicationVersion) !== currentVersion) continue;
      const manifestHash = cleanText(manifest.manifestHash, 80);
      if (!manifestHash) continue;
      return [
        cleanText(manifest.protocolVersion, 40),
        Number(manifest.toolSurfaceVersion || 0),
        Number(manifest.toolCount || 0),
        manifestHash,
        Number(manifest.schemaVersion || 0)
      ].join(':');
    } catch {}
  }
  return '';
}

function safeUserDataPath(app) {
  try { return app.getPath('userData'); } catch { return process.cwd(); }
}

export { createLegacyLifecycleState };

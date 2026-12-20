import fs from 'node:fs';
import path from 'node:path';
import { importResourceModule } from './resource-path.js';

const { buildIdFromFingerprint, normalizeBuildProvenance } = await importResourceModule('src/buildProvenance.js');
const unavailable = Object.freeze({ state: 'unavailable' });

function readLegacyBuildStatus({ app, resourcesPath }) {
  const provenance = readPackagedProvenance(resourcesPath);
  if (!provenance || String(app?.getVersion?.() || '').trim() !== provenance.version) return unavailable;

  return Object.freeze({
    state: 'recorded',
    version: provenance.version,
    buildId: buildIdFromFingerprint(provenance.sourceFingerprint),
    builtAt: provenance.builtAt,
    sourceRevision: provenance.sourceRevision,
    sourceFingerprint: provenance.sourceFingerprint,
    sourceDirty: provenance.dirty
  });
}

function readPackagedProvenance(resourcesPath) {
  try {
    const file = path.join(String(resourcesPath || ''), 'build-provenance.json');
    return normalizeBuildProvenance(JSON.parse(fs.readFileSync(file, 'utf8')));
  } catch {
    return null;
  }
}

export { readLegacyBuildStatus };

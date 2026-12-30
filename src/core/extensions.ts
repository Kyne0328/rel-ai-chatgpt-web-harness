import * as fs from 'node:fs';
import * as path from 'node:path';
import { getConfigPath, normalizeConfig, readConfig, writeConfig } from '../config.js';
import { fileSignature, runScanAsync, scanFile } from '../skillScan.js';
import {
  configuredExtensionSources,
  extensionDashboard,
  extensionProgress,
  extensionSourceId,
  installExtension,
  installedExtensionInventory,
  listInstalledExtensions,
  removeExtension,
  validateExtensionSource
} from '../extensions/registry.js';

export async function getExtensionsDashboard(refresh = false): Promise<Record<string, unknown>> {
  return await extensionDashboard(readConfig(), { refresh }) as Record<string, unknown>;
}

// A normal readConfig may migrate or restore an older on-disk profile. This
// observation only accepts the current, stable file, with no backup fallback.
export async function getInstalledExtensionsDashboard(): Promise<Record<string, unknown>> {
  const checkLocal = (folder: string) => {
    if (!path.isAbsolute(folder) || /^[\\/]{2}/.test(folder)) throw new Error('Unavailable.');
    let current = path.parse(folder).root;
    for (const part of path.relative(current, folder).split(path.sep)) {
      current = path.join(current, part);
      const dir = fs.lstatSync(current);
      if (!dir.isDirectory() || dir.isSymbolicLink()) throw new Error('Unavailable.');
    }
  };
  const file = getConfigPath();
  checkLocal(path.dirname(file));
  const before = fs.lstatSync(file);
  if (before.nlink !== 1) throw new Error('Unavailable.');
  const bytes = await runScanAsync(scanFile(file, before, 1024 * 1024));
  const saved = JSON.parse(bytes.toString('utf8'));
  if (saved?.version !== 7 || (saved.stateDir != null && typeof saved.stateDir !== 'string')) throw new Error('Unavailable.');
  const config = normalizeConfig(saved);
  if (config.stateDir.trim() !== config.stateDir) throw new Error('Unavailable.');
  checkLocal(config.stateDir);
  const installed = installedExtensionInventory(config);
  checkLocal(config.stateDir);
  checkLocal(path.dirname(file));
  if (fileSignature(before) !== fileSignature(fs.lstatSync(file))) throw new Error('Unavailable.');
  return { ok: true, installed };
}

export function getExtensionsInstallProgress(): Record<string, unknown> {
  return { ok: true, installs: extensionProgress() };
}

export async function installDashboardExtension(id: string, sourceId = '', reviewFingerprint = ''): Promise<Record<string, unknown>> {
  if (!sourceId || !/^[a-f0-9]{64}$/.test(reviewFingerprint)) {
    throw new Error('The reviewed extension details are missing. Refresh the catalog and review the extension before installing.');
  }
  return await installExtension(readConfig(), id, { sourceId, expectedReviewFingerprint: reviewFingerprint }) as Record<string, unknown>;
}

export function removeDashboardExtension(id: string): Record<string, unknown> {
  return removeExtension(readConfig(), id) as Record<string, unknown>;
}

let sourceAdditionQueue: Promise<unknown> = Promise.resolve();

export function addDashboardExtensionSource(input: string): Promise<Record<string, unknown>> {
  const operation = sourceAdditionQueue.then(async () => {
    const current = readConfig();
    if ((current.extensions?.sources?.length || 0) >= 20) {
      throw new Error('A maximum of 20 extension sources can be configured. Remove one before adding another.');
    }
    const source = await validateExtensionSource(current, input);
    // Validation performs network I/O. Preserve unrelated settings saved while
    // it was in flight, and serialize source additions so conflicts see the last save.
    const next = structuredClone(readConfig());
    next.extensions = next.extensions || { sources: [] };
    next.extensions.sources = Array.isArray(next.extensions.sources) ? next.extensions.sources : [];
    if (next.extensions.sources.some((item: { catalogUrl?: string }) => item.catalogUrl === source.catalogUrl)) {
      throw new Error('This extension source is already added.');
    }
    if (next.extensions.sources.length >= 20) {
      throw new Error('A maximum of 20 extension sources can be configured. Remove one before adding another.');
    }
    next.extensions.sources.push({ repositoryUrl: source.repositoryUrl, catalogUrl: source.catalogUrl });
    writeConfig(next);
    return { ok: true, source };
  });
  sourceAdditionQueue = operation.catch(() => {});
  return operation;
}

export function removeDashboardExtensionSource(sourceId: string): Record<string, unknown> {
  type SourceRecord = { id: string; catalogUrl: string };
  type InstalledRecord = { id: string; sourceId?: string; sourceCatalogUrl?: string };
  type ConfiguredRecord = { catalogUrl?: string };

  const id = String(sourceId || '').trim();
  if (!id || id === 'official') throw new Error('The official Rel.AI extension source cannot be removed.');
  const current = readConfig();
  const sources = configuredExtensionSources(current) as SourceRecord[];
  const source = sources.find(item => item.id === id);
  if (!source) throw new Error('Extension source is not configured.');
  const installed = (listInstalledExtensions(current) as InstalledRecord[]).filter(extension => (
    extension.sourceId === id || extension.sourceCatalogUrl === source.catalogUrl
  ));
  const next = structuredClone(current);
  next.extensions = next.extensions || { sources: [] };
  next.extensions.sources = (Array.isArray(next.extensions.sources) ? next.extensions.sources : [])
    .filter((item: ConfiguredRecord) => extensionSourceId(String(item?.catalogUrl || '')) !== id);
  writeConfig(next);
  return {
    ok: true,
    removed: true,
    sourceId: id,
    installedExtensions: installed.map(extension => extension.id)
  };
}

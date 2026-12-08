import path from 'node:path';

import { collectOptionsFromWorkspace, collectTextFiles, resolveSafePath } from './safety.js';

const SOURCE_PREFIX = /^source:(\d+)(?:\/(.*))?$/;

function workspaceSourceEntries(workspace = {}) {
  const raw = [workspace.path, ...(Array.isArray(workspace.sourcePaths) ? workspace.sourcePaths : [])]
    .map(value => String(value || '').trim())
    .filter(Boolean);
  const seen = new Set();
  const entries = [];
  for (const root of raw) {
    const key = sourceRootKey(root);
    if (seen.has(key)) continue;
    seen.add(key);
    const number = entries.length + 1;
    entries.push({
      number,
      root,
      primary: number === 1,
      prefix: number === 1 ? '' : `source:${number}`
    });
  }
  return entries;
}

function sourceRootKey(root) {
  const resolved = path.resolve(String(root || ''));
  return process.platform === 'win32' ? resolved.toLowerCase() : resolved;
}

function sourceWorkspace(workspace, source) {
  return {
    ...workspace,
    path: source.root,
    sourcePaths: [source.root]
  };
}

function parseWorkspaceSourcePath(workspace, value) {
  const raw = String(value ?? '').trim().replaceAll('\\', '/').replace(/^\.\//, '');
  const entries = workspaceSourceEntries(workspace);
  if (!entries.length) throw new Error('Workspace has no configured source folder.');
  const matched = raw.match(SOURCE_PREFIX);
  if (!matched) return { source: entries[0], relativePath: raw };
  const sourceNumber = Number(matched[1]);
  const source = entries[sourceNumber - 1];
  if (!source) throw new Error(`Unknown workspace source folder ${sourceNumber}.`);
  return { source, relativePath: matched[2] || '.' };
}

function qualifyWorkspaceSourcePath(source, relativePath) {
  const clean = String(relativePath || '').replaceAll('\\', '/').replace(/^\.\//, '');
  if (!clean || clean === '.') return source.primary ? '.' : source.prefix;
  return source.primary ? clean : `${source.prefix}/${clean}`;
}

function resolveWorkspaceSourcePath(workspace, value, options = {}) {
  const parsed = parseWorkspaceSourcePath(workspace, value);
  const safe = resolveSafePath(parsed.source.root, parsed.relativePath, options);
  return {
    ...safe,
    relativePath: qualifyWorkspaceSourcePath(parsed.source, safe.relativePath),
    sourceRelativePath: safe.relativePath,
    sourceRoot: parsed.source.root,
    sourceNumber: parsed.source.number,
    primarySource: parsed.source.primary
  };
}

// Resolve filesystem authority only from the existing workspace resolver
// and an identically ordered, owner-configured secondary source. The wire
// prefix supplies a display label; it never supplies a root or grants access.
function matchConfiguredReadSource(workspace, config, safe, requestedLabel) {
  if (typeof requestedLabel !== 'string') return null;
  const label = /^source:([1-9][0-9]{0,3})\/(.+)$/.exec(requestedLabel);
  const number = Number(label?.[1]);
  if (!label || number < 2 || number > 1000 || safe?.primarySource !== false
    || safe.sourceNumber !== number || safe.relativePath !== requestedLabel
    || safe.sourceRelativePath !== label[2] || typeof safe.sourceRoot !== 'string') return null;

  // Work-derived or override settings cannot turn a request-local source
  // into a configured one. The transport already checks the workspace grant.
  const configured = Object.hasOwn(config?.workspaces ?? {}, workspace.alias)
    ? config.workspaces[workspace.alias] : null;
  if (!configured) return null;
  const current = workspaceSourceEntries(workspace), saved = workspaceSourceEntries(configured);
  if (current.length !== saved.length || current.some((source, index) =>
    sourceRootKey(source.root) !== sourceRootKey(saved[index].root))) return null;
  const root = saved[number - 1]?.root;
  if (!root || !path.isAbsolute(root) || sourceRootKey(root) !== sourceRootKey(safe.sourceRoot)) return null;
  return { root, number, relative: label[2] };
}

function collectWorkspaceTextFiles(workspace, overrides = {}) {
  const entries = workspaceSourceEntries(workspace);
  const maxEntries = Number.isFinite(overrides.maxEntries) ? Math.max(0, Number(overrides.maxEntries)) : Infinity;
  const files = [];
  const skipped = [];
  let truncated = false;
  for (const source of entries) {
    const remaining = Number.isFinite(maxEntries) ? Math.max(0, maxEntries - files.length) : Infinity;
    if (remaining <= 0) {
      truncated = true;
      break;
    }
    const tree = collectTextFiles(source.root, collectOptionsFromWorkspace(workspace, { ...overrides, maxEntries: remaining }));
    files.push(...tree.files.map(relativePath => qualifyWorkspaceSourcePath(source, relativePath)));
    skipped.push(...tree.skipped.map(item => ({
      ...item,
      path: qualifyWorkspaceSourcePath(source, item.path)
    })));
    if (tree.truncated) truncated = true;
  }
  return { files, skipped, truncated };
}

export {
  collectWorkspaceTextFiles,
  matchConfiguredReadSource,
  parseWorkspaceSourcePath,
  qualifyWorkspaceSourcePath,
  resolveWorkspaceSourcePath,
  sourceWorkspace,
  workspaceSourceEntries
};

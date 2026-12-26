// Projectless machine actions share a private working directory, not a registered
// repository. This opt-in never grants Git/validation or arbitrary file-tree access.
import fs from 'node:fs';
import path from 'node:path';

const GENERAL_MACHINE_ALIAS = '@machine';
const GENERAL_DIR = 'general-work';

export function machineWorkDirectory(config, workId = '') {
  const stateDir = path.resolve(String(config?.stateDir || ''));
  if (!path.isAbsolute(stateDir)) throw new Error('General machine state directory is unavailable.');
  const id = String(workId || '').trim();
  if (id && !/^[a-zA-Z0-9_-]{1,160}$/.test(id)) {
    throw Object.assign(new Error('Invalid general-work task identity.'), { code: 'MACHINE_SCOPE_INVALID_TASK' });
  }
  return path.join(stateDir, GENERAL_DIR, id || 'adhoc');
}

export function ensureGeneralMachineDirectory(config, workId = '') {
  const root = machineWorkDirectory(config, workId);
  const parent = path.dirname(root);
  fs.mkdirSync(parent, { recursive: true, mode: 0o700 });
  // Never follow a symlink or junction in the general-work subtree.
  const assertOwn = selected => {
    const state = fs.lstatSync(selected);
    if (!state.isDirectory() || state.isSymbolicLink()) {
      throw Object.assign(new Error('General machine directory is not a real directory.'), { code: 'MACHINE_SCOPE_UNAVAILABLE' });
    }
  };
  assertOwn(parent);
  fs.mkdirSync(root, { recursive: true, mode: 0o700 });
  assertOwn(root);
  return root;
}

export function resolveGeneralMachineScope(config, args = {}, operationName = '') {
  if (String(args.workspace || '').trim() || String(args.root || '').trim()) return null;
  if (config?.machineAccess?.enabled !== true) return null;
  if (!new Set(['exec', 'process.start', 'ui', 'browser', 'desktop', 'computer']).has(operationName)) return null;

  const root = ensureGeneralMachineDirectory(config, args.work_id);
  return {
    alias: GENERAL_MACHINE_ALIAS,
    path: root,
    sourcePaths: [root],
    generalMachine: true,
    directFilesystem: true
  };
}

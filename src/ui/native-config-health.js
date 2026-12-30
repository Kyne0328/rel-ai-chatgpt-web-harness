// No path, command, ID, or generic invoke supplied by the WebView.
const STATES = new Set(['healthy', 'attention', 'unavailable', 'unsupported']);

/** @typedef {{state:'healthy'|'attention'|'unavailable'|'unsupported', workspaceCount:number|null}} ConfigHealth */
/** @param {ConfigHealth} result */
function readHealth(result) {
  if (!STATES.has(result?.state) || !(result.workspaceCount === null
      || (Number.isSafeInteger(result.workspaceCount) && result.workspaceCount >= 0))) {
    throw new Error('Invalid native configuration response.');
  }
  return { state: result.state, workspaceCount: result.workspaceCount };
}

const FILE_ACCESS_STATES = new Set(['on', 'off', 'missing', 'unavailable', 'unsupported']);
const PROJECT_STATES = new Set(['ready', 'missing', 'unavailable', 'unsupported']);

/** @typedef {{state:'ready'|'missing'|'unavailable'|'unsupported', names:string[], omittedCount:number, fileAccess:{state:string}, health:ConfigHealth}} ProjectSummary */
/** @param {{readProjectsSummary():Promise<ProjectSummary>}|undefined} bridge @returns {Promise<ProjectSummary>} */
export async function readNativeProjectsSummary(bridge) {
  if (typeof bridge?.readProjectsSummary !== 'function') throw new Error('Native project list unavailable.');
  const result = await bridge.readProjectsSummary();
  if (!PROJECT_STATES.has(result?.state) || !FILE_ACCESS_STATES.has(result?.fileAccess?.state)
      || !Array.isArray(result.names) || result.names.length > 64
      || result.names.some(name => typeof name !== 'string' || !name.length || name.length > 80 || /[^A-Za-z0-9._-]/.test(name))
      || new Set(result.names).size !== result.names.length
      || !Number.isSafeInteger(result.omittedCount) || result.omittedCount < 0
      || (result.state !== 'ready' && (result.names.length || result.omittedCount))) {
    throw new Error('Invalid native project list.');
  }
  return { state: result.state, health: readHealth(result.health), names: result.names.slice(), omittedCount: result.omittedCount, fileAccess: { state: result.fileAccess.state } };
}

const PROJECT_FOLDER_STATES = new Set(['opened', 'notFound', 'unavailable', 'unsupported']);
const PROJECT_ALIAS = /^[A-Za-z0-9._-]{1,80}$/;

/**
 * Open only a configured project selected by alias. Keep the Tauri command
 * boundary in this adapter so dashboard components do not reach a privileged
 * transport directly or fall back to an HTTP request after a native failure.
 * @param {{openProjectFolder(alias:string):Promise<{state:string}>}|undefined} bridge
 * @param {string} alias
 * @returns {Promise<{state:'opened'|'notFound'|'unavailable'|'unsupported'}>}
 */
export async function openNativeProjectFolder(bridge, alias) {
  if (typeof alias !== 'string' || typeof bridge?.openProjectFolder !== 'function'
      || !PROJECT_ALIAS.test(alias) || alias === '.' || alias === '..') {
    throw new Error('Native project folder action unavailable.');
  }
  const result = await bridge.openProjectFolder(alias);
  if (!PROJECT_FOLDER_STATES.has(result?.state)) throw new Error('Invalid native project folder response.');
  return { state: result.state };
}

const NATIVE_FOLDER_ACTIONS = new Set(['keep', 'replacePrimary', 'addSource', 'only']);
const NATIVE_SAVE_STATES = new Set(['saved', 'cancelled', 'busy', 'conflict', 'invalid', 'unconfirmed', 'unavailable']);

export function validAlias(value) {
  return typeof value === 'string' && PROJECT_ALIAS.test(value) && value !== '.' && value !== '..'
    && value !== 'prototype' && !Object.hasOwn(Object.prototype, value);
}

/**
 * The OS chooser, not the renderer, selects a folder. Never forward
 * additional properties, paths, cookies or a generic service request.
 * @param {{changeProject?:(request:object)=>Promise<{state:string}>}|undefined} bridge
 * @param {{action:string,alias:string,original?:string,folders?:string}} request
 * @returns {Promise<{state:string}>}
 */
export async function changeNativeProject(bridge, request) {
  if (typeof bridge?.changeProject !== 'function') return { state: 'unavailable' };
  if (!validAlias(request?.alias)) return { state: 'invalid' };
  const { action, alias, original, folders } = request;
  const edit = action === 'edit';
  if (edit ? (!validAlias(original) || !NATIVE_FOLDER_ACTIONS.has(folders) || (folders === 'keep' && original === alias))
    : action !== 'create') return { state: 'invalid' };
  const allowed = edit ? ['action', 'alias', 'original', 'folders'] : ['action', 'alias'];
  if (Object.keys(request).some(key => !allowed.includes(key))) return { state: 'invalid' };
  const result = await bridge.changeProject(edit ? { action, alias, original, folders } : { action, alias });
  if (!NATIVE_SAVE_STATES.has(result?.state)) return { state: 'unconfirmed' };
  return { state: result.state };
}

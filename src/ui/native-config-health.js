// No path, command, ID, or generic invoke supplied by the WebView.
const STATES = new Set(['healthy', 'attention', 'unavailable', 'unsupported']);

/** @typedef {{state:'healthy'|'attention'|'unavailable'|'unsupported', workspaceCount:number|null}} ConfigHealth */
/** @param {{readConfigHealth():Promise<ConfigHealth>}|undefined} bridge @returns {Promise<ConfigHealth>} */
export async function readNativeConfigHealth(bridge) {
  if (typeof bridge?.readConfigHealth !== 'function') throw new Error('Native configuration check unavailable.');
  const result = await bridge.readConfigHealth();
  if (!STATES.has(result?.state) || !(result.workspaceCount === null
      || (Number.isSafeInteger(result.workspaceCount) && result.workspaceCount >= 0))) {
    throw new Error('Invalid native configuration response.');
  }
  return { state: result.state, workspaceCount: result.workspaceCount };
}

const FILE_ACCESS_STATES = new Set(['on', 'off', 'missing', 'unavailable', 'unsupported']);
const PROJECT_STATES = new Set(['ready', 'missing', 'unavailable', 'unsupported']);

/** @typedef {{state:'ready'|'missing'|'unavailable'|'unsupported', names:string[], omittedCount:number, fileAccess:{state:string}}} ProjectSummary */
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
  return { state: result.state, names: result.names.slice(), omittedCount: result.omittedCount, fileAccess: { state: result.fileAccess.state } };
}

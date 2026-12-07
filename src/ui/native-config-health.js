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

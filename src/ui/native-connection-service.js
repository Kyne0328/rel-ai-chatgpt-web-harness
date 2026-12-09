const STATES = new Set(['starting', 'running', 'stopped', 'unavailable', 'unsupported']);

/**
 * Read the native owner's redacted local service state. This is deliberately
 * not a dashboard request: the native Linux owner already verified the
 * authenticated service before it reports `running`.
 * @param {{readConnectionServiceStatus?:()=>Promise<{state:string}>}|undefined} bridge
 * @returns {Promise<{state:'starting'|'running'|'stopped'|'unavailable'|'unsupported'}>}
 */
export async function readNativeConnectionServiceStatus(bridge) {
  if (typeof bridge?.readConnectionServiceStatus !== 'function') return { state: 'unsupported' };
  const result = await bridge.readConnectionServiceStatus();
  if (!STATES.has(result?.state)) throw new Error('Invalid native connection service response.');
  return { state: result.state };
}

export function canStartNativeLocalService(status) {
  return status?.state === 'stopped';
}

export function canStopNativeLocalService(status) {
  return status?.state === 'running';
}

/**
 * Change only the already-owned local service after the UI has observed the
 * matching redacted state. The native boundary takes no arguments and returns
 * only the expected state; all other failure details stay outside the renderer.
 * @param {{startLocalService?:()=>Promise<{state:string}>,stopLocalService?:()=>Promise<{state:string}>}|undefined} bridge
 * @param {{state?:string}|undefined} status
 * @param {'start'|'stop'} action
 * @returns {Promise<{state:'running'|'stopped'}>}
 */
async function controlNativeLocalService(bridge, status, action) {
  const expected = action === 'start' ? 'running' : action === 'stop' ? 'stopped' : null;
  const allowed = action === 'start' ? canStartNativeLocalService(status)
    : action === 'stop' ? canStopNativeLocalService(status) : false;
  const method = action === 'start' ? 'startLocalService' : action === 'stop' ? 'stopLocalService' : null;
  if (!expected || !allowed || typeof bridge?.[method] !== 'function') {
    throw new Error('Native local service action is not available.');
  }
  let result;
  try {
    result = await bridge[method]();
  } catch {
    throw new Error('Native local service action failed.');
  }
  if (result?.state !== expected) throw new Error('Native local service action did not complete.');
  return { state: expected };
}

export function startNativeLocalService(bridge, status) {
  return controlNativeLocalService(bridge, status, 'start');
}

export function stopNativeLocalService(bridge, status) {
  return controlNativeLocalService(bridge, status, 'stop');
}

export function nativeConnectionServiceView(status) {
  switch (status?.state) {
    case 'starting':
      return { label: 'Starting', tone: 'working', detail: 'The native owner is starting the local connection service.' };
    case 'running':
      return { label: 'Running', tone: 'good', detail: 'The native owner verified the local connection service.' };
    case 'stopped':
      return { label: 'Stopped', tone: 'warn', detail: 'The local connection service is stopped.' };
    case 'unavailable':
      return { label: 'Unavailable', tone: 'bad', detail: 'The native owner could not provide local connection service status.' };
    default:
      return null;
  }
}

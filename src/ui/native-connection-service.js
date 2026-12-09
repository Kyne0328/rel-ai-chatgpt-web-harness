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

export function canInitializeNativeLocalService(status) {
  return status?.state === 'stopped';
}

/**
 * Start only the already-owned local service after the UI has observed the
 * stopped state. The native boundary takes no arguments and returns only a
 * redacted state; all other failure details stay outside the renderer.
 * @param {{initializeLocalService?:()=>Promise<{state:string}>}|undefined} bridge
 * @param {{state?:string}|undefined} status
 * @returns {Promise<{state:'running'}>}
 */
export async function initializeNativeLocalService(bridge, status) {
  if (!canInitializeNativeLocalService(status)
      || typeof bridge?.initializeLocalService !== 'function') {
    throw new Error('Native local service setup is not available.');
  }
  let result;
  try {
    result = await bridge.initializeLocalService();
  } catch {
    throw new Error('Native local service could not be started.');
  }
  if (result?.state !== 'running') throw new Error('Native local service did not start.');
  return { state: 'running' };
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

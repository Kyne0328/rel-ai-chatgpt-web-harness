/**
 * The native Projects view remains the default for configured and unsupported
 * hosts. A stopped native owner needs to show the first-run control on Overview.
 * An unavailable bridge must never block the dashboard or trigger web boot.
 */
export async function nativeDefaultLaunchRoute(bridge, timeoutMs = 1500) {
  if (typeof bridge?.readConnectionServiceStatus !== 'function') return '#workspaces';
  let timer;
  try {
    const status = await Promise.race([
      Promise.resolve().then(() => bridge.readConnectionServiceStatus()),
      new Promise(resolve => { timer = setTimeout(resolve, timeoutMs); })
    ]);
    return status?.state === 'stopped' ? '#home' : '#workspaces';
  } catch {
    return '#workspaces';
  } finally {
    clearTimeout(timer);
  }
}

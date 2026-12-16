// The browser registry holds the attributed page. Only Rust can issue
// this single close and certify its result. The page and its IDs stay here.
import { installedActionTransport } from './installedActionProtocol.ts';

export async function browserCloseTab(workspace, config, args, context, lease) {
  const registration = await import('../browser/closeTabOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = args.sessionId, tab = args.tabId;
  const guard = ok => {
    if (!ok) throw Object.assign(new Error('Browser tab close unavailable.'),
      {code:'NATIVE_BROWSER_CLOSE_TAB_UNAVAILABLE',retryable:false});
  };
  guard(role && !context.isolatedExecution && registration.browserCloseTab === browserCloseTab
    && context.authorizedWorkspaces?.includes(alias) && args.action === 'close_tab'
    && (!args.work_id || String(args.work_id).trim() === work) && typeof lease?.check === 'function'
    && typeof lease.checkSession === 'function' && typeof lease.close === 'function' && typeof lease.facts === 'function');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'close_tab',workspace:alias,work_id:work,clearRevision});
  function verify() {
    context.signal?.throwIfAborted();
    guard(context.principal === principal && installedActionTransport(principal) === role
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision
      && args.action === 'close_tab' && args.sessionId === session && args.tabId === tab
      && (!args.work_id || String(args.work_id).trim() === work));
    lease.checkSession();
  }
  verify();
  lease.check();
  const {invokeInstalledBrowserCloseTab} = await import('./installedRustActions.ts');
  let pending, closed = false, driverError, atRisk = false, confirmedFailure = false;
  const host = {
    async exchange(message, signal) {
      guard(!pending && message.ordinal === 0 && Object.keys(message).length === 1);
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        lease.check();
        atRisk = true;
        try {
          await lease.close();
          closed = true;
        } catch (error) { driverError = error instanceof Error ? error : new Error(String(error)); }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      if (closed) lease.facts();
      return {ordinal:0,closed};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(atRisk && Object.keys(body).length === 4 && body.workspace === alias && body.action === 'close_tab');
      if (driverError) {
        guard(!closed && body.ok === false && body.closeFailed === true);
        confirmedFailure = true;
        throw driverError;
      }
      guard(closed && body.ok === true && body.status === 'closed');
      return {...body,...lease.facts()};
    }
  };
  try {
    return await invokeInstalledBrowserCloseTab(config,request,context,host);
  } catch (error) {
    await host.drain();
    if (confirmedFailure) throw driverError;
    if (!atRisk) throw error;
    throw Object.assign(new Error('Unable to confirm the owned browser tab closed. Inspect the current session before retrying.'),
      {code:'BROWSER_CLOSE_TAB_OUTCOME_UNKNOWN',retryable:false});
  }
}

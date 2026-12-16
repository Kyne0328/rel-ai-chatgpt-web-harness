import { installedActionTransport } from './installedActionProtocol.ts';

// The authenticated registry owns the handle and the one teardown attempt.
// The Rust action orders observation followed by close or join.
export async function browserStop(workspace,config,args,context,lease) {
  const registration = await import('../browser/stopOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const sessionId = lease?.sessionId;
  function requireStop(ok) {
    if (!ok) throw Object.assign(new Error('Browser session teardown unavailable.'),
      {code:'NATIVE_BROWSER_STOP_UNAVAILABLE',retryable:false});
  }
  requireStop(role && !context.isolatedExecution && registration.browserStop === browserStop
    && typeof lease?.check === 'function' && typeof lease.joining === 'function' && typeof lease.close === 'function'
    && typeof sessionId === 'string');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireStop(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'stop',workspace:alias,work_id:work,clearRevision});
  function verify() {
    context.signal?.throwIfAborted();
    requireStop(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && !context.isolatedExecution && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && (String(context.taskId || '').trim() || null) === work
      && (!args.work_id || String(args.work_id).trim() === work)
      && args.action === 'stop' && String(args.sessionId || '').trim() === sessionId);
    lease.check();
  }
  verify();
  let phase = 0, joining, pending, failure, atRisk = false;
  const host = {
    checkBrowserStop:verify,
    async exchange(message,signal) {
      requireStop(Object.keys(message).length === 2 && message.ordinal === phase);
      signal.throwIfAborted();
      verify();
      if (phase === 0) {
        requireStop(message.kind === 'observe');
        joining = lease.joining();
        phase = 1;
        return {ordinal:0,kind:joining ? 'closing' : 'open'};
      }
      requireStop(phase === 1 && message.kind === (joining ? 'join' : 'close'));
      phase = 2;
      pending = Promise.resolve().then(() => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        return lease.close();
      }).then(() => 'closed', error => {
        if (!atRisk) throw error;
        failure = error instanceof Error ? error.message : String(error || 'unknown error');
        return 'failed';
      });
      const kind = await pending;
      signal.throwIfAborted();
      verify();
      phase = 3;
      return {ordinal:1,kind};
    },
    async drain() { await pending; },
    async finish(body) {
      verify();
      requireStop(phase === 3 && Object.keys(body).length === 4 && body.workspace === alias && body.action === 'stop');
      if (failure !== undefined) {
        requireStop(body.ok === false && body.closeFailed === true);
        return {ok:false,workspace:alias,action:'stop',sessionId,error:failure};
      }
      requireStop(body.ok === true && body.status === 'stopped');
      return {...body,sessionId};
    }
  };
  const {invokeInstalledBrowserStop} = await import('./installedRustActions.ts');
  try {
    return await invokeInstalledBrowserStop(config,request,context,host);
  } catch (error) {
    if (!atRisk) throw error;
    await pending?.catch(() => {});
    throw Object.assign(new Error('Unable to confirm local browser session teardown.'),
      {code:'BROWSER_STOP_OUTCOME_UNKNOWN',retryable:false});
  }
}

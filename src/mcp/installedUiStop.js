// The authenticated registry retains the opaque session, Playwright handle
// and browser errors. Rust orders the sole close/join and owns its result.
import { installedActionTransport } from './installedActionProtocol.ts';

function guard(ok) {
  if (!ok) throw Object.assign(new Error('UI stop unavailable.'),
    {code:'NATIVE_UI_STOP_UNAVAILABLE',retryable:false});
}

export async function uiStop(workspace,config,args,context,lease) {
  const registration = await import('../computer/uiStopOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = lease?.sessionId;
  guard(registration.uiStop === uiStop && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === 'stop' && typeof session === 'string' && session === String(args.sessionId || '').trim()
    && typeof lease?.joining === 'function' && typeof lease.close === 'function');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'stop',workspace:alias,work_id:work,clearRevision});
  function verify() {
    context.signal?.throwIfAborted();
    guard(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && (String(context.taskId || '').trim() || null) === work
      && args.action === 'stop' && String(args.sessionId || '').trim() === session);
  }
  let phase = 0, joining, pending, failure, atRisk = false;
  const host = {
    async exchange(message,signal) {
      guard(Object.keys(message).length === 2 && message.ordinal === phase);
      signal.throwIfAborted();
      verify();
      if (phase === 0) {
        guard(message.kind === 'observe');
        joining = lease.joining();
        phase = 1;
        return {ordinal:0,kind:joining ? 'closing' : 'open'};
      }
      guard(phase === 1 && message.kind === (joining ? 'join' : 'close'));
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
      guard(phase === 3 && Object.keys(body).length === 4 && body.workspace === alias && body.action === 'stop');
      if (failure !== undefined) {
        guard(body.ok === false && body.closeFailed === true);
        const {ok,workspace,action} = body;
        return {ok,workspace,action,sessionId:session,error:failure};
      }
      guard(body.ok === true && body.status === 'stopped');
      return {...body,sessionId:session};
    }
  };
  const {invokeInstalledUiStop} = await import('./installedRustActions.ts');
  try {
    return await invokeInstalledUiStop(config,request,context,host);
  } catch (error) {
    if (!atRisk) throw error;
    await host.drain();
    throw Object.assign(new Error('Unable to confirm UI session teardown.'),
      {code:'UI_STOP_OUTCOME_UNKNOWN',retryable:false});
  }
}

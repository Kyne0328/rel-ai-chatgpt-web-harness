// Host retains page and redirect data. Rust authorizes exactly one fixed driver operation.
import { installedActionTransport } from './installedActionProtocol.ts';

export async function browserNavigate(workspace,config,args,context,source) {
  const unavailable = 'NATIVE_BROWSER_NAVIGATE_UNAVAILABLE';
  const requireNavigate = ok => {
    if (!ok) throw Object.assign(new Error('Browser navigation unavailable.'),{code:unavailable,retryable:false});
  };
  const registration = await import('../browser/navigateOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  requireNavigate(registration.browserNavigate === browserNavigate && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === 'navigate' && ['http','https'].includes(source?.scheme) && typeof source?.verify === 'function'
    && typeof source.perform === 'function' && typeof source.publish === 'function');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  const timeout = Number(args.timeoutMs);
  requireNavigate(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'navigate',workspace:alias,work_id:work,clearRevision,
    scheme:source.scheme,requestedTimeoutMs:Number.isFinite(timeout) ? timeout : null});
  function verify(before, signal) {
    signal?.throwIfAborted();
    context.signal?.throwIfAborted();
    source.signal?.throwIfAborted();
    requireNavigate(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && (String(context.taskId || '').trim() || null) === work);
    source.verify(before);
  }
  verify(true);
  let pending, failure, slot, finished;
  const host = {
    async exchange(message,signal) {
      verify(true,signal);
      requireNavigate(!pending && Object.keys(message).length === 2 && message.ordinal === 0
        && Number.isInteger(message.timeoutMs) && message.timeoutMs >= 100 && message.timeoutMs <= 30_000);
      pending = Promise.resolve().then(() => {
        verify(true,signal);
        return source.perform(message.timeoutMs,signal);
      }).then(value => { slot = value; }, error => { failure = {error}; });
      await pending;
      verify(false,signal);
      if (!failure) requireNavigate(slot && typeof slot.url === 'string');
      return {ordinal:0,kind:failure ? 'failed' : 'completed'};
    },
    async drain() { await pending; },
    async finish(body) {
      verify(false);
      requireNavigate(pending && !finished && body.workspace === alias && body.action === 'navigate');
      finished = true;
      if (failure) {
        requireNavigate(body.ok === false && body.observationFailed === true && Object.keys(body).length === 4);
        throw failure.error;
      }
      requireNavigate(slot && body.ok === true && body.slot === 0 && Object.keys(body).length === 4);
      const {slot:_slot,...result} = body;
      return {...result,...await source.publish(slot,() => verify(false))};
    }
  };
  const {invokeInstalledBrowserNavigate} = await import('./installedRustActions.ts');
  return invokeInstalledBrowserNavigate(config,request,context,host);
}

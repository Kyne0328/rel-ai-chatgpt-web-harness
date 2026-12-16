// Rust orders and bounds the observation; this host keeps the attributed page,
// its browser identifiers, exact JS UTF-16 string and private display fields.
import { installedActionTransport } from './installedActionProtocol.ts';
import { MAX_SNAPSHOT_CHARS, timeoutFor } from '../computer/webPolicy.ts';

function unavailable() {
  return Object.assign(new Error('Browser snapshot unavailable.'),
    {code:'NATIVE_BROWSER_SNAPSHOT_UNAVAILABLE',retryable:false});
}

export async function browserSnapshot(workspace,config,args,context,acquire) {
  const registration = await import('../browser/snapshotOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = args.sessionId, tab = args.tabId;
  const readDetail = () => String(args.detail || 'semantic').trim().toLowerCase();
  const readTimeout = () => {
    const value = Number(args.timeoutMs);
    return Number.isFinite(value) ? value : null;
  };
  const guard = ok => { if (!ok) throw unavailable(); };
  guard(role && !context.isolatedExecution && registration.browserSnapshot === browserSnapshot
    && context.authorizedWorkspaces?.includes(alias) && args.action === 'snapshot'
    && (!args.work_id || String(args.work_id).trim() === work) && typeof acquire === 'function');
  const lease = acquire();
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'snapshot',workspace:alias,work_id:work,clearRevision,
    detail:readDetail(),timeoutMs:readTimeout()});
  function verify() {
    context.signal?.throwIfAborted();
    guard(context.principal === principal && installedActionTransport(principal) === role
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision
      && args.action === 'snapshot' && args.sessionId === session && args.tabId === tab
      && (!args.work_id || String(args.work_id).trim() === work)
      && request.detail === readDetail() && request.timeoutMs === readTimeout());
    lease.check();
  }
  verify();
  const {invokeInstalledBrowserSnapshot} = await import('./installedRustActions.ts');
  let pending, captured, driverError;
  const host = {
    async exchange(message,signal) {
      const {detail,timeoutMs,maxUnits} = message;
      guard(!pending && message.ordinal === 0 && Object.keys(message).length === 4
        && (detail === 'semantic' || detail === 'layout') && detail === request.detail
        && timeoutMs === timeoutFor(args.timeoutMs) && maxUnits === MAX_SNAPSHOT_CHARS + 1);
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        try { captured = await lease.capture(timeoutMs,detail,maxUnits,signal); }
        catch (error) { driverError = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(typeof captured?.snapshotPrefix === 'string' && captured.snapshotPrefix.length <= maxUnits
        && captured.detail === detail && typeof captured.url === 'string' && typeof captured.title === 'string'
        && (captured.frames === undefined || Array.isArray(captured.frames)));
      return {ordinal:0,units:captured.snapshotPrefix.length};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      const size = captured?.snapshotPrefix?.length;
      guard(typeof size === 'number' && Object.keys(body).length === 7 && body.ok === true
        && body.workspace === alias && body.action === 'snapshot' && body.detail === captured.detail
        && body.units === Math.min(size,MAX_SNAPSHOT_CHARS) && body.truncated === (size > MAX_SNAPSHOT_CHARS)
        && body.suffix === (body.truncated ? '\n[truncated]' : ''));
      return {ok:true,workspace:alias,action:'snapshot',...lease.identity(),url:captured.url,
        title:captured.title,detail:body.detail,snapshot:captured.snapshotPrefix.slice(0,body.units) + body.suffix,
        truncated:body.truncated,...(captured.frames === undefined ? {} : {frames:captured.frames})};
    }
  };
  try {
    return await invokeInstalledBrowserSnapshot(config,request,context,host);
  } catch (error) {
    await host.drain();
    if (driverError) throw driverError;
    throw error;
  }
}

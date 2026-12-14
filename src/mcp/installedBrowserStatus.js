// Browser handles, tab descriptions, opaque identifiers, profile information
// and handoff contents stay in this authenticated host. Rust decides the
// result shape and ordered slot selection from one bounded observation.
import { installedActionTransport } from './installedActionProtocol.ts';

function guard(ok) {
  if (!ok) throw Object.assign(new Error('Browser session status unavailable.'),
    {code:'NATIVE_BROWSER_STATUS_UNAVAILABLE',retryable:false});
}

export async function browserStatus(workspace,config,args,context,source) {
  const registration = await import('../browser/statusOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = args.sessionId, detail = Boolean(session);
  guard(registration.browserStatus === browserStatus && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === 'status' && typeof source?.inventory === 'function' && typeof source.detail === 'function');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'status',workspace:alias,work_id:work,clearRevision,detail});
  function verify() {
    context.signal?.throwIfAborted();
    guard(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && (String(context.taskId || '').trim() || null) === work
      && args.sessionId === session);
  }

  let started = false, pending, slot, failure;
  const host = {
    async exchange(message,signal) {
      guard(!started && Object.keys(message).length === 1 && message.ordinal === 0);
      started = true;
      signal.throwIfAborted();
      verify();
      pending = Promise.resolve().then(() => {
        signal.throwIfAborted();
        verify();
        return detail ? source.detail() : source.inventory();
      }).then(value => { slot = value; }, error => { failure = error; });
      await pending;
      signal.throwIfAborted();
      verify();
      if (failure) return {ordinal:0,kind:'failed'};
      if (detail) {
        guard(Array.isArray(slot.tabs));
        return {ordinal:0,kind:'detail',count:slot.tabs.length,active:slot.tabs.findIndex(tab => tab.active)};
      }
      guard(Array.isArray(slot));
      return {ordinal:0,kind:'inventory',rows:slot.map(row => ({tabs:row.tabs,task:row.task}))};
    },
    async drain() { await pending; },
    async finish(body) {
      verify();
      guard(started && body.workspace === alias && body.action === 'status');
      if (failure) {
        guard(body.ok === false && body.observationFailed === true);
        throw failure;
      }
      guard(body.ok === true && slot);
      const base = {ok:body.ok,workspace:body.workspace,action:body.action};
      if (detail) {
        guard(Array.isArray(body.tabs) && body.tabs.length === slot.tabs.length && !Object.hasOwn(body,'sessions'));
        const tabs = body.tabs.map((tab,i) => {
          guard(tab.slot === i && tab.active === slot.tabs[i].active);
          return {...slot.tabs[i],active:tab.active};
        });
        return {...base,sessionId:slot.id,activeTabId:slot.active,profile:slot.mode,handoff:slot.handoff,tabs};
      }
      guard(body.activeSessionCount === slot.length && Array.isArray(body.sessions)
        && body.sessions.length === slot.length && !Object.hasOwn(body,'tabs'));
      const sessions = body.sessions.map((row,i) => {
        const local = slot[i];
        guard(row.slot === i && row.tabCount === local.tabs && row.inUse === local.task && row.browserEngine === 'chromium');
        return {sessionId:local.id,tabCount:row.tabCount,activeTabId:local.active,browserProduct:local.product,
          profile:local.mode,browserEngine:row.browserEngine,inUse:row.inUse,handoff:local.handoff,createdAt:local.created};
      });
      return {...base,activeSessionCount:body.activeSessionCount,sessions};
    }
  };
  const {invokeInstalledBrowserStatus} = await import('./installedRustActions.ts');
  return invokeInstalledBrowserStatus(config,request,context,host);
}

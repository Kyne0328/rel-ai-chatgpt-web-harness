// Browser resource custody and private descriptions stay with the existing
// authenticated host. Only bounded slot facts cross the one-shot Rust turn.
import { installedActionTransport } from './installedActionProtocol.ts';

function guard(ok) {
  if (!ok) throw Object.assign(new Error('Browser tabs unavailable.'),
    {code:'NATIVE_BROWSER_TABS_UNAVAILABLE',retryable:false});
}

export async function browserTabs(workspace,config,args,context,observe) {
  const registration = await import('../browser/tabsOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = args.sessionId;
  const matchesScope = () => registration.browserTabs === browserTabs && role && !context.isolatedExecution
    && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
    && context.principal === principal && installedActionTransport(principal) === role
    && (String(context.taskId || '').trim() || null) === work && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === 'tabs' && session === args.sessionId;
  guard(matchesScope() && typeof observe === 'function');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'tabs',workspace:alias,work_id:work,clearRevision,detail:true});
  function verify() {
    context.signal?.throwIfAborted();
    guard(matchesScope() && clearRevision === epoch());
  }

  let started = false, pending, slot, failure, observationFailed = false;
  const host = {
    async exchange(message,signal) {
      guard(!started && Object.keys(message).length === 1 && message.ordinal === 0);
      started = true;
      signal.throwIfAborted();
      verify();
      pending = Promise.resolve().then(() => {
        signal.throwIfAborted();
        verify();
        return observe();
      }).then(value => { slot = value; }, error => { observationFailed = true; failure = error; });
      await pending;
      signal.throwIfAborted();
      verify();
      if (observationFailed) return {ordinal:0,kind:'failed'};
      guard(Array.isArray(slot?.tabs) && typeof slot.verify === 'function');
      slot.verify();
      return {ordinal:0,kind:'detail',count:slot.tabs.length,active:slot.tabs.findIndex(tab => tab.active)};
    },
    async drain() { await pending; },
    async finish(body) {
      verify();
      guard(started && body.workspace === alias && body.action === 'tabs');
      if (observationFailed) {
        guard(body.ok === false && body.observationFailed === true);
        throw failure;
      }
      guard(body.ok === true && slot && !Object.hasOwn(body,'sessions')
        && body.count === slot.tabs.length && Array.isArray(body.tabs) && body.tabs.length === body.count);
      slot.verify();
      const tabs = body.tabs.map((tab,i) => {
        guard(tab.slot === i && tab.active === slot.tabs[i].active);
        return {...slot.tabs[i],active:tab.active};
      });
      return {ok:body.ok,workspace:body.workspace,action:body.action,sessionId:slot.id,
        activeTabId:slot.active,profile:slot.mode,handoff:slot.handoff,tabs,count:body.count};
    }
  };
  const {invokeInstalledBrowserTabs} = await import('./installedRustActions.ts');
  return invokeInstalledBrowserTabs(config,request,context,host);
}

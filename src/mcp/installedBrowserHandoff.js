// The existing Browser registry yields control to its real user. This private
// Rust exchange cannot approve, enter, or infer any human input. IDs, page
// data, handoff timestamps and driver exceptions stay in that registry.
import { isDeepStrictEqual } from 'node:util';
import { installedActionTransport } from './installedActionProtocol.ts';

function guard(ok) {
  if (!ok) throw Object.assign(new Error('Browser Handoff unavailable.'),
    {code:'NATIVE_BROWSER_HANDOFF_UNAVAILABLE',retryable:false});
}

export async function browserHandoff(workspace,config,args,context,lease) {
  const registration = await import('../browser/handoffOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = lease.session, tabId = lease.tabId, reason = lease.reason;
  const {tabId:tabInput,reason:reasonInput} = args;
  function verifyScope() {
    context.signal?.throwIfAborted();
    lease.check();
    guard(registration.browserHandoff === browserHandoff && role && !context.isolatedExecution
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && (String(context.taskId || '').trim() || null) === work
      && (!args.work_id || String(args.work_id).trim() === work)
      && args.action === 'handoff' && typeof session === 'string' && String(args.sessionId || '').trim() === session
      && typeof tabId === 'string' && args.tabId === tabInput && args.reason === reasonInput);
  }
  verifyScope();
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch(), prior = lease.observe();
  guard(['none','active','expired'].includes(prior)
    && ['sign_in','mfa','captcha','user_input'].includes(reason));
  let pending, entered = false, failure, slot;
  function verify() {
    verifyScope();
    guard((!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0 && clearRevision === epoch()))
      && (entered || lease.observe() === prior));
  }
  verify();
  const request = Object.freeze({action:'handoff',workspace:alias,work_id:work,clearRevision,prior,reason});
  const expected = Object.freeze({ordinal:0,turn:prior === 'active' ? 'keep' : 'create',reason});
  const host = {
    checkBrowserHandoff:verify,
    async exchange(order,signal) {
      guard(!pending && isDeepStrictEqual(order,expected));
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        entered = true;
        try { slot = await lease.switchControl(order.turn,signal); }
        catch (error) {
          if (!signal.aborted) failure = error;
          throw error;
        }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(slot?.sessionId === session && slot.tabId === tabId && slot.handoff?.active === true
        && (order.turn === 'keep' || slot.handoff.reason === reason)
        && typeof slot.page?.url === 'string' && typeof slot.page.title === 'string'
        && (!Object.hasOwn(slot.page,'frames') || Array.isArray(slot.page.frames)));
      return {order:expected,control:'user'};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(slot && Object.keys(body).length === 4 && body.ok === true && body.workspace === alias
        && body.action === 'handoff' && body.status === 'user_input_required');
      const {page,...identity} = slot;
      return {...body,...identity,url:page.url,title:page.title,
        ...(Object.hasOwn(page,'frames') ? {frames:page.frames} : {})};
    }
  };
  const {invokeInstalledBrowserHandoff} = await import('./installedRustActions.ts');
  try { return await invokeInstalledBrowserHandoff(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (failure) throw failure;
    if (!entered) throw error;
    throw Object.assign(new Error('Browser Handoff could not be confirmed. Inspect the existing tab before retrying.'),
      {code:'BROWSER_HANDOFF_OUTCOME_UNKNOWN',retryable:false});
  }
}

// Do not infer user consent from page state. This is called only on the real
// attributed public Resume request; the exact handoff stays in its registry.
import { isDeepStrictEqual } from 'node:util';
import { taskError } from '../toolActivity.js';
import { installedActionTransport } from './installedActionProtocol.ts';

function guard(ok) {
  if (!ok) throw Object.assign(new Error('Browser Resume unavailable.'),
    {code:'NATIVE_BROWSER_RESUME_UNAVAILABLE',retryable:false});
}

export async function browserResume(workspace,config,args,context,lease) {
  const registration = await import('../browser/resumeOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null, session = lease.session;
  function verifyScope() {
    context.signal?.throwIfAborted();
    lease.check();
    guard(registration.browserResume === browserResume && role && !context.isolatedExecution
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && (String(context.taskId || '').trim() || null) === work
      && (!args.work_id || String(args.work_id).trim() === work)
      && args.action === 'resume' && typeof session === 'string' && String(args.sessionId || '').trim() === session);
  }
  verifyScope();
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch(), facts = lease.observe();
  let pending, atRisk = false, failure, applied = false, committed = false;
  function verify() {
    verifyScope();
    guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0 && clearRevision === epoch()));
    if (!committed) {
      const current = lease.observe();
      if (!facts.expired && current.expired)
        throw taskError('BROWSER_HANDOFF_EXPIRED','This browser handoff expired. Request it again before resuming AI control.');
      guard(isDeepStrictEqual(current,facts));
    }
  }
  verify();
  const request = Object.freeze({action:'resume',workspace:alias,work_id:work,clearRevision,...facts});
  const turn = facts.released ? facts.handoff ? 'releasedHandoff' : null
    : facts.handoff ? facts.expired ? null : 'activeHandoff' : 'alreadyAi';
  const host = {
    checkBrowserResume:verify,
    async exchange(order,signal) {
      guard(!pending && turn && isDeepStrictEqual(order,{ordinal:0,turn}));
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        try { await lease.switchControl(); }
        catch (error) {
          if (!signal.aborted) failure = error;
          throw error;
        }
        applied = true;
      });
      await pending;
      signal.throwIfAborted();
      verify();
      return {ordinal:0,turn,control:'ai'};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(applied && !committed && Object.keys(body).length === 4 && body.ok === true
        && body.workspace === alias && body.action === 'resume' && body.status === 'ready');
      const slot = lease.confirm();
      committed = true;
      guard(slot.sessionId === session && slot.handoff === null);
      return {...body,...slot};
    }
  };
  const {invokeInstalledBrowserResume} = await import('./installedRustActions.ts');
  try { return await invokeInstalledBrowserResume(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (failure) throw failure;
    if (!atRisk) {
      if (error?.code === 'BROWSER_SESSION_REQUIRES_START' && facts.released && !facts.handoff) {
        verify();
        throw taskError('BROWSER_SESSION_REQUIRES_START','Start the saved browser before controlling it.');
      }
      if (error?.code === 'BROWSER_HANDOFF_EXPIRED' && facts.expired) {
        verify();
        throw taskError('BROWSER_HANDOFF_EXPIRED','This browser handoff expired. Request it again before resuming AI control.');
      }
      throw error;
    }
    throw Object.assign(new Error('Browser Resume could not be confirmed. Inspect the existing handoff before retrying.'),
      {code:'BROWSER_RESUME_OUTCOME_UNKNOWN',retryable:false});
  }
}

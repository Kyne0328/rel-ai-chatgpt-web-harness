// Browser session handles, exact destination (including its credentials or
// query), stock driver errors and returned display strings never enter the
// native wire. One authenticated Rust turn may create one owned tab.
import { browserDestination, browserDestinationError } from '../browser/navigationPolicy.ts';
import { timeoutFor } from '../computer/webPolicy.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

const unavailable = () => Object.assign(new Error('Browser open tab unavailable.'),
  {code:'NATIVE_BROWSER_OPEN_TAB_UNAVAILABLE',retryable:false});
const guard = ok => { if (!ok) throw unavailable(); };

export async function browserOpenTab(workspace,config,args,context,lease) {
  const registration = await import('../browser/openTabOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = lease.session, inputUrl = args.url, inputTimeout = args.timeoutMs;
  function verifyScope() {
    lease.check();
    guard(registration.browserOpenTab === browserOpenTab && role && !context.isolatedExecution
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && (String(context.taskId || '').trim() || null) === work
      && (!args.work_id || String(args.work_id).trim() === work)
      && args.action === 'open_tab' && typeof session === 'string' && String(args.sessionId || '').trim() === session
      && args.url === inputUrl && args.timeoutMs === inputTimeout);
  }
  verifyScope();
  const readTimeout = Number(inputTimeout);
  const destination = inputUrl ? browserDestination(inputUrl) : {kind:'blank'};
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  function verify() {
    verifyScope();
    guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0 && clearRevision === epoch()));
  }
  verify();
  const request = Object.freeze({action:'open_tab',workspace:alias,work_id:work,clearRevision,
    destination:destination.kind,timeoutMs:Number.isFinite(readTimeout) ? readTimeout : null});
  const {invokeInstalledBrowserOpenTab} = await import('./installedRustActions.ts');
  let pending, observed, failure, atRisk = false;
  const host = {
    checkOpenTab:verify,
    async exchange(message,signal) {
      const {ordinal,destination:approved,timeoutMs} = message;
      guard(!pending && Object.keys(message).length === 3 && ordinal === 0
        && approved === destination.kind && timeoutMs === timeoutFor(inputTimeout));
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        try {
          observed = await lease.withNewPage(page => {
            signal.throwIfAborted();
            verify();
            if (approved === 'blank') return page.describe();
            if (approved === 'http') return page.navigate(destination.target,timeoutMs);
            throw browserDestinationError(approved);
          },signal);
        } catch (error) {
          if (!signal.aborted) failure = error;
          throw error;
        }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      const {result} = observed;
      guard(typeof result.url === 'string' && typeof result.title === 'string'
        && (!Object.hasOwn(result,'frames') || Array.isArray(result.frames)));
      if (approved === 'blank') {
        guard(result.url === 'about:blank' && !Object.hasOwn(result,'statusCode'));
        return {ordinal:0,kind:'blank'};
      }
      const {statusCode} = result;
      guard(approved === 'http' && (statusCode === null
        || (Number.isInteger(statusCode) && statusCode >= 0 && statusCode <= 65535)));
      return {ordinal:0,kind:'navigated',statusCode};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      const navigated = destination.kind === 'http';
      guard(observed && body.ok === true && body.workspace === alias && body.action === 'open_tab'
        && Object.keys(body).length === (navigated ? 4 : 3)
        && (navigated ? Object.hasOwn(body,'statusCode') && body.statusCode === observed.result.statusCode
          : destination.kind === 'blank' && !Object.hasOwn(body,'statusCode')));
      const {result, ...slot} = observed;
      return {...body,sessionId:session,...slot,url:result.url,title:result.title,
        ...(Object.hasOwn(result,'frames') ? {frames:result.frames} : {})};
    }
  };
  try { return await invokeInstalledBrowserOpenTab(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (failure) throw failure;
    if (!atRisk) throw error;
    throw Object.assign(new Error('Browser tab opening could not be confirmed. Inspect the existing session before retrying.'),
      {code:'BROWSER_OPEN_TAB_OUTCOME_UNKNOWN',retryable:false});
  }
}

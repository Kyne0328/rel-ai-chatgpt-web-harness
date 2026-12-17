// The browser host keeps its pinned destination, profile, session, and tab.
// Rust may order one existing launch-or-reuse callback and verify its facts.
import { normalizeViewport, timeoutFor } from '../computer/webPolicy.ts';
import { normalizeBrowserProfileMode } from '../browser/browserProfile.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

function guard(ok) {
  if (!ok) throw Object.assign(new Error('Browser Start unavailable.'),
    {code:'NATIVE_BROWSER_START_UNAVAILABLE',retryable:false});
}

function scalar(input) {
  const value = Number(input);
  return Number.isFinite(value) ? value : null;
}

export async function browserStart(workspace,config,args,context,lease) {
  const [registration,{invokeInstalledBrowserStart},{observeTaskHistoryClearRevision}] = await Promise.all([
    import('../browser/startOwner.js'),import('./installedRustActions.ts'),import('../taskHistoryStorage.ts')
  ]);
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const {url,width,height,timeoutMs,ignoreHTTPSErrors,profile:rawProfile} = args;
  const profile = normalizeBrowserProfileMode(rawProfile);
  const scheme = lease?.scheme;
  const matches = () => registration.browserStart === browserStart && role && !context.isolatedExecution
    && args.action === 'start' && args.url === url && args.width === width && args.height === height
    && args.timeoutMs === timeoutMs && args.ignoreHTTPSErrors === ignoreHTTPSErrors && args.profile === rawProfile
    && scheme === lease.scheme && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
    && context.principal === principal && installedActionTransport(principal) === role
    && (String(context.taskId || '').trim() || null) === work && (!args.work_id || String(args.work_id).trim() === work);
  guard(lease && typeof lease.verify === 'function' && typeof lease.acquire === 'function'
    && ['none','http','https'].includes(scheme) && Boolean(url) === (scheme !== 'none') && matches());
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'start',workspace:alias,work_id:work,clearRevision,scheme,profile,
    width:scalar(width),height:scalar(height),timeoutMs:scalar(timeoutMs),ignoreHTTPSErrors:ignoreHTTPSErrors === true});
  const verify = () => {
    context.signal?.throwIfAborted();
    guard(matches() && clearRevision === epoch());
    lease.verify();
  };
  verify();

  let pending, acquired, facts, driverFailed = false, failure;
  const size = normalizeViewport(width,height);
  const host = {
    async exchange(message,signal) {
      guard(!pending && Object.keys(message).length === 7 && message.ordinal === 0
        && message.profile === profile && message.scheme === scheme
        && message.width === size.width && message.height === size.height
        && message.timeoutMs === timeoutFor(timeoutMs) && message.ignoreHTTPSErrors === request.ignoreHTTPSErrors);
      const {ordinal:_ordinal,scheme:_scheme,...order} = message;
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        try { acquired = await lease.acquire(Object.freeze(order),signal,true); }
        catch (error) { driverFailed = true; failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(acquired && typeof acquired.verify === 'function' && typeof acquired.rollback === 'function'
        && typeof acquired.reused === 'boolean' && typeof acquired.details?.sessionId === 'string'
        && typeof acquired.details.activeTabId === 'string' && typeof acquired.details.browserProduct === 'string');
      acquired.verify();
      const hasStatus = Object.hasOwn(acquired.details,'statusCode');
      const statusCode = hasStatus ? acquired.details.statusCode : null;
      guard(statusCode === null || (Number.isInteger(statusCode) && statusCode >= 0 && statusCode <= 65535));
      facts = Object.freeze({ordinal:0,reused:acquired.reused,hasStatus,statusCode});
      return facts;
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(facts && body.ok === true && body.workspace === alias && body.action === 'start'
        && body.profile === profile && body.browserEngine === 'chromium'
        && Object.keys(body).length === (facts.hasStatus ? 7 : 6)
        && Object.hasOwn(body,'statusCode') === facts.hasStatus
        && (!facts.hasStatus || body.statusCode === facts.statusCode)
        && (facts.reused ? body.reused === true && !Object.hasOwn(body,'viewport')
          : !Object.hasOwn(body,'reused') && Object.keys(body.viewport || {}).length === 2
            && body.viewport?.width === size.width && body.viewport?.height === size.height));
      acquired.verify();
      const {sessionId,activeTabId,browserProduct,handoff,tabId,createdAt,title,url,frames,tabs} = acquired.details;
      return {...body,sessionId,activeTabId,browserProduct,handoff,
        ...(tabId !== undefined && {tabId}),...(createdAt !== undefined && {createdAt}),
        ...(title !== undefined && {title}),...(url !== undefined && {url}),
        ...(frames !== undefined && {frames}),...(tabs !== undefined && {tabs})};
    }
  };
  try { return await invokeInstalledBrowserStart(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (driverFailed) throw failure;
    if (!acquired) throw error;
    // A new failed/unconfirmed launch must not leave an owned browser
    // behind. Reused sessions are never closed by this rollback.
    await acquired.rollback().catch(() => {});
    throw Object.assign(new Error('Unable to confirm Browser Start.'),
      {code:'BROWSER_START_OUTCOME_UNKNOWN',retryable:false});
  }
}

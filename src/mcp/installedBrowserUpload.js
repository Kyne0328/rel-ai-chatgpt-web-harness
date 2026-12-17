// Rust pins one configured source. The admitted local Playwright context,
// never a Work callback, owns the lifetime of its staged browser File.
import { isDeepStrictEqual } from 'node:util';
import { browserUploadSelector, stageBrowserUpload } from '../browser/browserUploadSource.js';
import { installedActionTransport } from './installedActionProtocol.ts';

function guard(condition) {
  if (!condition) throw Object.assign(new Error('Browser upload unavailable.'),
    {code:'NATIVE_BROWSER_UPLOAD_UNAVAILABLE',retryable:false});
}

export async function browserUpload(workspace,config,args,context,acquire) {
  const registration = await import('../browser/uploadOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = args.sessionId, tab = args.tabId, path = args.path, target = structuredClone(args.target);
  const timeoutMs = args.timeoutMs ?? null;
  guard(role && !context.isolatedExecution && registration.browserUpload === browserUpload
    && context.authorizedWorkspaces?.includes(alias) && args.action === 'upload'
    && (!args.work_id || String(args.work_id).trim() === work) && typeof acquire === 'function');
  const lease = acquire(), selected = browserUploadSelector(lease.workspace,path);
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'upload',workspace:alias,work_id:work,clearRevision,
    path:selected.label,timeoutMs});
  function verify() {
    context.signal?.throwIfAborted();
    guard(role && !context.isolatedExecution && context.principal === principal && installedActionTransport(principal) === role
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision
      && args.action === 'upload' && args.sessionId === session && args.tabId === tab
      && args.path === path && isDeepStrictEqual(args.target,target) && Object.is(args.timeoutMs ?? null,timeoutMs)
      && (!args.work_id || String(args.work_id).trim() === work));
    lease.check();
  }
  verify();
  const {invokeInstalledBrowserUpload} = await import('./installedRustActions.ts');
  let pending, submitted = false, observation, stamp, staged, failure;
  const host = {
    checkBrowserUpload:verify,
    async exchange(order,signal) {
      guard(!pending && order.ordinal === 0 && Object.keys(order).length === 7
        && order.timeoutMs === lease.timeoutMs && Number.isSafeInteger(order.bytes) && order.bytes >= 0
        && /^\d{1,20}$/.test(order.dev) && /^\d{1,20}$/.test(order.ino)
        && /^-?\d{1,30}$/.test(order.mtimeNs) && /^-?\d{1,30}$/.test(order.ctimeNs));
      stamp = order;
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        staged = await stageBrowserUpload(config,selected,order,signal,verify);
        observation = await lease.assignRetained(staged,order.timeoutMs,signal,() => {
          signal.throwIfAborted();
          verify();
          submitted = true;
        });
        signal.throwIfAborted();
        staged.verifySource();
        staged.verify();
        guard(submitted && observation?.interaction === 'upload' && typeof observation.url === 'string'
          && typeof observation.title === 'string'
          && (observation.frames === undefined || Array.isArray(observation.frames)));
      }).catch(error => { if (error?.code === 'SENSITIVE_PATH_RESTRICTED' && !submitted) failure = error; throw error; });
      await pending;
      return {ordinal:0,assigned:true};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      guard(submitted && observation && Object.keys(body).length === 6 && body.ok === true
        && body.action === 'upload' && body.workspace === alias && body.path === request.path
        && body.bytes === stamp.bytes && body.interaction === 'upload');
      staged.verifySource();
      staged.verify();
      return {...body,...lease.identity(),url:observation.url,title:observation.title,
        ...(observation.frames === undefined ? {} : {frames:observation.frames})};
    }
  };
  try {
    return await invokeInstalledBrowserUpload(config,request,context,host);
  } catch (error) {
    await host.drain();
    if (!submitted) throw failure || error;
    // setInputFiles may have reached the page. Never retry or release its
    // staged file when the selected owner's acknowledgment is uncertain.
    throw Object.assign(new Error('Browser upload outcome could not be verified. Check the page before retrying.'),
      {code:'BROWSER_UPLOAD_OUTCOME_UNKNOWN',retryable:false});
  } finally {
    if (!submitted) staged?.dispose();
  }
}

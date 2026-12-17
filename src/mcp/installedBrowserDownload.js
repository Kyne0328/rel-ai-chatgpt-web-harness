// Only the normalized destination label, the primary directory identity and
// scalar facts cross the pipe. The page, target, suggested name, bytes and
// sibling handles stay on the attributed, cancellation-aware host.
import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { timeoutFor } from '../computer/webPolicy.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

function guard(ok) {
  if (!ok) throw Object.assign(new Error('Browser download unavailable.'),
    {code:'NATIVE_BROWSER_DOWNLOAD_UNAVAILABLE',retryable:false});
}

const digest = (value, encoding = 'utf8') => createHash('sha256').update(value,encoding).digest('hex');

export async function browserDownload(workspace, config, args, context, lease) {
  const [registration,{invokeInstalledBrowserDownload},{observeTaskHistoryClearRevision}] = await Promise.all([
    import('../browser/downloadOwner.js'),import('./installedRustActions.ts'),import('../taskHistoryStorage.ts')
  ]);
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = args.sessionId, tab = args.tabId, interaction = args.interaction;
  const target = structuredClone(args.target), path = lease.path, pathSha256 = digest(path);
  const timeoutMs = args.timeoutMs ?? null;
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const matches = () => registration.browserDownload === browserDownload && role && !context.isolatedExecution
    && args.action === 'download' && args.sessionId === session && args.tabId === tab
    && (args.timeoutMs ?? null) === timeoutMs && args.interaction === interaction && isDeepStrictEqual(args.target,target)
    && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
    && context.principal === principal && installedActionTransport(principal) === role
    && (String(context.taskId || '').trim() || null) === work
    && (!args.work_id || String(args.work_id).trim() === work);
  guard(matches());
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'download',workspace:alias,work_id:work,clearRevision,
    path,interaction,timeoutMs,rootDev:lease.rootDev,rootIno:lease.rootIno});
  const verify = () => {
    context.signal?.throwIfAborted();
    guard(matches() && clearRevision === epoch());
    lease.verify();
  };
  verify();

  let next = 0, pending, stage, name, proof, failure;
  const host = {
    checkBrowserDownload:verify,
    async exchange(message,signal) {
      signal.throwIfAborted();
      verify();
      guard(message.ordinal === next && message.pathSha256 === pathSha256);
      if (next === 0) {
        guard(Object.keys(message).length === 4 && message.interaction === interaction
          && message.timeoutMs === timeoutFor(timeoutMs ?? undefined));
        next++;
        pending = lease.stage(message.timeoutMs,signal);
        let result;
        try { result = await pending; } catch (error) { failure = error; throw error; }
        signal.throwIfAborted();
        verify();
        name = result.suggestedFilename;
        guard(typeof name === 'string' && name.length > 0 && name.length <= 255
          && !/[\\/]/.test(name) && name !== '.' && name !== '..'
          && Number.isSafeInteger(result.bytes) && result.bytes >= 0 && /^[0-9a-f]{64}$/.test(result.sha256));
        stage = Object.freeze({ordinal:0,bytes:result.bytes,sha256:result.sha256,
          filenameSha256:digest(name,'utf16le'),filenameUnits:name.length});
        return stage;
      }
      guard(next === 1 && stage && Object.keys(message).length === 3 && isDeepStrictEqual(message.stage,stage));
      next++;
      try { proof = lease.publish(); } catch (error) { failure = error; throw error; }
      guard(proof.linked === true && proof.bytes === stage.bytes);
      verify();
      return {ordinal:1,bytes:proof.bytes,linked:true};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(next === 2 && proof && isDeepStrictEqual(lease.observe(),proof)
        && isDeepStrictEqual(body,{ok:true,workspace:alias,action:'download',changed:true,path,
          bytes:stage.bytes,sha256:stage.sha256,filenameSha256:stage.filenameSha256}));
      const {filenameSha256:_internal,...value} = body;
      return {...value,suggestedFilename:name};
    }
  };
  try { return await invokeInstalledBrowserDownload(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (lease.published()) throw Object.assign(new Error(
      'Browser download publication could not be verified. Check the destination before retrying.'
    ),{code:'BROWSER_DOWNLOAD_OUTCOME_UNKNOWN',retryable:false,mutationEffect:'unknown'});
    throw failure || error;
  }
}

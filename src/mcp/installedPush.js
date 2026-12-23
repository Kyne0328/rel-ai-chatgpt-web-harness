// The selected Push host provides fixed observations and a single supervised
// Git effect. It does not select the remote, branch, flags, result or retry.
import fs from 'node:fs';
import { redactCommandSecrets } from '../commandDisplay.js';
import { summarizeCommand } from '../process.js';
import { executePushWorktree, executePushRemoteNames, executePushRemoteUrls, executePushReference, pushGitDescriptorIdentity } from './installedExec.js';
import { INSTALLED_READ_OWNER } from './installedReadOwnership.js';
import { readPushRemoteNames, readPushRemoteUrls, readPushReference, runPushEffect } from '../repo/pushEffectOwner.js';

const fixedDebianPush = INSTALLED_READ_OWNER === 'linux-x64-deb-rust';
import { invokeInstalledPush } from './installedRustActions.ts';

function check(condition) {
  if (!condition) throw Object.assign(new Error('Git publish unavailable.'),
    {code:'PUBLISH_PUSH_UNAVAILABLE',retryable:false});
}

// Git's human-readable result may print an HTTPS token as the user name.
// Preserve command diagnostics but never pass URL user info to the caller.
function safeOutput(value) {
  return redactCommandSecrets(value)
    .replace(/([a-z][a-z0-9+.-]*:\/\/)[^\s/@]+@/gi,'$1[REDACTED]@');
}

export async function pushBranch(project, config, args, context, ops) {
  const registration = await import('../repo/publicPush.js');
  check(registration.pushBranch === pushBranch);
  let live;
  try {
    return await invokeInstalledPush(config, project, args, context, (workId, authorize) => {
      live = pushTurn(project, config, args, context, ops, workId, authorize);
      return live;
    });
  } catch (error) {
    throw live ? live.failure(error) : error;
  }
}

function pushTurn(project, config, args, context, ops, workId, authorize) {
  const {currentGitBranch,configuredRemoteNames,gitOperationOptions,
    completeGitCommand,resolveCommitHead,clampNumber} = ops;
  const alias = project.alias;
  const normalized = value => String(value).trim();
  const inputRemote = args.remote ? normalized(args.remote) : null;
  const inputBranch = args.branch ? normalized(args.branch) : null;
  const dryRun = Boolean(args.dryRun), setUpstream = Boolean(args.setUpstream);
  let phase = 'open', root, pin, offered, branch, push, scope, attempted = false, gitIdentity;
  const gitStamp = (executable, stamp) => {
    if (!gitIdentity) gitIdentity = [executable,stamp];
    return gitIdentity[0] === executable && gitIdentity[1] === stamp;
  };
  const verify = signal => {
    signal.throwIfAborted();
    authorize();
    const st = fs.statSync(project.path,{bigint:true});
    check(st.isDirectory() && st.dev === pin.dev && st.ino === pin.ino
      && root === fs.realpathSync.native(project.path));
  };
  function failure(error) {
    if (!attempted && error?.code === 'PUBLISH_PUSH_NOT_WORKTREE') {
      return new Error(`Workspace '${alias}' is not a git work tree.`);
    }
    if (!attempted || dryRun || push?.executed === false) return error;
    return Object.assign(new Error('Git push outcome could not be finalized. Inspect the configured remote and any upstream change before retrying.'),
      {code:'PUBLISH_PUSH_OUTCOME_UNKNOWN',retryable:false,mutationEffect:'unknown'});
  }
  async function observe(query, signal) {
    check(query && typeof query === 'object' && !Array.isArray(query));
    const keys = Object.keys(query).length;
    if (phase === 'open') {
      check(keys === 6 && query.step === 'pushOpen' && query.alias === alias && query.workId === workId);
      root = query.root;
      pin = fs.statSync(project.path,{bigint:true});
    }
    verify(signal);
    const ctx = {...context,signal};
    const remoteLines = observation => {
      check(completeGitCommand(observation) && !observation.stdoutTruncated && !observation.stdoutSpillTruncated);
      return configuredRemoteNames(observation.stdout);
    };
    const remote = inputRemote ?? 'origin';
    if (phase === 'open') {
      scope = {coordinator:query.coordinator,clearRevision:query.clearRevision,
        rootIdentity:fixedDebianPush ? pushGitDescriptorIdentity(pin) : [String(pin.dev),String(pin.ino)]};
      const admission = await executePushWorktree({
        workspace:project,config,context:ctx,options:gitOperationOptions(ctx,30000),...scope,
        ...(fixedDebianPush ? {gitStamp} : {})
      });
      verify(signal);
      phase = 'configured';
      return {admission,remote:inputRemote?.toWellFormed() ?? null,branch:inputBranch?.toWellFormed() ?? null,dryRun,setUpstream};
    }
    if (phase === 'configured') {
      check(keys === 2 && query.step === 'pushConfigured' && query.remote === remote
        && /^[A-Za-z0-9._/-]{1,200}$/.test(remote) && !remote.startsWith('-') && !remote.includes('..'));
      if (fixedDebianPush) check(readPushRemoteNames === executePushRemoteNames);
      const names = remoteLines(await readPushRemoteNames({
        workspace:project,config,context:ctx,options:gitOperationOptions(ctx,30000),...scope,
        gitStamp,verify:() => verify(signal)
      }));
      verify(signal);
      phase = 'urls';
      return names.includes(remote);
    }
    const pushUrls = async (observationContext = ctx) => {
      if (fixedDebianPush) check(readPushRemoteUrls === executePushRemoteUrls);
      return remoteLines(await readPushRemoteUrls({
        workspace:project,config,context:observationContext,remote,
        options:gitOperationOptions(observationContext,30000),...scope,
        gitStamp,verify:() => verify(observationContext.signal)
      }));
    };
    if (phase === 'urls') {
      check(keys === 2 && query.step === 'pushUrls' && query.remote === remote);
      offered = await pushUrls();
      verify(signal);
      phase = inputBranch === null ? 'branch' : 'head';
      branch = inputBranch;
      return offered.map(url => ({startsWithDash:url.startsWith('-'),
        control:Array.from(url,c => c.charCodeAt(0)).some(n => n < 32 || n === 127),
        explicitHelper:/^[A-Za-z][A-Za-z0-9+.-]*::/.test(url)}));
    }
    const readRef = probe => {
      if (fixedDebianPush) check(readPushReference === executePushReference);
      return readPushReference({
        workspace:project,config,context:ctx,probe,
        options:gitOperationOptions(ctx,probe === 'branch' ? 30000 : 60000),...scope,
        gitStamp,verify:() => verify(signal)
      });
    };
    if (phase === 'branch') {
      check(keys === 1 && query.step === 'pushCurrentBranch');
      branch = normalized(await currentGitBranch(project,config,ctx,() => readRef('branch')));
      verify(signal);
      phase = 'head';
      return branch.toWellFormed();
    }
    if (phase === 'head') {
      check(keys === 1 && query.step === 'pushHead');
      const head = await resolveCommitHead(project,config,ctx,() => readRef('head'));
      verify(signal);
      phase = 'execute';
      return head;
    }
    check(phase === 'execute' && keys === 5 && query.step === 'pushExecute'
      && query.remote === remote && typeof branch === 'string' && query.branch === branch.toWellFormed()
      && query.dryRun === dryRun && query.setUpstream === setUpstream);
    const checkRemote = async beforeGoSignal => {
      const active = beforeGoSignal ? AbortSignal.any([signal,beforeGoSignal]) : signal;
      verify(active);
      const current = await pushUrls({...ctx,signal:active});
      check(current.length > 0 && current.length === offered.length && current.every((url, i) => url === offered[i]));
      verify(active);
    };
    await checkRemote();
    const options = gitOperationOptions(ctx,clampNumber(args.timeoutMs,1000,240000,120000));
    phase = 'running';
    push = await runPushEffect({
      workspace:project,config,context:ctx,options,remote:query.remote,branch:query.branch,
      dryRun:query.dryRun,setUpstream:query.setUpstream,...scope,gitStamp,
      verify:() => verify(signal),beforeGo:checkRemote,markAttempted:() => { attempted = true; }
    });
    verify(signal);
    phase = 'done';
    return {executed:push.executed === true,exitCode:push.exitCode ?? null,timedOut:Boolean(push.timedOut),
      cancelled:Boolean(push.cancelled),spawnError:Boolean(push.spawnError),
      terminationConfirmed:push.terminationConfirmed !== false,outputFinalizationTimedOut:Boolean(push.outputFinalizationTimedOut)};
  }
  return {
    alias,workId,gitMutationScope:'push',
    get finishedGitMutation() { return phase === 'done'; },
    observe,failure,
    finish(body) {
      check(phase === 'done' && Object.keys(body).length === 7 && body.workspace === alias
        && body.remote === (inputRemote ?? 'origin') && body.branch === branch.toWellFormed()
        && body.dryRun === dryRun && body.setUpstream === setUpstream
        && body.push === null && typeof body.ok === 'boolean');
      body.branch = branch;
      const summary = summarizeCommand(push);
      for (const key of ['stdout','stderr','error','spawnError']) {
        if (typeof summary[key] === 'string') summary[key] = safeOutput(summary[key]);
      }
      body.push = summary;
      return body;
    }
  };
}

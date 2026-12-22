// Selected registration only. Rust drives the finite transaction. Keep the
// authenticated process runner, path policy, index lock and opaque command
// records in this host. No Git argv or file name is accepted from the child.
import fs from 'node:fs';
import { beginGitIndexTransaction } from '../repo/gitIndexTransaction.ts';
import { INTERNAL_STATUS_MAX_BYTES } from '../repo/gitStatus.js';
import { readCommitGitObservation } from '../repo/gitObservation.js';
import { runProcess, runReadOnlyProcess, summarizeCommand } from '../process.js';
import { gitFileStamp } from './installedEditPatch.js';
import { isSecretPath } from '../safety.js';
import { invokeInstalledCommit } from './installedRustActions.ts';
import { INSTALLED_READ_OWNER } from './installedReadOwnership.js';
import { executeCommitCommand, executeCommitWorktree, pushGitDescriptorIdentity } from './installedExec.js';

// The installed package owns this role. It is not request or profile data.
const fixedDebianCommit = INSTALLED_READ_OWNER === 'linux-x64-deb-rust';

function check(condition) {
  if (!condition) throw Object.assign(new Error('Local commit unavailable.'),
    {code:'PUBLISH_COMMIT_UNAVAILABLE', retryable:false});
}
const detail = error => error instanceof Error ? error.message : String(error);

export async function commit(project, config, args, context, ops) {
  const registration = await import('../repo/publicCommit.js');
  check(registration.commit === commit);
  let live;
  try {
    return await invokeInstalledCommit(config, project, args, context, (workId, authorize) => {
      live = commitTurn(project, config, args, context, ops, workId, authorize);
      return live;
    });
  } catch (error) {
    throw live ? live.failure(error) : error;
  } finally {
    // The callback drains every in-flight host operation before returning.
    // Normally the acknowledged close above has already released the index.
    live?.dispose();
  }
}

function commitTurn(project, config, args, context, ops, workId, authorize) {
  const {commitInput, normalizeGitPath, assertWorkspaceRepositoryRoot, gitOperationOptions,
    completeGitCommand, completeStagedPaths, clampNumber, resolveCommitHead, workspaceGitStatus} = ops;
  const alias = project.alias;
  let phase = 'open', root, pin, input, transaction, retained = false, disposed = false;
  let scope, gitIdentity;
  const gitStamp = (git, stamp) => {
    if (!gitIdentity) gitIdentity = [git,stamp];
    return gitIdentity[0] === git && gitIdentity[1] === stamp;
  };
  let requested, selected, resultPaths, mixed, dirty, denied, sensitive, approvedMask;
  let attempted = false, applied = false, published = false, verifiedHead, indexError, afterError;
  const facts = {};
  const verify = signal => {
    signal.throwIfAborted();
    authorize();
    const st = fs.statSync(project.path,{bigint:true});
    check(st.isDirectory() && st.dev === pin.dev && st.ino === pin.ino
      && root === fs.realpathSync.native(project.path));
  };
  const observeStatus = options => {
    if (!fixedDebianCommit) return workspaceGitStatus(project,config,options);
    return workspaceGitStatus(project,config,options,(cwd,_config,probe) =>
      readCommitGitObservation(cwd,probe,({signal,timeout,maxOutputBytes,paths}) => {
        verify(signal);
        return executeCommitCommand({workspace:project,config,
          context:{...context,signal,deadlineAtMs:options.deadlineAtMs},
          verb:paths ? 'status-exact' : 'status',paths:paths ?? [],message:null,index:null,gitStamp,
          ...scope,verify:() => verify(signal),
          options:{signal,timeout,maxOutputBytes,preserveOutputWhitespace:true}});
      }));
  };
  function failure(error) {
    if (!attempted && error?.code === 'PUBLISH_COMMIT_NOT_WORKTREE') {
      return new Error("Workspace '" + alias + "' is not a git work tree.");
    }
    if (!attempted) return error;
    const cause = Object.assign(new Error(applied
      ? 'Commit succeeded, but its receipt could not be finalized. Reconcile the index and HEAD; do not retry.'
      : 'Commit outcome could not be verified. Do not retry without reconciling HEAD and the retained index.'),
    {code:'PUBLISH_COMMIT_OUTCOME_UNKNOWN',retryable:false,mutationEffect:applied ? 'applied' : 'unknown'});
    if (applied) cause.handlerResult = {ok:false,workspace:alias,committed:true,mutationEffect:'applied',
      commit:facts.commit,paths:resultPaths,indexReconciled:published,
      ...(verifiedHead ? {head:verifiedHead} : {}),error:cause.message};
    return cause;
  }
  function dispose() {
    if (transaction && !disposed && !retained) {
      disposed = true;
      try { transaction.dispose(); }
      catch (error) { throw failure(error); }
    }
  }
  function observeTermination(value) {
    if (value?.terminationConfirmed === false) retained = true;
    return value;
  }
  async function exchange(query, signal) {
    check(query && typeof query === 'object' && !Array.isArray(query));
    const keys = Object.keys(query).length;
    if (query.step === 'open') {
      check(keys === 6 && phase === 'open' && query.alias === alias && query.workId === workId);
      root = query.root;
      pin = fs.statSync(project.path,{bigint:true});
      verify(signal);
      scope = {coordinator:query.coordinator,clearRevision:query.clearRevision,rootIdentity:pushGitDescriptorIdentity(pin)};
      input = await commitInput(project,config,args,{...context,signal},ctx => executeCommitWorktree({
        workspace:project,config,context:ctx,options:gitOperationOptions(ctx,30000),...scope,
        ...(fixedDebianCommit ? {gitStamp} : {})
      }),observeStatus);
      verify(signal);
      check(input.hasTaskOwnedScope === Boolean(workId) && (!workId || args._taskId === workId));
      const {statusBefore,hasTaskOwnedScope,explicitPaths,addAll,dryRun} = input;
      facts.statusBefore = statusBefore;
      requested = input.paths;
      dirty = new Set(statusBefore.changedFiles || []);
      mixed = new Set((Array.isArray(args._taskConflictingPaths) ? args._taskConflictingPaths : []).map(normalizeGitPath).filter(Boolean));
      phase = 'select';
      return {admission:input.repositoryAdmission,observed:statusBefore.ok === true,
        opaque:statusBefore.statusEntries?.some(row => row.opaqueDirectory) === true,
        task:hasTaskOwnedScope,explicit:explicitPaths,addAll,dryRun,
        flags:requested.map(name => (dirty.has(name) ? 1 : 0) + (mixed.has(name) ? 2 : 0)).join('')};
    }
    check(input && phase !== 'closed');
    verify(signal);
    const {statusBefore,hasTaskOwnedScope,explicitPaths,addAll,dryRun,authorization} = input;
    const ctx = {...input.context,signal};
    const runFixed = (verb,{timeout=60000,paths=[],message=null,index=null,maxOutputBytes,preserveOutputWhitespace,onGo}={}) => {
      verify(signal);
      return executeCommitCommand({workspace:project,config,context:ctx,verb,paths,message,index,gitStamp,onGo,
        ...scope,verify:() => verify(signal),
        options:{...gitOperationOptions(ctx,timeout),maxOutputBytes,preserveOutputWhitespace}});
    };
    if (query.step === 'select') {
      check(phase === 'select' && keys === 3 && query.addAll === addAll && statusBefore.ok === true
        && typeof query.mask === 'string' && query.mask.length === requested.length);
      // Never let even a faulty selector widen an explicit path grant, use
      // add -A for an empty selection or combine mixed implicit ownership.
      approvedMask = query.mask;
      for (const [i,name] of requested.entries()) {
        check(approvedMask[i] === (!hasTaskOwnedScope || dirty.has(name) ? '1' : '0'));
      }
      selected = requested.filter((_,i) => approvedMask[i] === '1');
      if (addAll) {
        check(!explicitPaths && !selected.length && !statusBefore.statusEntries.some(row => row.opaqueDirectory));
        if (fixedDebianCommit) {
          await assertWorkspaceRepositoryRoot(project,config,ctx,() => runFixed('repository-root',
            {timeout:30000,maxOutputBytes:16384,preserveOutputWhitespace:true}));
        } else {
          await assertWorkspaceRepositoryRoot(project,config,ctx);
        }
        resultPaths = [...new Set((statusBefore.changedFiles || []).map(normalizeGitPath).filter(Boolean))];
      } else {
        check(selected.length && (explicitPaths || hasTaskOwnedScope && selected.every(name => !mixed.has(name))));
        resultPaths = selected;
      }
      phase = dryRun ? 'done' : 'add';
      return true;
    }
    check(keys === 1);
    if (query.step === 'close') {
      check(!attempted || phase === 'done');
      const unchanged = transaction && !applied ? transaction.unchanged() : null;
      dispose();
      phase = 'closed';
      return unchanged;
    }
    check(query.step === phase && !dryRun && selected && resultPaths);
    const literal = fixedDebianCommit ? null : selected.map(path => ':(literal)' + path);
    // npm retains its prior local Git launch and processEnvironment.allow.
    // These two functions cannot act as an error fallback on Debian.
    const legacyLimits = timeout => ({cwd:project.path,...gitOperationOptions(ctx,timeout),env:transaction.env});
    const legacyMutation = async (argv,timeout=60000) => {
      check(!fixedDebianCommit);
      verify(signal);
      const options = legacyLimits(timeout);
      if (argv[0] === 'commit') attempted = true;
      return observeTermination(await runProcess('git',argv,options,config));
    };
    const legacyStaged = async () => {
      check(!fixedDebianCommit);
      return observeTermination(await runReadOnlyProcess('git',
        ['diff','--cached','--name-only','-z',...(selected.length ? ['--',...literal] : [])],
        {...legacyLimits(60000),preserveOutputWhitespace:true,maxOutputBytes:INTERNAL_STATUS_MAX_BYTES},config));
    };
    const transactionCommand = async (verb,options={}) => {
      check(fixedDebianCommit);
      verify(signal);
      const index = transaction.commandIndex(gitFileStamp);
      try {
        // Only an attempted authenticated Go can make a record uncertain.
        // The fixed carrier calls this synchronously before its Go write.
        const onGo = verb === 'record' ? () => { attempted = true; } : undefined;
        const result = observeTermination(await runFixed(verb,{paths:selected,index,...options,onGo}));
        // A possibly recorded commit must retain its alternate index even
        // when a late or lost control frame leaves the process group drained.
        if (verb === 'record') {
          if (result.receiptMissing) retained = true;
          if (result.executed === false) attempted = false;
        }
        return result;
      } catch (error) {
        if (verb !== 'record' || (attempted && error?.executed !== false)) throw error;
        // No Go was issued, or the matched receiver proved pre-effect refusal.
        attempted = false;
        return {executed:false,exitCode:-1,commandSucceeded:false,error:error.message};
      }
    };
    const staged = () => fixedDebianCommit ? transactionCommand('staged',
      {preserveOutputWhitespace:true,maxOutputBytes:INTERNAL_STATUS_MAX_BYTES}) : legacyStaged();
    if (phase === 'add') {
      const options = gitOperationOptions(ctx,30000);
      transaction = await beginGitIndexTransaction(project.path,config,fixedDebianCommit
        ? {...options,readLocation:timeout => runFixed('index-location',
          {timeout,maxOutputBytes:16384,preserveOutputWhitespace:true})}
        : options);
      const add = await (fixedDebianCommit ? transactionCommand('add')
        : legacyMutation(addAll ? ['add','-A'] : ['add','--',...literal]));
      if (!completeGitCommand(add)) {
        facts.add = summarizeCommand(add);
        phase = 'done';
        return false;
      }
      phase = 'staged';
      return true;
    }
    if (phase === 'staged') {
      const result = await staged();
      let files;
      try { files = completeStagedPaths(result); }
      catch {
        facts.stagedObservation = summarizeCommand(result);
        phase = 'done';
        return {complete:false,unauthorized:false,unchanged:false};
      }
      sensitive = files.filter(path => isSecretPath(path));
      denied = sensitive.filter(path => !authorization.authorizedPaths.has(path));
      const unchanged = transaction.unchanged();
      phase = denied.length || !unchanged ? 'done' : 'record';
      return {complete:true,unauthorized:denied.length > 0,unchanged};
    }
    if (phase === 'record') {
      check(!attempted && denied.length === 0 && transaction.unchanged());
      const timeout = clampNumber(args.timeoutMs,1000,86400000,120000);
      const result = await (fixedDebianCommit ? transactionCommand('record',{message:input.message,timeout})
        : legacyMutation(['commit',...(selected.length ? ['--only'] : []),'-m',input.message,
          ...(selected.length ? ['--',...literal] : [])],timeout));
      applied = completeGitCommand(result);
      facts.commit = summarizeCommand(result);
      phase = applied ? 'head' : 'done';
      return {complete:applied,notExecuted:result.executed === false};
    }
    if (phase === 'head') {
      verifiedHead = fixedDebianCommit ? await resolveCommitHead(project,config,ctx,
        () => runFixed('verify-head',{maxOutputBytes:4096})) : await resolveCommitHead(project,config,ctx);
      phase = addAll ? 'publish' : 'reconcile';
      return Boolean(verifiedHead);
    }
    if (phase === 'reconcile' || phase === 'publish') {
      try {
        if (phase === 'reconcile') {
          const reset = await (fixedDebianCommit ? transactionCommand('reset-selected')
            : legacyMutation(['reset','--quiet','HEAD','--',...literal]));
          if (!completeGitCommand(reset)) throw new Error('the private index could not be reconciled for committed paths.');
          verify(signal);
          if (completeStagedPaths(await staged()).length) throw new Error('committed paths still differ in the private index.');
          phase = 'publish';
        } else {
          verify(signal);
          transaction.publish();
          published = true;
          phase = 'after';
        }
        return true;
      } catch (error) {
        observeTermination(error);
        indexError = detail(error);
        phase = 'after';
        return false;
      }
    }
    check(phase === 'after' && applied);
    phase = 'done';
    try {
      facts.statusAfter = await observeStatus({maxBytes:args.maxBytes,signal,deadlineAtMs:ctx.deadlineAtMs});
      return true;
    } catch (error) {
      observeTermination(error);
      afterError = detail(error);
      return false;
    }
  }
  return {
    alias,workId,gitMutationScope:'commit',
    get finishedGitMutation() { return phase === 'closed'; },
    async observe(query, signal) {
      try {
        const value = await exchange(query,signal);
        verify(signal);
        return value;
      } catch (error) {
        observeTermination(error);
        if (attempted && !applied && !facts.commit) retained = true;
        throw error;
      }
    },
    failure,dispose,
    finish(body) {
      check(phase === 'closed' && body.workspace === alias && body.addAll === input.addAll
        && typeof body.ok === 'boolean' && typeof body.paths === 'string'
        && body.message === null && body.statusBefore === null && Boolean(body.committed) === applied
        && Boolean(body.indexReconciled) === published && (!body.ok || (input.dryRun
          ? approvedMask !== undefined && body.dryRun === true && !attempted && body.mutationEffect === 'none'
          : applied && published && verifiedHead && body.mutationEffect === 'applied')));
      check(Object.keys(body).every(k => ['ok','workspace','message','statusBefore','addAll','paths','error',
        'dryRun','mutationEffect','committed','indexReconciled','indexRestored','indexPreserved',
        'head','statusAfter','commit','stagedObservation','add','secretStagedFiles',
        'unauthorizedSecretPaths','conflictPaths'].includes(k)));
      if (approvedMask !== undefined) check(approvedMask === body.paths);
      body.paths = resultPaths ?? requested.filter((_,i) => body.paths[i] === '1');
      body.message = input.message;
      for (const [k,v] of Object.entries(facts)) { check(body[k] === null); body[k] = v; }
      if (Object.hasOwn(body,'head')) { check(verifiedHead && body.head === null); body.head = verifiedHead; }
      if (Object.hasOwn(body,'conflictPaths')) body.conflictPaths = body.paths.filter(name => mixed.has(name));
      if (Object.hasOwn(body,'secretStagedFiles')) {
        check(denied?.length);
        body.secretStagedFiles = sensitive;
        body.unauthorizedSecretPaths = denied;
      }
      if (body.error) body.error = body.error.replace(/\{(conflicts|unauthorized|index|bookkeeping)\}/g,
        (_,key) => ({conflicts:body.conflictPaths?.join(', '),unauthorized:denied?.join(', '),
          index:indexError,bookkeeping:afterError})[key]);
      if ((body.dryRun || body.statusAfter) && input.authorization.metadata) body.sensitiveAuthorization = input.authorization.metadata;
      return body;
    }
  };
}

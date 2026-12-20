// Selected registration only. Rust drives the finite transaction. Keep the
// authenticated process runner, path policy, index lock and opaque command
// records in this host. No Git argv or file name is accepted from the child.
import fs from 'node:fs';
import { beginGitIndexTransaction } from '../repo/gitIndexTransaction.ts';
import { INTERNAL_STATUS_MAX_BYTES } from '../repo/gitStatus.js';
import { runProcess, runReadOnlyProcess, summarizeCommand } from '../process.js';
import { isSecretPath } from '../safety.js';
import { invokeInstalledCommit } from './installedRustActions.ts';
import { executeCommitWorktree, pushGitDescriptorIdentity } from './installedExec.js';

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
      input = await commitInput(project,config,args,{...context,signal},ctx => executeCommitWorktree({
        workspace:project,config,context:ctx,options:gitOperationOptions(ctx,30000),
        coordinator:query.coordinator,clearRevision:query.clearRevision,rootIdentity:pushGitDescriptorIdentity(pin)
      }));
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
        await assertWorkspaceRepositoryRoot(project,config,ctx);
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
    const literal = selected.map(path => ':(literal)' + path);
    const limits = (timeout) => ({cwd:project.path,...gitOperationOptions(ctx,timeout),env:transaction.env});
    const mutation = async (argv,timeout = 60000) => {
      verify(signal);
      const options = limits(timeout);
      if (argv[0] === 'commit') attempted = true;
      return observeTermination(await runProcess('git',argv,options,config));
    };
    const staged = async () => observeTermination(await runReadOnlyProcess('git',
      ['diff','--cached','--name-only','-z',...(selected.length ? ['--',...literal] : [])],
      {...limits(60000),preserveOutputWhitespace:true,maxOutputBytes:INTERNAL_STATUS_MAX_BYTES},config));
    if (phase === 'add') {
      transaction = await beginGitIndexTransaction(project.path,config,gitOperationOptions(ctx,30000));
      const add = await mutation(addAll ? ['add','-A'] : ['add','--',...literal]);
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
      const result = await mutation(['commit',...(selected.length ? ['--only'] : []),'-m',input.message,
        ...(selected.length ? ['--',...literal] : [])],clampNumber(args.timeoutMs,1000,86400000,120000));
      applied = completeGitCommand(result);
      facts.commit = summarizeCommand(result);
      phase = applied ? 'head' : 'done';
      return {complete:applied,notExecuted:result.executed === false};
    }
    if (phase === 'head') {
      verifiedHead = await resolveCommitHead(project,config,ctx);
      phase = addAll ? 'publish' : 'reconcile';
      return Boolean(verifiedHead);
    }
    if (phase === 'reconcile' || phase === 'publish') {
      try {
        if (phase === 'reconcile') {
          const reset = await mutation(['reset','--quiet','HEAD','--',...literal]);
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
      facts.statusAfter = await workspaceGitStatus(project,config,
        {maxBytes:args.maxBytes,signal,deadlineAtMs:ctx.deadlineAtMs});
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

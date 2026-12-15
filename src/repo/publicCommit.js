// Only unselected packages retain this coordinator. Normal Linux packages
// replace the entire module with the canonical Commit registration.
import { beginGitIndexTransaction } from './gitIndexTransaction.ts';
import { runProcess, runReadOnlyProcess, summarizeCommand } from '../process.js';
import { isSecretPath } from '../safety.js';
import { INTERNAL_STATUS_MAX_BYTES } from './gitStatus.js';

export async function commit(workspace, config, args, context, ops) {
  const {normalizeGitPath, assertWorkspaceRepositoryRoot, gitOperationOptions, completeGitCommand,
    completeStagedPaths, clampNumber, resolveCommitHead, workspaceGitStatus} = ops;
  const input = await ops.commitInput(workspace, config, args, context);
  const {message, dryRun, authorization, hasTaskOwnedScope, explicitPaths, addAll, statusBefore} = input;
  let {paths} = input;
  context = input.context;
  if (!statusBefore.ok) {
    return { ok: false, workspace: workspace.alias, message, addAll, paths: [], statusBefore,
      error: 'Git observation did not establish the selected file state. No files were staged or committed.' };
  }

  if (addAll && statusBefore.statusEntries.some(entry => entry.opaqueDirectory)) {
    return { ok: false, workspace: workspace.alias, message, addAll, paths: [], statusBefore,
      error: 'Untracked directories have incomplete file ownership. Select explicit file paths to commit.' };
  }
  if (addAll && explicitPaths) {
    return {
      ok: false,
      workspace: workspace.alias,
      message,
      addAll,
      paths: [],
      statusBefore,
      error: 'relai_publish commit cannot combine addAll:true with explicit paths. Use addAll:true for the whole visible workspace or omit addAll for a scoped commit.'
    };
  }
  if (hasTaskOwnedScope && !addAll) {
    const dirtySet = new Set(statusBefore.changedFiles || []);
    paths = paths.filter(file => dirtySet.has(file));
    if (!explicitPaths) {
      const conflictSet = new Set((Array.isArray(args._taskConflictingPaths) ? args._taskConflictingPaths : [])
        .map((item) => normalizeGitPath(item))
        .filter(Boolean));
      const conflictPaths = paths.filter(file => conflictSet.has(file));
      if (conflictPaths.length) {
        return {
          ok: false,
          workspace: workspace.alias,
          message,
          addAll: false,
          paths,
          conflictPaths,
          statusBefore,
          error: `Task-owned commit is ambiguous because these paths also contain ambient or other-task work: ${conflictPaths.join(', ')}. Rel.AI preserved the working tree and refused to combine ownership implicitly.`
        };
      }
    }
  }
  const resultPaths = addAll
    ? [...new Set((statusBefore.changedFiles || []).map(item => normalizeGitPath(item)).filter(Boolean))]
    : paths;
  if (!addAll && paths.length === 0) {
    return {
      ok: false,
      workspace: workspace.alias,
      message,
      addAll,
      paths,
      statusBefore,
      error: explicitPaths
        ? 'None of the explicitly selected paths have changes to commit.'
        : hasTaskOwnedScope
          ? 'No task-owned changed paths are available to commit. Rel.AI will not fall back to committing unrelated workspace changes.'
          : 'No commit paths were selected. Pass explicit paths or addAll:true.'
    };
  }
  if (addAll) await assertWorkspaceRepositoryRoot(workspace, config, context);
  if (dryRun) {
    return {
      mutationEffect: 'none',
      ok: true,
      workspace: workspace.alias,
      dryRun: true,
      message,
      addAll,
      paths: resultPaths,
      ...(authorization.metadata ? { sensitiveAuthorization: authorization.metadata } : {}),
      statusBefore
    };
  }
  const transaction = await beginGitIndexTransaction(workspace.path, config, gitOperationOptions(context, 30000));
  let retainTransaction = false;
  let committedResult = null;
  let indexReconciled = false;
  let verifiedHead = '';
  let commitAttempted = false;
  function disposeAfterCommit() {
    // An unconfirmed child may still be using its index. Retain both files and
    // the normal Git lock rather than deleting state underneath that process.
    if (!retainTransaction) {
      try { transaction.dispose(); }
      catch (error) {
        if (committedResult) Object.assign(error, { handlerResult: { ok: false, workspace: workspace.alias, committed: true, mutationEffect: 'applied', commit: committedResult, paths: resultPaths, indexReconciled, ...(verifiedHead ? { head: verifiedHead } : {}), error: 'Commit succeeded, but transaction cleanup failed.' } });
        throw error;
      }
    }
  }
  const runIndexMutation = async (argv, timeout = 60000) => {
    const options = gitOperationOptions(context, timeout);
    if (argv[0] === 'commit') commitAttempted = true;
    const result = await runProcess('git', argv,
      { cwd: workspace.path, ...options, env: transaction.env }, config);
    if (result.terminationConfirmed === false) retainTransaction = true;
    return result;
  };
  const refuse = (error, extra = {}) => ({
    ok: false, workspace: workspace.alias, message, addAll, paths: resultPaths,
    statusBefore, indexRestored: transaction.unchanged(), indexPreserved: transaction.unchanged(),
    error, ...extra
  });
  try {
    const add = await runIndexMutation(paths.length
      ? ['add', '--', ...paths.map(file => `:(literal)${file}`)]
      : ['add', '-A']);
    if (!completeGitCommand(add)) {
      return refuse('Git staging failed. The visible index was not replaced.', { add: summarizeCommand(add) });
    }

    // This is mandatory publication evidence. Preserve exact NUL paths, and
    // refuse every failed, cancelled, timed-out or truncated observation.
    const staged = await runReadOnlyProcess('git',
      ['diff', '--cached', '--name-only', '-z', ...(paths.length ? ['--', ...paths.map(file => `:(literal)${file}`)] : [])],
      { cwd: workspace.path, ...gitOperationOptions(context), env: transaction.env,
        preserveOutputWhitespace: true, maxOutputBytes: INTERNAL_STATUS_MAX_BYTES }, config);
    if (staged.terminationConfirmed === false) retainTransaction = true;
    let stagedPaths;
    try { stagedPaths = completeStagedPaths(staged); }
    catch (error) {
      return refuse(error instanceof Error ? error.message : String(error), { stagedObservation: summarizeCommand(staged) });
    }
    const secretStaged = stagedPaths.filter(file => isSecretPath(file));
    const unauthorizedSecretPaths = secretStaged.filter(file => !authorization.authorizedPaths.has(file));
    if (unauthorizedSecretPaths.length) {
      return refuse(`Refusing to commit sensitive paths without matching commit authorization: ${unauthorizedSecretPaths.join(', ')}. The visible index was preserved.`,
        { secretStagedFiles: secretStaged, unauthorizedSecretPaths });
    }
    if (!transaction.unchanged()) return refuse('The visible Git index changed outside this transaction; refusing to commit.');
    const commit = await runIndexMutation(
      ['commit', ...(paths.length ? ['--only'] : []), '-m', message,
        ...(paths.length ? ['--', ...paths.map(file => `:(literal)${file}`)] : [])],
      clampNumber(args.timeoutMs, 1000, 86400000, 120000));
    if (!completeGitCommand(commit)) {
      return refuse('Git commit did not complete successfully. The visible index was not replaced.', { mutationEffect: commit.executed === false ? 'none' : 'unknown', commit: summarizeCommand(commit) });
    }
    committedResult = summarizeCommand(commit);
    const head = await resolveCommitHead(workspace, config, context);
    verifiedHead = head;
    let indexError = '';
    try {
      if (paths.length) {
        const normalizeIndex = await runIndexMutation(['reset', '--quiet', 'HEAD', '--', ...paths.map(file => `:(literal)${file}`)]);
        if (!completeGitCommand(normalizeIndex)) throw new Error('the private index could not be reconciled for committed paths.');
        const selected = await runReadOnlyProcess('git',
          ['diff', '--cached', '--name-only', '-z', '--', ...paths.map(file => `:(literal)${file}`)],
          { cwd: workspace.path, ...gitOperationOptions(context), env: transaction.env, preserveOutputWhitespace: true, maxOutputBytes: INTERNAL_STATUS_MAX_BYTES }, config);
        if (selected.terminationConfirmed === false) retainTransaction = true;
        if (completeStagedPaths(selected).length) throw new Error('committed paths still differ in the private index.');
      }
      context.signal?.throwIfAborted?.();
      transaction.publish();
      indexReconciled = true;
    }
    catch (error) {
      if (error.terminationConfirmed === false) retainTransaction = true;
      indexError = error instanceof Error ? error.message : String(error);
    }
    const statusAfter = await workspaceGitStatus(workspace, config, { maxBytes: args.maxBytes, signal: context.signal, deadlineAtMs: context.deadlineAtMs });
    return {
      ok: !indexError && Boolean(head), workspace: workspace.alias, message, addAll, paths: resultPaths,
      ...(authorization.metadata ? { sensitiveAuthorization: authorization.metadata } : {}),
      commit: committedResult, committed: true, mutationEffect: 'applied', ...(head ? { head } : {}),
      statusBefore, statusAfter,
      indexReconciled,
      ...(indexError ? { error: 'Commit succeeded, but ' + indexError } : {}),
      ...(!head ? { error: 'Commit succeeded, but the resulting HEAD could not be verified.' } : {})
    };
  } catch (error) {
    if (error.terminationConfirmed === false) retainTransaction = true;
    if (committedResult) {
      return {
        ok: false, workspace: workspace.alias, message, addAll, paths: resultPaths,
        committed: true, mutationEffect: 'applied', commit: committedResult,
        ...(verifiedHead ? { head: verifiedHead } : {}), statusBefore, indexReconciled,
        error: 'Commit succeeded, but later bookkeeping did not complete: ' + (error instanceof Error ? error.message : String(error))
      };
    }
    if (commitAttempted) {
      retainTransaction = true;
      return { ok: false, workspace: workspace.alias, message, addAll, paths: resultPaths, statusBefore, mutationEffect: 'unknown', error: 'Commit outcome could not be verified. Do not retry without reconciling HEAD and the retained index.' };
    }
    throw error;
  } finally {
    disposeAfterCommit();
  }
}

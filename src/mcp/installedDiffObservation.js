// Constrained OS adapter for the existing admitted Changes handler. The
// installed action chooses ordinals, never Git switches, commands, roots or
// arbitrary files. No final Diff, display fragment or review digest is accepted.
import fs from 'node:fs';
import { readExactGitObservations, readGitObservation } from '../repo/gitObservation.js';
import { classifyStatusOwnership } from '../repo/gitOps.js';
import { runReadOnlyProcess } from '../process.js';
import { isSecretPath, resolveSafePath } from '../safety.js';
import { observeRedactedGitKeys } from '../bridge/sensitiveReview.js';
import { normalizePaths } from '../bridge/reviewDiff.js';
import { clampNumber } from '../bridge/limits.js';

function requireFact(condition) {
  if (!condition) throw Object.assign(new Error('Diff observation unavailable.'),
    {code:'REVIEW_DIFF_UNAVAILABLE',retryable:false});
}

function readPrefix(project,label,limit) {
  let descriptor;
  try {
    const safe = resolveSafePath(project.path,label,{operation:'review'});
    if (safe.relativePath !== label) return null;
    descriptor = fs.openSync(safe.absolutePath,'r');
    const stat = fs.fstatSync(descriptor);
    if (!stat.isFile()) return null;
    const data = Buffer.alloc(Math.min(stat.size,limit));
    let count = 0;
    while (count < data.length) {
      const n = fs.readSync(descriptor,data,count,data.length-count,count);
      if (!n) break;
      count += n;
    }
    return {bytes:data.subarray(0,count).toString('base64'), incomplete:count < stat.size};
  } catch {
    return null;
  } finally {
    if (descriptor !== undefined) fs.closeSync(descriptor);
  }
}

export function diffObservation(config,project,args,workId,authorize) {
  const scope = args.scope === 'workspace' || !workId ? 'workspace' : 'task';
  const taskPaths = scope === 'task' ? args._taskOwnedPaths : null;
  requireFact(scope !== 'task' || Array.isArray(taskPaths));
  const owned = taskPaths && normalizePaths(taskPaths);
  const permitted = owned && new Set(owned);
  const staged = args.staged === true;
  const redacted = args.redactSensitive === true;
  const maxOutputBytes = clampNumber(args.maxBytes,1000,5*1024*1024,1024*1024);
  const prefixIndices = new Set();
  let phase = 'status', root, filter, ownership, entries;
  const allowed = new Set();

  async function status(signal) {
    filter = args.path ? resolveSafePath(project.path,args.path,{
      operation:redacted ? 'review-redacted' : 'review'
    }).relativePath : null;
    if (filter && permitted && !permitted.has(filter)) {
      throw new Error("Path '" + filter + "' is outside the task-owned review scope. Pass scope:'workspace' to explicitly widen this review.");
    }
    const exact = filter ? [filter] : owned;
    const stat = exact?.length ? await readExactGitObservations(project.path,config,exact,{signal})
      : await readGitObservation(project.path,config,{signal});
    requireFact(stat.exitCode === 0 && !stat.stdoutTruncated);
    ownership = classifyStatusOwnership(project,config,stat.stdout || '');
    let inventory = stat;
    if (owned && exact?.length) {
      try { inventory = await readGitObservation(project.path,config,{signal}); }
      catch { inventory = null; }
      signal.throwIfAborted();
    }
    const complete = inventory && inventory.exitCode === 0 && !inventory.stdoutTruncated
      && !inventory.cancelled && !inventory.timedOut && inventory.terminationConfirmed !== false;
    const labels = complete ? (inventory === stat ? ownership
      : classifyStatusOwnership(project,config,inventory.stdout || '')).entries : null;
    entries = ownership.entries.map((entry,index) => {
      const label = normalizePaths([entry.path])[0] || '';
      const sensitive = isSecretPath(label) || isSecretPath(entry.path);
      // Only policy-allowed observations may be referenced in later turns.
      if (label && !entry.opaqueDirectory && (!filter || label === filter) && (!permitted || permitted.has(label))) {
        allowed.add(index);
      }
      return {entry,label,sensitive};
    });
    return {
      entries, filter, branchRaw:ownership.branchRaw, branch:ownership.branch,
      aheadBehind:ownership.aheadBehind, baselineSource:ownership.baselineSource,
      taskPaths:owned, mixed:normalizePaths(args._mixedOwnershipPaths || []),
      uncertain:args._scopeUncertain === true,
      inventory:labels && normalizePaths(labels.filter(entry => !entry.opaqueDirectory).map(entry => entry.path)),
      decimal:String(maxOutputBytes)
    };
  }

  function selected(indices,sensitive) {
    requireFact(Array.isArray(indices) && indices.length <= allowed.size && new Set(indices).size === indices.length);
    return indices.map(index => {
      requireFact(allowed.has(index) && entries[index].sensitive === sensitive);
      return entries[index].label;
    });
  }

  async function observe(input,signal) {
    const count = Object.keys(input).length;
    if (phase === 'status') {
      requireFact(input.step === 'status' && count === 8 && input.workspace === project.alias
        && input.workId === workId && input.scope === scope && input.staged === staged
        && input.redacted === redacted && input.path === (args.path || null));
      phase = 'tracked';
      return status(signal);
    }
    if (phase === 'tracked') {
      requireFact(input.step === 'tracked' && count === 3
        && input.full === (!owned && !filter && allowed.size === 0));
      const paths = selected(input.indices,false);
      for (const index of input.indices) {
        const {entry,label} = entries[index];
        if (!staged && entry.untracked && entry.path === label) prefixIndices.add(index);
      }
      phase = 'prefix';
      if (!input.full && !paths.length) return {stdout:'',stderr:'',exitCode:0,truncated:false};
      const argv = ['diff',...(staged ? ['--staged'] : [])];
      if (paths.length) argv.push('--',...paths.map(label => ':(literal)' + label));
      const result = await runReadOnlyProcess('git',argv,
        {cwd:project.path,timeout:60000,signal,maxOutputBytes},config);
      return {stdout:result.stdout || '',stderr:result.stderr || '',exitCode:result.exitCode ?? null,
        truncated:result.stdoutTruncated === true || result.stdoutSpillTruncated === true};
    }
    requireFact(phase === 'prefix');
    if (input.step === 'prefix') {
      requireFact(count === 3 && prefixIndices.delete(input.index) && Number.isSafeInteger(input.limit)
        && input.limit >= 0 && input.limit <= Math.floor(maxOutputBytes/2));
      return readPrefix(project,entries[input.index].label,input.limit);
    }
    requireFact(count === 2 && input.step === 'summaries');
    const paths = selected(input.indices,true);
    requireFact(redacted || !paths.length);
    const keys = [];
    for (const file of paths) {
      signal.throwIfAborted();
      keys.push(await observeRedactedGitKeys(project,config,file,ownership,staged,{signal}));
    }
    phase = 'complete';
    return keys;
  }

  return {
    alias:project.alias, workId, scope,
    get finished() { return phase === 'complete'; },
    async observe(input,signal) {
      requireFact(input && typeof input === 'object' && !Array.isArray(input));
      if (phase === 'status') root = input.root;
      const verify = () => {
        signal.throwIfAborted();
        authorize();
        requireFact(root === fs.realpathSync.native(project.path));
      };
      verify();
      const facts = await observe(input,signal);
      verify();
      return facts;
    }
  };
}

// This adapter lives only inside the already authenticated Work turn. It
// provides existing Git/claim observations, path policy and a single fixed
// journal append. Selection, hashing, TTL, plan publication and the response
// belong to the live Rust owner. There is no apply or deletion capability.
import fs from 'node:fs';
import { readTidyFacts } from '../bridge/tidy.js';
import { assertTaskWorkspaceRoot, taskCommitOwnership } from '../taskIntegrity.ts';
import { resolveSafePath } from '../safety.js';
import { appendOperation, readRecentOperations } from '../journal.js';

function requireFact(condition) {
  if (!condition) throw Object.assign(new Error('Tidy Plan observation unavailable.'),
    {code:'TIDY_PLAN_UNAVAILABLE',retryable:false});
}

export function tidyObservation(config,project,workId,authorize) {
  const alias = project.alias;
  const root = project.path;
  let phase = 'inventory', untracked, selected, acknowledged;
  const verify = signal => {
    signal.throwIfAborted();
    authorize();
    requireFact(project.alias === alias && project.path === root && fs.realpathSync.native(root) === root);
  };
  const confirm = () => {
    requireFact(assertTaskWorkspaceRoot(config,workId,project));
    const claims = taskCommitOwnership(config,workId,alias);
    const owned = new Set(claims.ownedFiles), conflicting = new Set(claims.conflictingFiles);
    requireFact(selected.every(label => owned.has(label) && !conflicting.has(label)));
  };
  return {
    alias,workId,planAtRisk:false,
    get finishedTidy() { return phase === 'done' || phase === 'unavailable'; },
    get journalReceipt() { return acknowledged; },
    async observe(input,signal) {
      requireFact(input && typeof input === 'object' && !Array.isArray(input) && input.step === phase
        && input.workspace === alias && input.root === root && input.workId === workId);
      verify(signal);
      if (phase === 'inventory') {
        requireFact(Object.keys(input).length === 4);
        // This is a read turn, so the mutation queue's root check is not
        // automatic. Missing integrity is still a normal no-baseline reply;
        // a present but moved Work must stop before any Git observation.
        assertTaskWorkspaceRoot(config,workId,project);
        phase = 'observing';
        const {ownership,claims,hasTaskIntegrity} = await readTidyFacts(project,config,workId,{signal});
        verify(signal);
        untracked = ownership.untrackedSession;
        phase = hasTaskIntegrity ? 'labels' : 'unavailable';
        return {hasTaskIntegrity,untracked,owned:claims.ownedFiles,conflicting:claims.conflictingFiles};
      }
      if (phase === 'labels') {
        const indices = input.indices;
        requireFact(Object.keys(input).length === 5 && Array.isArray(indices) && indices.length <= 100
          && indices.every((n,i) => Number.isSafeInteger(n) && n >= 0 && n < untracked.length && (!i || n > indices[i-1])));
        selected = indices.map(n => untracked[n]);
        requireFact(new Set(selected).size === selected.length);
        confirm();
        const allowed = selected.map(label => {
          try {
            const ordinary = resolveSafePath(root,label);
            const readable = resolveSafePath(root,label,{operation:'read'});
            return ordinary.relativePath === label && readable.relativePath === label
              && readable.realPath === readable.absolutePath && ordinary.realPath === ordinary.absolutePath;
          } catch { return false; }
        });
        verify(signal);
        phase = 'journal';
        return {allowed};
      }
      const {planId,candidateCount} = input;
      requireFact(phase === 'journal' && Object.keys(input).length === 6
        && typeof planId === 'string' && /^tidy_[a-z0-9]{1,13}_[a-f0-9]{12}$/.test(planId)
        && Number.isSafeInteger(candidateCount) && candidateCount >= 0 && candidateCount <= selected.length);
      // Consume the one write capability even if the writer throws or the
      // postcondition fails. Neither this turn nor the caller can retry it.
      phase = 'appending';
      confirm();
      verify(signal);
      const record = appendOperation(config,project,{id:planId,type:'workspace_tidy_plan',ok:true,paths:[],
        results:[{operation:'workspaceTidyPlan',mode:'session_untracked',candidateCount}]});
      const entries = readRecentOperations(config,project).filter(entry => entry.id === planId);
      requireFact(entries.length === 1 && JSON.stringify(entries[0]) === JSON.stringify(record));
      verify(signal);
      acknowledged = {planId,candidateCount};
      phase = 'done';
      return acknowledged;
    }
  };
}

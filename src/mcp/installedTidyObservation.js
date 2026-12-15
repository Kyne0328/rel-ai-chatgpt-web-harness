// This adapter lives only inside the already authenticated Work turn. It
// provides existing Git/claim observations, path policy and a single fixed
// journal acknowledgement. Rust alone claims and validates the plan, selects
// candidates, verifies hashes and changes files. No host filesystem mutation
// is exposed to the child. Apply requires a separate authenticated WRITE turn.
import fs from 'node:fs';
import { readTidyFacts } from '../bridge/tidy.js';
import { assertTaskWorkspaceRoot, taskCommitOwnership } from '../taskIntegrity.ts';
import { resolveSafePath } from '../safety.js';
import { appendOperation, readRecentOperations } from '../journal.js';

function requireFact(condition) {
  if (!condition) throw Object.assign(new Error('Tidy Plan observation unavailable.'),
    {code:'TIDY_PLAN_UNAVAILABLE',retryable:false});
}

export function tidyObservation(config,project,workId,authorize,runId = null) {
  const applying = runId !== null;
  requireFact(!applying || typeof runId === 'string' && /^tidy_[a-z0-9]{1,13}_[a-f0-9]{12}$/.test(runId));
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
    alias,workId,planAtRisk:false,runId,
    get grantedPaths() { return applying && selected ? [...selected] : []; },
    get finishedTidy() { return phase === 'done' || phase === 'unavailable'; },
    get journalReceipt() { return acknowledged; },
    async observe(input,signal) {
      requireFact(input && typeof input === 'object' && !Array.isArray(input) && input.step === phase
        && input.workspace === alias && input.root === root && input.workId === workId
        && (!applying || input.planId === runId));
      verify(signal);
      if (phase === 'inventory') {
        requireFact(Object.keys(input).length === (applying ? 5 : 4));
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
        requireFact(Object.keys(input).length === (applying ? 6 : 5) && Array.isArray(indices) && indices.length <= 100
          && indices.every((n,i) => Number.isSafeInteger(n) && n >= 0 && n < untracked.length && (applying || !i || n > indices[i-1])));
        selected = indices.map(n => untracked[n]);
        requireFact(new Set(selected).size === selected.length);
        confirm();
        const allowed = selected.map(label => {
          try {
            const ordinary = resolveSafePath(root,label);
            const readable = resolveSafePath(root,label,{operation:'read'});
            const writable = applying ? resolveSafePath(root,label,{operation:'delete'}) : ordinary;
            return writable.relativePath === label && writable.realPath === writable.absolutePath
              && ordinary.relativePath === label && readable.relativePath === label
              && readable.realPath === readable.absolutePath && ordinary.realPath === ordinary.absolutePath;
          } catch { return false; }
        });
        verify(signal);
        phase = applying ? (allowed.every(Boolean) ? 'grant' : 'unavailable') : 'journal';
        return {allowed};
      }
      if (applying) {
        requireFact(Object.keys(input).length === 6 && input.appliedCount === selected.length);
        const receipt = {planId:runId,appliedCount:selected.length};
        if (phase === 'grant') {
          phase = 'checking';
          // Immediately before any mutation, re-check the exact session,
          // Git untracked set, current exclusive claims and deletion policy.
          const facts = await readTidyFacts(project,config,workId,{signal});
          verify(signal);
          confirm();
          const current = new Set(facts.ownership.untrackedSession);
          requireFact(facts.hasTaskIntegrity && selected.every(label => {
            const safe = resolveSafePath(root,label,{operation:'delete'});
            return current.has(label) && safe.relativePath === label && safe.absolutePath === safe.realPath;
          }));
          verify(signal);
          phase = 'applyJournal';
          return receipt;
        }
        requireFact(phase === 'applyJournal');
        phase = 'appending';
        requireFact(assertTaskWorkspaceRoot(config,workId,project));
        const entries = [];
        if (selected.length) entries.push(appendOperation(config,project,{
          type:'workspace_tidy_clear',ok:true,paths:selected,results:[]
        }));
        entries.push(appendOperation(config,project,{id:runId,type:'workspace_tidy_apply',ok:true,paths:selected,
          results:[{operation:'workspaceTidyApply',appliedCount:selected.length}]}));
        const recent = readRecentOperations(config,project);
        requireFact(entries.every(record => recent.filter(item => item.id === record.id && item.type === record.type
          && JSON.stringify(item) === JSON.stringify(record)).length === 1));
        verify(signal);
        acknowledged = receipt;
        phase = 'done';
        return receipt;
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

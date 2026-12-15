// Only the authenticated tracker owns the completion writer, process registry,
// evidence and Goal CAS. A child asks for one observation and, only for a
// workspace terminal path, one drain. Keep all paths and the summary here.
import { principalFingerprint } from './principal.ts';
import { observeTaskHistoryClearRevision } from '../taskHistoryStorage.ts';
import { readTaskHistorySession } from '../taskHistoryStore.ts';
import { resolveWorkspace } from '../config.js';
import { cleanupTaskManagedProcesses } from '../processManager.js';
import { taskOwnedChangedFiles } from '../taskIntegrity.ts';
import { getCurrentTaskAbortSignal, getCurrentToolActivityContext, getToolActivity, taskError } from '../toolActivity.js';
import { assertFallbackCompletionAvailable } from './fallbackExecutions.js';
import {
  normalizeCompletionSummary, requireMatchingTaskContext, readCompletionIntegrity, factualValidationState,
  refreshedCompletionGoal, assertCompletionGoalUnchanged, requiresLoopIteration, requiresGoalEvidence,
  monitoredCompletionResult, finalizeProjectlessTask, finalizeDrainedTask, commitDuplicateCompletion
} from '../tools/completion.js';

function stale() {
  return taskError('NATIVE_WORK_FINISH_UNAVAILABLE', 'The admitted completion is unavailable.');
}

export function installedFinishTurn(config, args, context) {
  const admission = context.requestTaskContext, session = admission?.session;
  const workId = context.taskId, alias = String(session?.workspace || '').trim();
  const owner = principalFingerprint(context.principal);
  const epoch = observeTaskHistoryClearRevision(config);
  const invocation = requireMatchingTaskContext(workId);
  const signal = context.signal || getCurrentTaskAbortSignal();
  const action = args.action === 'complete' ? 'complete' : 'finish';
  const explicitComplete = action === 'complete', completionSource = 'relai_work:'+action;
  const summary = normalizeCompletionSummary(args.summary);
  let previous, workspace, authority, goal, options, processCleanup;
  let observed = false, finished = false, draining = false, uncertain = false;
  function admitted() {
    signal?.throwIfAborted?.();
    const active = getCurrentToolActivityContext();
    if (!workId || admission?.taskId !== workId || (session?.id || session?.taskId) !== workId
      || !invocation.operationId || active?.taskId !== workId || active.operationId !== invocation.operationId
      || session.principalFingerprint !== owner || principalFingerprint(context.principal) !== owner
      || (session.workspace || '') !== alias || observeTaskHistoryClearRevision(config) !== epoch
      || (admission.finishWriter && admission.finishWriter.clearRevision !== epoch)) throw stale();
  }
  function duplicate() {
    return previous?.completionKnown === true || previous?.status === 'completed';
  }
  function current() {
    admitted();
    if (duplicate()) return;
    const row = getToolActivity().tasks.find(task => (task.id || task.taskId) === workId);
    if (!row || row.principalFingerprint !== owner || (row.workspace || '') !== alias
      || row.cancellationRequestedAt || ['failed','completed','cancelled'].includes(row.status)) throw stale();
  }
  function monitorRequired() {
    return (!explicitComplete && requiresLoopIteration(goal)) || requiresGoalEvidence(goal);
  }
  async function observe() {
    previous = readTaskHistorySession(config, workId, {
      reconcileInactive:true, persistReconciliation:false,
      activeTaskIds:getToolActivity().tasks.map(task => String(task.id || task.taskId || '')).filter(Boolean)
    });
    if (!previous || String(previous.workspace || '').trim() !== alias) throw stale();
    workspace = alias ? resolveWorkspace(config,alias) : null;
    if (!duplicate() && !['cancelled','failed'].includes(previous.status)) {
      current();
      assertFallbackCompletionAvailable(workId,{config,excludeOperationId:context.fallbackOperationId});
      authority = workspace ? readCompletionIntegrity(config,workId,alias) : null;
      const validation = workspace ? await factualValidationState(config,workspace,authority,{signal})
        : {status:'not_required',fingerprint:''};
      current();
      // Refresh adaptive achievement through the same revision-fenced
      // validator used for atomic Validate. Never accept a stale achievement.
      goal = await refreshedCompletionGoal(config,workspace,workId,signal);
      if (goal && (goal.owner !== owner || goal.workId !== workId || (goal.workspace && goal.workspace !== alias))) throw stale();
      options = {summary, validationStatus:validation.status,
        validationLevel:authority?.validationLevel || '', validationAt:authority?.validationAt || '',
        validationFingerprint:validation.fingerprint,
        changedFiles:authority ? taskOwnedChangedFiles(config,workId,alias) : previous.changedFiles || [],
        completionSource, explicitComplete, processContext:context, signal};
    }
    admitted();
    observed = true;
    return {workId,owner,epoch,status:previous.status,completionKnown:previous.completionKnown === true,
      goal:goal ? {mode:goal.mode,strategy:goal.strategy,active:goal.active === true,achieved:goal.objectiveAchieved === true,
        stopped:goal.state === 'stopped',revision:goal.revision} : null};
  }
  admitted();
  return Object.freeze({
    input:{action,work_id:workId,workspace:alias,owner,epoch},
    unavailable:admission.finishWriter?.unavailable,
    get finishAtRisk() { return uncertain; },
    get terminalStatus() { return previous?.status; },
    async exchange(intent, actor, checkOpen) {
      if (finished || draining || actor !== owner || intent.owner !== owner || intent.workId !== workId
        || intent.epoch !== epoch || intent.action !== action || Object.keys(intent).length !== 5) throw stale();
      admitted();
      checkOpen();
      if (!observed && intent.stage === 'observe') return observe();
      if (!observed || intent.stage !== 'drain' || !workspace || (!duplicate() && (!options || monitorRequired()))) throw stale();
      draining = true;
      if (!duplicate()) await assertCompletionGoalUnchanged(config,workId,goal,signal);
      current();
      checkOpen();
      uncertain = true;
      processCleanup = await cleanupTaskManagedProcesses(config,alias,workId,{...context,taskId:workId,workspace:alias});
      current();
      return {workId,owner,epoch,complete:processCleanup.complete === true};
    },
    async finish(body) {
      if (finished || !observed || body.ok !== true || body.work_id !== workId || body.workspace !== alias
        || body.epoch !== epoch || body.revision !== (goal?.revision ?? null)
        || body.completionSource !== completionSource || Object.keys(body).length !== 7) throw stale();
      current();
      finished = true;
      if (body.kind === 'duplicate') {
        if (!duplicate() || Boolean(workspace) !== Boolean(processCleanup)) throw stale();
        uncertain = false;
        return commitDuplicateCompletion(config,workspace,invocation,previous,processCleanup);
      }
      if (duplicate() || !options) throw stale();
      await assertCompletionGoalUnchanged(config,workId,goal,signal);
      current();
      switch (body.kind) {
        case 'blocked':
          if (!workspace || monitorRequired() || !processCleanup || processCleanup.complete) throw stale();
          uncertain = false;
          return {ok:false,workspace:alias,work_id:workId,completionKnown:false,summary,processCleanup,
            errorCode:'PROCESS_CLEANUP_INCOMPLETE',
            error:'Task completion is blocked because owned task-process cleanup is incomplete.',
            nextAction:'Inspect processCleanup.leftovers and recover only the exact owned process IDs. If cleanup cannot be verified, preserve the evidence and cancel the work session instead of claiming completion.'};
        case 'close':
          if (monitorRequired() || (workspace && !processCleanup?.complete)) throw stale();
          uncertain = false;
          if (!workspace) return finalizeProjectlessTask(config,workId,goal,summary,completionSource,explicitComplete);
          return finalizeDrainedTask(config,workspace,workId,options,authority,goal,processCleanup,summary);
        case 'evaluate':
        case 'goalPending':
        case 'iteration':
        case 'loopPending': {
          if (!monitorRequired() || processCleanup
            || (goal.mode === 'loop') !== ['iteration','loopPending'].includes(body.kind)
            || (goal.active === true) !== ['iteration','evaluate'].includes(body.kind)) throw stale();
          const evidence = {summary,validationStatus:'not_required',validationAt:'',validationFingerprint:'',changedFiles:[],completionSource};
          if (workspace) {
            const validation = await factualValidationState(config,workspace,authority,{signal});
            Object.assign(evidence,{workspace:alias,validationStatus:validation.status,validationLevel:options.validationLevel,
              validationAt:options.validationAt,validationFingerprint:options.validationFingerprint,changedFiles:options.changedFiles});
          }
          current();
          return monitoredCompletionResult(config,workId,evidence,context,goal,current);
        }
        default: throw stale();
      }
    }
  });
}

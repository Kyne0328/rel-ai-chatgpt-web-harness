// Public Finish and Complete for unselected installations only.
import { cleanupTaskManagedProcesses } from '../processManager.js';
import { resolveWorkspace } from '../config.js';
import { getCurrentTaskAbortSignal, getToolActivity, taskError, normalizeTaskId } from '../toolActivity.js';
import { assertFallbackCompletionAvailable } from '../mcp/fallbackExecutions.js';
import {
  readTaskHistorySession, taskOwnedChangedFiles, normalizeCompletionSummary, requireMatchingTaskContext, readCompletionIntegrity, factualValidationState,
  refreshedCompletionGoal, assertCompletionGoalUnchanged, requiresLoopIteration, requiresGoalEvidence,
  monitoredCompletionResult, finalizeProjectlessTask, finalizeValidatedTask, commitDuplicateCompletion
} from './completion.js';

const WORK_FINISH_SOURCE = 'relai_work:finish';
const WORK_COMPLETE_SOURCE = 'relai_work:complete';

export async function completeTask(config, args = {}, handlerContext = {}) {
  const requestedTaskId = normalizeTaskId(args.work_id);
  if (!requestedTaskId) {
    throw taskError('TASK_ID_REQUIRED', 'relai_work with action "finish" requires the work_id returned by relai_work with action "begin".');
  }
  const context = requireMatchingTaskContext(requestedTaskId);
  const signal = handlerContext.signal || getCurrentTaskAbortSignal();
  signal?.throwIfAborted?.();
  const previous = readTaskHistorySession(config, requestedTaskId, {
    reconcileInactive: true, persistReconciliation: false,
    activeTaskIds: getToolActivity().tasks.map(task => String(task.id || task.taskId || '')).filter(Boolean)
  });
  const workspaceAlias = String(previous?.workspace || '').trim();
  const workspace = workspaceAlias ? resolveWorkspace(config, workspaceAlias) : null;
  if (previous?.completionKnown === true || previous?.status === 'completed') {
    const processCleanup = workspace ? await cleanupTaskManagedProcesses(config, workspace.alias, context.taskId, {
      ...handlerContext, taskId: context.taskId, workspace: workspace.alias
    }) : null;
    return commitDuplicateCompletion(config, workspace, context, previous, processCleanup);
  }
  if (previous?.status === 'cancelled' || previous?.status === 'failed') {
    throw taskError(
      'INVALID_TASK_STATE',
      `Cannot complete a work session whose terminal status is '${previous.status}'. Start a new work session for additional work.`,
      { retryable: false }
    );
  }

  const summary = normalizeCompletionSummary(args.summary);
  const explicitComplete = args.action === 'complete';
  const completionSource = explicitComplete ? WORK_COMPLETE_SOURCE : WORK_FINISH_SOURCE;
  assertFallbackCompletionAvailable(requestedTaskId, { config, excludeOperationId: handlerContext.fallbackOperationId });
  if (!workspace) {
    const goal = await refreshedCompletionGoal(config, null, requestedTaskId, signal);
    if ((!explicitComplete && requiresLoopIteration(goal)) || requiresGoalEvidence(goal)) return monitoredCompletionResult(config, requestedTaskId, {
      summary, validationStatus: 'not_required', validationAt: '', validationFingerprint: '',
      changedFiles: [], completionSource
    }, handlerContext, goal);
    await assertCompletionGoalUnchanged(config, requestedTaskId, goal, signal);
    return finalizeProjectlessTask(config, requestedTaskId, goal, summary, completionSource, explicitComplete, signal);
  }
  const authority = readCompletionIntegrity(config, requestedTaskId, workspace.alias);
  const validation = await factualValidationState(config, workspace, authority, { signal });
  return finalizeValidatedTask(config, workspace, {
    summary,
    validationStatus: validation.status,
    validationLevel: authority?.validationLevel || '',
    validationAt: authority?.validationAt || '',
    validationFingerprint: validation.fingerprint,
    changedFiles: authority ? taskOwnedChangedFiles(config, requestedTaskId, workspace.alias) : previous?.changedFiles || [],
    completionSource,
    explicitComplete,
    processContext: handlerContext,
    signal
  });
}

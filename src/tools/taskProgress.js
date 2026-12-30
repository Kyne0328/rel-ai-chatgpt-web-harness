import { getToolActivity, updateCurrentToolActivity } from '../toolActivity.js';
import { deriveTaskProgressPatch } from '../taskObservability.js';
import { recordTaskActivityEvent, withTaskHistoryPersistenceBarrier } from '../taskHistoryStore.ts';
import { WRITE_CONFLICT } from '../taskHistoryPersistence.ts';
import { retryStateDatabaseBusy } from '../stateDatabase.ts';

async function applyTaskProgressPatch(config, taskId, patch = {}, update = updateCurrentToolActivity, options = {}) {
  return withTaskPlanWriter(config, taskId, () => commitTaskProgressPatch(config, taskId, patch, update), options);
}

async function withTaskPlanWriter(config, taskId, commit, options = {}) {
  try {
    // Join the actual same-profile history worker before committing. Retain
    // the existing bounded retry for a pre-publication conflict elsewhere.
    return await retryStateDatabaseBusy(
      () => withTaskHistoryPersistenceBarrier(config, taskId, commit, { ...options, waitForProfileWorker: true }),
      { ...options, shouldRetry: error => error?.code === 'TASK_PLAN_PERSISTENCE_FAILED' }
    );
  } catch (error) {
    if (error?.code === 'FALLBACK_PERSISTENCE_FAILED') throw planPersistenceError(error);
    throw error;
  }
}

function planPersistenceError(cause) {
  return Object.assign(new Error('The task plan could not be saved. Retry the same plan after task storage is available.', { cause }),
    { code: 'TASK_PLAN_PERSISTENCE_FAILED', retryable: true });
}

function commitTaskProgressPatch(config, taskId, patch, update) {
  const id = String(taskId || '').trim();
  if (!id || !patch || typeof patch !== 'object' || Array.isArray(patch)) return null;

  const currentTask = getToolActivity().tasks.find(task => String(task.id || task.taskId || '') === id) || null;
  const proposal = deriveTaskProgressPatch(currentTask?.plan, patch);
  if (!proposal) return null;
  return publishTaskPlan(config, id, currentTask, proposal, update);
}

// The explicit Plan owner and inline progress use the very same writer.
function publishTaskPlan(config, id, currentTask, proposal, update = updateCurrentToolActivity, installedWorkObservation) {
  const { changed, plan } = proposal;
  if (changed) {
    // Publish only after the exact revision is on disk. The barrier prevents
    // an already posted activity writer from replacing this snapshot later.
    let stored;
    try {
      stored = recordTaskActivityEvent(config, { task: { ...currentTask, id, plan } }, { installedWorkObservation });
    } catch (error) {
      if (installedWorkObservation && error?.code === WRITE_CONFLICT) {
        throw Object.assign(error, {retryable:false});
      }
      throw planPersistenceError(error);
    }
    const matches = JSON.stringify(stored?.plan) === JSON.stringify(plan);
    try {
      if (!matches) throw new Error('Plan revision was not recorded.');
      update?.({ plan });
    } catch (cause) {
      if (!installedWorkObservation) throw matches ? cause : planPersistenceError(cause);
      // The writer already returned. A lost acknowledgement, even if its
      // cause is SQLITE_BUSY, cannot re-enter this mutation or invite replay.
      throw Object.assign(new Error('Verify the stored Work plan before changing it again.', {cause}),
        {code:'TASK_INTEGRITY_PERSISTENCE_FAILED', retryable:false});
    }
  }

  return proposal;
}

export { applyTaskProgressPatch, withTaskPlanWriter, publishTaskPlan };

import { getToolActivity, updateCurrentToolActivity } from '../toolActivity.js';
import { deriveTaskProgressPatch } from '../taskObservability.js';
import { recordTaskActivityEvent, withTaskHistoryPersistenceBarrier } from '../taskHistoryStore.ts';
import { retryStateDatabaseBusy } from '../stateDatabase.ts';

async function applyTaskProgressPatch(config, taskId, patch = {}, update = updateCurrentToolActivity, options = {}) {
  try {
    // Other tasks' history writes share the same database. Re-enter the
    // barrier and recompute the plan on retry, before any in-memory publication.
    return await retryStateDatabaseBusy(
      () => withTaskHistoryPersistenceBarrier(config, taskId, () => commitTaskProgressPatch(config, taskId, patch, update), options),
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
  const { changed, plan } = proposal;
  if (changed) {
    // Publish only after the exact revision is on disk. The barrier prevents
    // an already posted activity writer from replacing this snapshot later.
    try {
      const stored = recordTaskActivityEvent(config, { task: { ...currentTask, id, plan } });
      if (JSON.stringify(stored?.plan) !== JSON.stringify(plan)) throw new Error('Plan revision was not recorded.');
    } catch (error) { throw planPersistenceError(error); }
    update?.({ plan });
  }

  return proposal;
}

export { applyTaskProgressPatch };

// Source and unselected platform roles only. The ordinary selected package
// removes this entire module and imports the Rust owner instead.
import { cancelFallbackExecution } from '../mcp/fallbackExecutions.js';
import { requestCurrentTaskOperationStop, taskError } from '../toolActivity.js';
import { sanitizeDisplayText } from '../taskObservability.js';

export async function stopTaskOperations(config, args = {}) {
  const taskId = String(args.work_id || '').trim();
  if (!taskId) throw taskError('TASK_ID_REQUIRED', 'work_id is required to stop running task operations.');

  const operationId = String(args.operationId || '').trim();
  const reason = sanitizeDisplayText(args.reason || 'Running operation stopped by request.', 500);
  // A resilient receipt may be taskless while this exact operation is tracked
  // by the verified task. Each owner checks its own association; a receipt
  // mismatch must not bypass the task operation controller.
  const fallback = operationId.startsWith('fallback_')
    ? cancelFallbackExecution(operationId, { config, reason, expectedWorkId: taskId })
    : !operationId ? cancelFallbackExecution(taskId, { config, reason }) : null;
  const stopped = requestCurrentTaskOperationStop({
    operationId,
    reason,
    initiator: 'connector_client'
  });
  const fallbackStopped = fallback?.cancelled === true || fallback?.stopping === true;
  const fallbackOperationIds = fallbackStopped
    ? (fallback.records || [fallback.record]).map(record => String(record?.operationId || '')).filter(Boolean)
    : [];
  const stoppedOperationIds = [...new Set([
    ...stopped.stoppedOperationIds,
    ...fallbackOperationIds
  ])];
  const stoppedOperationCount = stoppedOperationIds.length;
  return {
    ok: true,
    work_id: stopped.taskId,
    status: stopped.status,
    duplicate: stoppedOperationCount === 0,
    ...(operationId ? { operationId } : {}),
    stoppedOperationIds,
    stoppedOperationCount,
    message: stoppedOperationCount
      ? `Stop requested for ${stoppedOperationCount} running operation${stoppedOperationCount === 1 ? '' : 's'}.`
      : 'No matching running task operation needed to be stopped.'
  };
}

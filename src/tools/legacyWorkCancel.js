// Source and unselected platforms. The selected archive deletes this handler.
import { getCurrentToolActivityContext, getToolActivity, taskError } from '../toolActivity.js';
import { sanitizeDisplayText } from '../taskObservability.js';
import { applyCancellationControls, readCancellationSession } from './cancellation.js';

export async function cancelTask(config, args = {}, handlerContext = {}) {
  const taskId = String(args.work_id || '').trim();
  if (!taskId) throw taskError('TASK_ID_REQUIRED', 'work_id is required to cancel a work session.');
  const tasks = getToolActivity().tasks;
  const session = readCancellationSession(config, taskId, tasks);
  const workspace = String(session?.workspace || '').trim();
  if (session?.status === 'cancelled') {
    // callTool already verified the persisted task/principal. Terminal retries
    // are read-only and have no live activity context: do not perform cleanup
    // or request fallback cancellation again.
    return {
      ok: true,
      work_id: taskId,
      status: 'cancelled',
      duplicate: true,
      endReason: session.endReason || 'explicit_cancellation',
      terminalReason: session.terminalReason || session.currentActivity || 'Work session cancelled.',
      endedAt: session.endedAt || null,
      cancelledAt: session.cancelledAt || session.endedAt || null,
      progress: session.progress
    };
  }

  // Every new side effect still requires the exact active task context.
  const invocation = getCurrentToolActivityContext();
  if (invocation?.taskId !== taskId) {
    throw taskError('TASK_OWNERSHIP_MISMATCH', 'The supplied work_id does not match the active cancellation invocation.');
  }
  const reason = sanitizeDisplayText(args.reason || 'Work session cancelled by request.', 500);
  const {initial:cancellation,settled:settledCancellation,processCleanup} = await applyCancellationControls(
    config,taskId,workspace,reason,handlerContext,tasks,invocation);
  return {
    ok: true,
    work_id: cancellation.taskId,
    status: settledCancellation.status,
    duplicate: cancellation.duplicate,
    endReason: cancellation.endReason,
    terminalReason: cancellation.terminalReason,
    endedAt: settledCancellation.endedAt,
    cancelledAt: settledCancellation.cancelledAt,
    progress: cancellation.progress,
    ...(processCleanup ? { processCleanup } : {})
  };
}

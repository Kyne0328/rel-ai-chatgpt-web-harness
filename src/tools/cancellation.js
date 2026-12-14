'use strict';

import { readTaskHistorySession } from '../taskHistoryStore.ts';
import { cleanupTaskManagedProcesses } from '../processManager.js';
import { safeLogAudit } from '../audit.js';
import { cancelFallbackExecution } from '../mcp/fallbackExecutions.js';
import { clearCancelledSessionPolicy } from '../policyResolver.js';
import { onToolActivity, releaseTaskCancellationHold, requestCurrentTaskCancellation } from '../toolActivity.js';
import { OPERATION_IDS as OP } from './operationIds.js';

// Retried cancellations must use the existing redacted, public record
// projection (including the stock progress and current-activity defaults).
export function readCancellationSession(config, taskId, tasks) {
  return readTaskHistorySession(config, taskId, {
    reconcileInactive: true, persistReconciliation: false,
    activeTaskIds: tasks.map(task => String(task.id || task.taskId || '')).filter(Boolean)
  });
}

// Live controller primitives, also used by the selected Rust command.
// A writer never leaves this process. The global holder outlives a lost
// client or interpreter, including fallback output retention on shutdown.
export async function applyCancellationControls(config, taskId, workspace, reason, handlerContext, tasks, invocation) {
  const fallbackCancellation = cancelFallbackExecution(taskId, { config, reason });
  const fallbackSettlement = fallbackCancellation.stopping === true && fallbackCancellation.settlement
    ? fallbackCancellation.settlement
    : null;
  const cancellation = requestCurrentTaskCancellation({
    reason,
    initiator: 'connector_client',
    externalPending: Boolean(fallbackSettlement) || Boolean(workspace)
  });
  if (cancellation.status === 'cancelling' && cancellation.duplicate !== true) {
    // Exec can leave currentOperations before its fallback finishes retaining
    // output. Bind that exact producer to this private cancellation invocation
    // while both are live, never to a caller-supplied operation ID or result.
    const live = tasks.find(task => task.id === taskId);
    const stopping = fallbackCancellation.records || [fallbackCancellation.record];
    const exec = stopping.length === 1 ? stopping[0] : null;
    if (fallbackSettlement && handlerContext.requestTaskContext?.taskId === taskId
      && live?.status === 'running' && live.workspace === workspace
      && exec?.tool === 'relai_exec' && exec.work_id === taskId && exec.workspace === workspace
      && exec.status === 'running' && exec.phase === 'stopping'
      && live.currentOperations.some(item => item.internalOperation === OP.EXEC && item.id === exec.operationId)) {
      handlerContext.requestTaskContext.drainingExec = {
        cancelId: invocation.operationId, operationId: exec.operationId, startedAt: exec.startedAt,
        cancellationRequestedAt: exec.cancellationRequestedAt, revision: exec.revision,
        principalFingerprint: live.principalFingerprint, createdAt: live.createdAt, plan: live.plan
      };
    }
    auditCancellationWhenCommitted(config, { taskId, workspace, reason });
  }
  const cleanupPromise = workspace
    ? cleanupCancelledTaskProcesses(config, workspace, taskId, handlerContext).then(async result => {
      await clearCancelledSessionPolicy(config, workspace, taskId);
      return result;
    })
    : Promise.resolve(null);
  const releaseCancellationHold = () => releaseTaskCancellationHold(taskId);
  // A failed policy probe must still wait for any outstanding fallback
  // before releasing its hold. The caller observes the original error below.
  void Promise.allSettled([fallbackSettlement, cleanupPromise]).then(releaseCancellationHold);
  const processCleanup = await cleanupPromise;
  if (!fallbackSettlement) releaseCancellationHold();
  const settledCancellation = fallbackSettlement ? cancellation : requestCurrentTaskCancellation({ reason, initiator: 'connector_client' });

  return {initial:cancellation,settled:settledCancellation,processCleanup,held:Boolean(fallbackSettlement)};
}

async function cleanupCancelledTaskProcesses(config, workspace, taskId, context) {
  try {
    // Cancellation has already aborted the task signal. Cleanup has its own
    // bounded termination waits and must still be allowed to settle.
    return await cleanupTaskManagedProcesses(config, workspace, taskId, { ...context, taskId, workspace });
  } catch (error) {
    return {
      attempted: 0, stopped: 0, preservedPersistent: 0, complete: false,
      admissionBudgetMs: 0, stopGraceMs: 500, forceWaitMs: 2000, leftovers: [],
      error: error instanceof Error ? error.message : String(error)
    };
  }
}

function auditCancellationWhenCommitted(config, { taskId, workspace, reason }) {
  const stopListening = onToolActivity(activity => {
    if (String(activity?.phase || '') !== 'cancelled') return;
    const eventTaskId = String(activity?.taskId || activity?.task?.taskId || activity?.task?.id || '').trim();
    if (eventTaskId !== taskId) return;
    stopListening();
    void safeLogAudit(config, {
      taskId,
      taskIdentityVersion: 2,
      taskIdExplicit: true,
      taskHistoryEligible: true,
      eventType: 'task.cancellation.committed',
      tool: OP.WORK_CANCEL,
      publicTool: 'relai_work',
      action: 'cancel',
      ok: true,
      workspace,
      taskCancellationStatus: 'cancelled',
      endReason: 'explicit_cancellation',
      terminalReason: reason,
      deferredCancellation: true
    });
  });
}

// Only the live host owns these AbortControllers. Rust selects the stop
// domain. Apply its request once, synchronously, under the original invocation;
// never transfer a Work writer, controller or process capability to the pipe.
import { principalFingerprint, principalKind } from './principal.ts';
import { PRINCIPAL_KIND } from './contracts.ts';
import { observeTaskHistoryClearRevision } from '../taskHistoryStorage.ts';
import { isTerminalTaskStatus } from '../taskState.js';
import { getCurrentToolActivityContext, getToolActivity, requestCurrentTaskOperationStop } from '../toolActivity.js';
import { sanitizeDisplayText } from '../taskObservability.js';
import { cancelFallbackExecution } from './fallbackExecutions.js';

function stale() {
  return Object.assign(new Error('The admitted Work operation is unavailable.'), {
    code:'NATIVE_WORK_STOP_UNAVAILABLE', retryable:false
  });
}

export function installedStopTurn(config, args, context) {
  const admission = context.requestTaskContext, session = admission?.session;
  const workId = context.taskId, workspace = String(session?.workspace || '').trim();
  const actor = principalFingerprint(context.principal), owner = session?.principalFingerprint;
  const localControl = admission?.trustedLocalTaskControl === true && !context.connector
    && principalKind(context.principal) === PRINCIPAL_KIND.LOCAL_TRUSTED;
  const epoch = observeTaskHistoryClearRevision(config), activity = getCurrentToolActivityContext();
  const operationId = String(args.operationId || '').trim();
  const reason = sanitizeDisplayText(args.reason || 'Running operation stopped by request.', 500);
  // Lossless even for a lone surrogate, like the original stdio string.
  const operation = Array.from({length:operationId.length}, (_,i) => operationId.charCodeAt(i));
  const tracked = sanitizeDisplayText(operationId, 200);
  const tracker = Array.from({length:tracked.length}, (_,i) => tracked.charCodeAt(i));
  if (operationId && !tracked) throw stale(); // Never widen a malformed target to stop-all.
  let atRisk = false, finished = false, receipt;
  function active() {
    context.signal?.throwIfAborted();
    const current = getToolActivity().tasks.find(task => (task.id || task.taskId) === workId);
    const invocation = getCurrentToolActivityContext();
    if (!workId || admission?.taskId !== workId || activity?.taskId !== workId || !activity.operationId
      || invocation?.taskId !== workId || invocation.operationId !== activity.operationId
      || (session?.id || session?.taskId) !== workId || !owner || session.principalFingerprint !== owner
      || (!localControl && owner !== actor) || principalFingerprint(context.principal) !== actor
      || !current || current.principalFingerprint !== owner || current.cancellationRequestedAt
      || isTerminalTaskStatus(current.status) || (current.workspace || '') !== workspace
      || (session.workspace || '') !== workspace || observeTaskHistoryClearRevision(config) !== epoch) throw stale();
  }
  active();
  return Object.freeze({
    input:{action:'stop',work_id:workId,workspace,owner,epoch,operation,tracker},
    localControl,
    get stopAtRisk() { return atRisk; },
    exchange(intent, fingerprint) {
      if (atRisk || finished || fingerprint !== actor || Object.keys(intent).length !== 4
        || intent.workId !== workId || intent.owner !== owner || intent.epoch !== epoch
        || !['work','operation','tracked'].includes(intent.scope)
        || (intent.scope === 'work') !== !operationId
        || (intent.scope === 'operation') !== operationId.startsWith('fallback_')) throw stale();
      active();
      atRisk = true;
      // Both lookups use only the retained target. A taskless or mismatched
      // fallback receipt cannot stand in for the independently tracked call.
      let fallback;
      if (intent.scope === 'work') fallback = cancelFallbackExecution(workId,{config,reason});
      if (intent.scope === 'operation') {
        fallback = cancelFallbackExecution(operationId,{config,reason,expectedWorkId:workId});
      }
      const stopped = requestCurrentTaskOperationStop({operationId,reason,initiator:'connector_client'});
      receipt = {
        workId:stopped.taskId, status:stopped.status, owner, epoch, tracked:stopped.stoppedOperationIds,
        fallback:(fallback?.records || [fallback?.record]).map(row => row?.operationId).filter(Boolean),
        cancelled:fallback?.cancelled === true, stopping:fallback?.stopping === true
      };
      return receipt;
    },
    async finish(body) {
      if (finished || !receipt || body.ok !== true || body.work_id !== workId || body.status !== receipt.status
        || body.epoch !== epoch || !Array.isArray(body.stoppedOperationIds)
        || body.stoppedOperationCount !== body.stoppedOperationIds.length
        || body.duplicate !== (body.stoppedOperationCount === 0) || typeof body.message !== 'string'
        || body.message.length > 128 || JSON.stringify(body.operation) !== JSON.stringify(operation)
        || Object.keys(body).length !== 9) throw stale();
      const observed = new Set([...receipt.tracked,...receipt.fallback]);
      if (body.stoppedOperationIds.some(id => !observed.has(id))) throw stale();
      active();
      finished = true;
      const {ok,work_id,status,duplicate,stoppedOperationIds,stoppedOperationCount,message} = body;
      return {ok,work_id,status,duplicate,...(operationId ? {operationId} : {}),
        stoppedOperationIds,stoppedOperationCount,message};
    }
  });
}

// Only unselected products keep this result owner. Linux installed packages
// remove this module after replacing the normal handler registration.
import { fallbackExecutionStatus, fallbackOperationReceipt, waitForFallbackNotification } from '../mcp/fallbackExecutions.js';
import { observeStatusOperation } from './legacyWorkStatus.js';
import { presentControlStatus } from './status.js';

export async function operationResult(config, args, context = {}) {
  const { detailedOperation, operationOptions } = observeStatusOperation(config, args, context);
  const waitMs = args.waitMs ?? (context.connector ? 5000 : 0);
  const operation = waitMs > 0 && detailedOperation?.status === 'running'
    ? await waitForFallbackExecution(args.operationId, {
      ...operationOptions, waitMs, signal: context.resultWaitSignal || context.signal, deadlineAtMs: context.deadlineAtMs
    })
    : detailedOperation;
  return presentControlStatus(config, args, context, operation ? { ...fallbackOperationReceipt(operation), ...operation } : null);
}

export async function waitForFallbackExecution(reference, options = {}) {
  // Resolve and authorize the existing record before handling a cancelled wait.
  // Cancellation of result delivery never changes the operation's durable state.
  const operation = fallbackExecutionStatus(reference, options);
  if (!operation) return null;
  if (options.signal?.aborted) return interruptedResultWait(operation);
  if (operation.status !== 'running' || !await waitForFallbackNotification(operation.operationId, options)) return operation;
  const latest = fallbackExecutionStatus(reference, options);
  return options.signal?.aborted ? interruptedResultWait(latest) : latest;
}

function interruptedResultWait(operation) {
  if (!operation) return null;
  return {
    ...operation,
    retrievalInterrupted: true,
    recovery: { action: 'result', operationId: operation.operationId, retryOriginalOperation: false, respectUserStop: true },
    nextAction: 'Result waiting was interrupted; the operation status and retained result above remain authoritative. Respect any explicit user stop. If still authorized and the result is needed, retrieve this same operationId; do not rerun the original operation.'
  };
}

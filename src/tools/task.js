
import * as crypto from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import { getCurrentToolActivityContext, getToolActivity, taskError } from '../toolActivity.js';
import { findTaskReuseCandidates, readTaskHistory, readTaskHistorySessionRecord } from '../taskHistoryStore.ts';
import { principalFingerprint } from '../mcp/principal.ts';
import { isTerminalTaskStatus } from '../taskState.js';
import { classifyTaskIntent } from '../workflow/intent.js';
import { buildTaskBootstrap } from '../context/context-builder.js';
import { OPERATION_IDS as OP } from './operationIds.js';

const TERMINAL_REFERENCE_OPERATIONS = new Set([OP.PROCESS_LIST, OP.PROCESS_READ, OP.PROCESS_STOP, OP.WORK_STATUS, OP.WORK_RESULT, OP.GOAL_STATUS, OP.GOAL_STOP, OP.GOAL_PAUSE]);

function findReusableTask(config, workspace, args = {}, principal, conversationId = '') {
  const conversation = String(conversationId || '').trim();
  const workspaceAlias = String(workspace || '').trim();
  const objective = normalizeTaskGoal(args.objective);
  const title = normalizeTaskGoal(args.title);
  if (!conversation || (!objective && !title)) return null;
  const expectedPrincipal = principalFingerprint(principal || 'anonymous');
  const matches = session => {
    if (!session || isTerminalTaskStatus(session.status)) return false;
    if (String(session.workspace || '') !== workspaceAlias) return false;
    if (String(session.correlation?.conversationId || '') !== conversation) return false;
    const sessionPrincipal = String(session.principalFingerprint || '');
    if (!sessionPrincipal || !safeEqual(sessionPrincipal, expectedPrincipal)) return false;
    if (objective) return normalizeTaskGoal(session.objective) === objective;
    return normalizeTaskGoal(session.title) === title;
  };
  const activity = getToolActivity();
  const live = activity.tasks.find(matches);
  if (live) return live;
  const activeTaskIds = new Set(activity.tasks.map(task => String(task.id || task.taskId || '')).filter(Boolean));
  const narrowed = (workspaceAlias ? findTaskReuseCandidates(config, workspaceAlias, conversation, 24) : [])
    .map(session => readTaskHistorySessionRecord(config, session.id, { reconcileInactive: true, persistReconciliation: false, activeTaskIds }))
    .filter(Boolean)
    .filter(session => !isTerminalTaskStatus(session?.status))
    .filter(session => String(session?.workspace || '') === workspaceAlias)
    .filter(session => String(session?.correlation?.conversationId || '') === conversation)
    .filter(session => objective
      ? normalizeTaskGoal(session?.objective) === objective
      : normalizeTaskGoal(session?.title) === title)
    .filter(matches);
  if (narrowed.length) return reuseResult(narrowed);
  // Fallback for short conversation ids (<4 chars, skipped by the SQL needle
  // search) or search quirks: bounded recent scan instead of the full 500.
  const persisted = readTaskHistory(config, activity, {
    limit: 50, summary: true, maintain: false,
    principalFingerprint: expectedPrincipal, authorizedWorkspaces: [workspaceAlias]
  })
    .filter(session => !isTerminalTaskStatus(session?.status))
    .filter(session => String(session?.workspace || '') === workspaceAlias)
    .filter(session => String(session?.correlation?.conversationId || '') === conversation)
    .filter(session => objective
      ? normalizeTaskGoal(session?.objective) === objective
      : normalizeTaskGoal(session?.title) === title)
    .map(session => readTaskHistorySessionRecord(config, session.id, { reconcileInactive: true, persistReconciliation: false, activeTaskIds }))
    .filter(matches);
  return reuseResult(persisted);
}

function reuseResult(candidates) {
  if (candidates.length > 1) {
    throw taskError(
      'TASK_RECOVERY_AMBIGUOUS',
      'Multiple unfinished Rel.AI work sessions match this ChatGPT conversation, scope, and goal. Rel.AI will not create another duplicate task automatically.',
      {
        retryable: false,
        candidateCount: candidates.length,
        allowedAlternatives: [
          'Open Rel.AI Tasks and continue one of the matching unfinished work sessions by its work_id.',
          'Cancel obsolete matching tasks, then retry relai_work begin for this goal.'
        ]
      }
    );
  }
  return candidates[0] || null;
}

function normalizeTaskGoal(value) {
  return String(value || '').trim().replace(/\s+/g, ' ').toLowerCase();
}

// Recovery suggestions must never cross a principal, conversation, or workspace.
// They do not select an implicit owner for an unattributed operation.
function taskAttributionHint(config, workspace, principal, conversationId) {
  const conversation = String(conversationId || '').trim();
  if (!conversation || !workspace) return '';
  const fingerprint = principalFingerprint(principal || 'anonymous');
  const activity = getToolActivity();
  const persisted = findTaskReuseCandidates(config, workspace, conversation, 24)
    .map(session => readTaskHistorySessionRecord(config, session.id, {
      reconcileInactive: true, persistReconciliation: false,
      activeTaskIds: activity.tasks.map(task => String(task.id || task.taskId || '')).filter(Boolean)
    })).filter(Boolean);
  const candidates = [...activity.tasks, ...persisted,
    ...(conversation.length < 4 ? readTaskHistory(config, activity, {
      limit: 50, summary: true, maintain: false,
      principalFingerprint: fingerprint, authorizedWorkspaces: [workspace]
    })
      .filter(session => session.workspace === workspace && session.correlation?.conversationId === conversation)
      .map(session => readTaskHistorySessionRecord(config, session.id, { reconcileInactive: true, persistReconciliation: false,
        activeTaskIds: activity.tasks.map(task => String(task.id || task.taskId || '')).filter(Boolean) })).filter(Boolean) : [])];
  const ids = [...new Set(candidates.filter(session =>
    !isTerminalTaskStatus(session.status)
    && String(session.workspace || '') === workspace
    && String(session.correlation?.conversationId || '') === conversation
    && safeEqual(String(session.principalFingerprint || ''), fingerprint)
  ).map(session => String(session.id || session.taskId || '')).filter(Boolean))];
  if (!ids.length) return '';
  return `Unfinished work in this conversation: ${ids.slice(0, 5).join(', ')}. Choose one: pass work_id to continue a task, OR pass independent:true to work outside tasks. Do not pass both. No task has been selected automatically.`;
}

function startTask(workspace, args = {}) {
  const context = getCurrentToolActivityContext();
  if (!context?.taskId) {
    throw taskError('CONNECTION_CONTEXT_UNAVAILABLE', 'Rel.AI could not create a work session for this request.');
  }
  const workspaceAlias = String(workspace?.alias || args.workspace || '').trim();
  const objective = String(args.objective || context.objective || '').trim();
  return {
    ok: true,
    ...(workspaceAlias ? { workspace: workspaceAlias, workspaceBinding: { alias: workspaceAlias } } : {}),
    work_id: context.taskId,
    status: 'planning',
    identity: 'work_session',
    title: String(args.title || context.title || '').trim() || undefined,
    objective: objective || undefined,
    intent: classifyTaskIntent(objective),
    nextAction: workspaceAlias
      ? `Use work_id "${context.taskId}" for this goal and keep its durable plan updated for multi-step tracking as the work advances.`
      : `Use work_id "${context.taskId}" for this goal. No project is bound yet; keep the durable plan updated and name an authorized workspace on the first project operation if one becomes necessary.`
  };
}

function taskBootstrapFromSnapshot(snapshot, mode = 'compact') {
  return buildTaskBootstrap(snapshot, mode);
}

async function assertKnownTask(config, taskId, workspace, toolName, principal, args = {}, options = {}) {
  const session = await readKnownTaskSession(config, taskId, options);
  if (!session) {
    throw taskError('TASK_NOT_FOUND', 'The supplied work_id is unknown or expired. Start a new work session with relai_work action "begin".');
  }
  const expectedPrincipal = String(session.principalFingerprint || '');
  const actualPrincipal = principalFingerprint(principal || 'anonymous');
  if (!expectedPrincipal || (options.trustedLocalTaskControl !== true && !safeEqual(expectedPrincipal, actualPrincipal))) {
    throw taskError('TASK_NOT_FOUND', 'The supplied work_id is unknown or expired. Start a new work session with relai_work action "begin".');
  }
  // Verification may support a safe failure activity fact even if a later
  // state/workspace/capability check rejects admission. It grants no scope.
  options.onOwnerVerified?.(session);
  assertTaskWorkspaceOwnership(session, workspace);
  if (session.status === 'cancelled' && toolName === OP.WORK_CANCEL) return session;
  if (session.status === 'completed' && toolName === OP.WORK_FINISH) return session;
  if (isTerminalTaskReference(session, toolName, args)) return session;
  if (isTerminalTaskStatus(session.status)) {
    throw taskError('INVALID_TASK_STATE', `This work session is already ${session.status}. Start a new work session instead of reusing its work_id.`);
  }
  return session;
}

// WAL cleanup/recovery can briefly block readers too. Admission must distinguish
// an unavailable store from a missing task without blocking the service thread.
async function readKnownTaskSession(config, taskId, options) {
  const retryUntil = performance.now() + 500;
  let lastError;
  const assertNotInterrupted = () => {
    options.signal?.throwIfAborted();
    if (Number(options.deadlineAtMs) > 0 && Date.now() >= Number(options.deadlineAtMs)) {
      throw new DOMException('Task lookup deadline expired before admission.', 'TimeoutError');
    }
  };
  const unavailable = (error, retryable) => {
    const failure = taskError('TASK_HISTORY_UNAVAILABLE',
      'Durable task history could not be read. The operation was not admitted.', {
        retryable,
        allowedAlternatives: ['Recover durable task storage, then retry with the same work_id.']
      });
    failure.executed = false;
    failure.cause = error;
    return failure;
  };
  for (;;) {
    assertNotInterrupted();
    if (lastError && performance.now() >= retryUntil) throw unavailable(lastError, true);
    try {
      const activeTaskIds = new Set(getToolActivity().tasks.map(task => String(task.id || task.taskId || '')).filter(Boolean));
      const session = readTaskHistorySessionRecord(config, taskId, {
        reconcileInactive: true, persistReconciliation: true, activeTaskIds, strict: true
      });
      assertNotInterrupted();
      return session;
    } catch (error) {
      assertNotInterrupted();
      const busy = (Number(error?.errcode) & 0xff) === 5 || error?.code === 'SQLITE_BUSY';
      if (!busy) throw unavailable(error, false);
      lastError = error;
      const remaining = retryUntil - performance.now();
      if (remaining <= 0) throw unavailable(error, true);
      const deadlineRemaining = Number(options.deadlineAtMs) > 0
        ? Number(options.deadlineAtMs) - Date.now() : remaining;
      try {
        await delay(Math.max(0, Math.min(25, remaining, deadlineRemaining)), undefined,
          options.signal ? { signal: options.signal } : {});
      } catch (delayError) {
        options.signal?.throwIfAborted();
        throw delayError;
      }
    }
  }
}

function assertTaskWorkspaceOwnership(session, workspace) {
  const requestedWorkspace = String(workspace || '').trim();
  const ownedWorkspace = String(session?.workspace || '').trim();
  if (requestedWorkspace && ownedWorkspace && requestedWorkspace !== ownedWorkspace) {
    throw taskError('TASK_OWNERSHIP_MISMATCH', 'The supplied work_id belongs to a different workspace.');
  }
}

function isTerminalTaskReference(session, toolName, args = {}) {
  if (!isTerminalTaskStatus(session?.status)) return false;
  const operation = String(toolName || '');
  if (TERMINAL_REFERENCE_OPERATIONS.has(operation)) return true;
  // Retained output still belongs to the original work_id. Keep this narrow:
  // owner/workspace admission and the spill reader verify access, and ordinary
  // workspace reads must not revive or run inside a terminal task.
  if (operation === OP.READ && typeof args.outputRef === 'string' && args.outputRef.trim()
    && args.paths === undefined && args.ranges === undefined && args.skill === undefined
    && args.root === undefined && args.asResource !== true) return true;
  return (operation === OP.UI || operation === OP.BROWSER) && String(args?.action || '').trim().toLowerCase() === 'stop';
}

function safeEqual(left, right) {
  const a = Buffer.from(String(left || ''));
  const b = Buffer.from(String(right || ''));
  return a.length === b.length && crypto.timingSafeEqual(a, b);
}

function taskAuditContext(context, activity, requestedTaskId, toolName, ok, value = null) {
  const duplicateCompletion = toolName === OP.WORK_FINISH && value?.duplicate === true;
  const duplicateCancellation = toolName === OP.WORK_CANCEL && value?.duplicate === true;
  const cancellationStatus = toolName === OP.WORK_CANCEL ? String(value?.status || '').trim().toLowerCase() : '';
  const cancellationPending = cancellationStatus === 'cancelling';
  const taskId = activity?.taskId || requestedTaskId || '';
  const taskHistoryEligible = ![OP.WORK_STATUS, OP.WORK_RESULT, OP.WORK_HISTORY].includes(toolName)
    && Boolean(taskId && (requestedTaskId || toolName === OP.WORK_BEGIN));
  return {
    taskId,
    scopeId: activity?.scopeId || '',
    operationId: activity?.operationId || '',
    requestId: context?.requestId == null ? '' : String(context.requestId),
    serverInstanceId: String(context?.serverInstanceId || ''),
    transportType: String(context?.transportType || ''),
    transportSessionId: String(context?.transportSessionId || ''),
    clientName: String(context?.clientName || ''),
    clientVersion: String(context?.clientVersion || ''),
    initializationRequestId: context?.initializationRequestId == null ? '' : String(context.initializationRequestId),
    taskIdentityVersion: taskHistoryEligible ? 2 : 0,
    taskIdExplicit: taskHistoryEligible,
    taskHistoryEligible,
    duplicateRequest: duplicateCompletion || duplicateCancellation,
    ...(cancellationStatus ? { taskCancellationStatus: cancellationStatus } : {}),
    eventType: toolName === OP.WORK_BEGIN
      ? (ok ? 'task.started' : 'task.start.rejected')
      : toolName === OP.WORK_FINISH
        ? (ok ? (duplicateCompletion ? 'task.completion.duplicate' : 'task.completion.committed') : 'task.completion.rejected')
        : toolName === OP.WORK_CANCEL
          ? (ok
            ? (cancellationPending ? 'task.cancellation.requested' : duplicateCancellation ? 'task.cancellation.duplicate' : 'task.cancellation.committed')
            : 'task.cancellation.rejected')
          : 'tool.call.completed'
  };
}

// If the live slot is already gone, the same reservation must see the
// *finished* fallback for the Exec this cancellation actually stopped.
// A prior result, a different caller or an uncertain exit is not evidence.
function matchesRetainedExec(active, terminal, stored, request, witness) {
  if (!witness?.cancelId || witness.cancelId !== request?.operationId || request.duplicateRequest === true
    || request.ok !== true || request.taskCancellationStatus !== 'cancelling'
    || !witness.operationId || !witness.startedAt || !witness.cancellationRequestedAt
    || active.activeCalls !== 0 || active.currentOperations?.length !== 0
    || active.cancellationInitiator !== 'connector_client' || witness.createdAt !== active.createdAt
    || witness.principalFingerprint !== active.principalFingerprint || !isDeepStrictEqual(witness.plan, active.plan)
    || !Array.isArray(stored.backgroundOperations)) return false;
  const matches = stored.backgroundOperations.filter(item => item?.operationId === witness.operationId);
  const exec = matches.length === 1 ? matches[0] : null;
  return exec?.tool === 'relai_exec' && exec.workId === active.id && exec.workspace === active.workspace
    && exec.noticeScope === active.principalFingerprint && exec.startedAt === witness.startedAt
    && exec.cancellationRequestedAt === witness.cancellationRequestedAt && exec.cancellationReason === terminal?.terminalReason
    && Number.isSafeInteger(witness.revision) && Number.isSafeInteger(exec.revision) && exec.revision > witness.revision
    && Date.parse(exec.completedAt) >= Date.parse(exec.cancellationRequestedAt) && Date.parse(exec.completedAt) <= terminal?.endedAt
    && exec.status === 'cancelled' && exec.phase === 'result-ready'
    && exec.result?.cancelled === true && exec.result.terminationConfirmed === true;
}

// This predicate receives the sealed history row inside the original writer
// transaction, not a handler acknowledgement. Its request audit must be
// present. Only the matching producer's commit event can advance the live
// terminal stamp while the cancellation waits for the Exec to drain.
function matchesDrainedExecCancellation(active, terminal, stored, request, witness) {
  if (active?.status !== 'running' || terminal?.status !== 'cancelled' || !active.id || !active.principalFingerprint
    || (!active.currentOperations?.some(item => item.internalOperation === OP.EXEC)
      && !matchesRetainedExec(active, terminal, stored, request, witness))
    || request?.taskId !== active.id || request.workspace !== active.workspace
    || request.eventType !== 'task.cancellation.requested' || !request.eventId || !request.auditId || !Array.isArray(stored.events)
    || !stored.events.some(event => event.eventType === 'task.cancellation.requested'
      && event.eventId === request.eventId && event.auditId === request.auditId
      && event.taskId === active.id && event.workspace === active.workspace
      && event.action === OP.WORK_CANCEL && event.ok === true)) return false;
  return stored.id === active.id && terminal.id === active.id
    && stored.sessionId === active.sessionId && terminal.sessionId === active.sessionId
    && terminal.principalFingerprint === active.principalFingerprint && stored.principalFingerprint === active.principalFingerprint
    && stored.workspace === active.workspace
    && terminal.workspace === active.workspace && isDeepStrictEqual(terminal.plan, active.plan)
    && isDeepStrictEqual(stored.plan, active.plan)
    && Date.parse(active.createdAt) <= terminal.endedAt && terminal.createdAt === active.createdAt && stored.createdAt === active.createdAt
    && stored.status === 'cancelled' && stored.endReason === 'explicit_cancellation'
    && stored.activeCalls === 0 && !stored.completedAt && !stored.completionKnown
    && terminal.endReason === stored.endReason && terminal.terminalReason === stored.terminalReason
    && terminal.cancellationInitiator === 'connector_client' && stored.cancellationInitiator === terminal.cancellationInitiator
    && Number.isSafeInteger(terminal.cancelledAt) && terminal.cancelledAt === terminal.endedAt
    && stored.cancelledAt === stored.endedAt && Date.parse(terminal.updatedAt) === terminal.endedAt
    // The live writer persists numeric milliseconds. The deferred audit
    // reducer persists ISO strings tied to its exact commit event instead.
    && ((stored.endedAt === terminal.endedAt && stored.updatedAt === terminal.updatedAt)
      || (stored.updatedAt === stored.endedAt && stored.events.some(event =>
        event.eventType === 'task.cancellation.committed' && event.action === 'cancel' && event.tool === OP.WORK_CANCEL
        && event.taskId === active.id && event.workspace === active.workspace && event.ok === true
        && event.endReason === 'explicit_cancellation' && event.ts === stored.endedAt
        && Date.parse(event.ts) >= terminal.endedAt)));
}

function withTaskIdentity(value, taskId) {
  const identity = String(taskId || '').trim();
  if (!identity) return value;
  if (value && typeof value === 'object' && !Array.isArray(value)) return { ...value, work_id: identity };
  return { ok: true, value, work_id: identity };
}

export { startTask, taskBootstrapFromSnapshot, assertKnownTask, assertTaskWorkspaceOwnership, findReusableTask, taskAttributionHint, isTerminalTaskReference, taskAuditContext, withTaskIdentity, matchesDrainedExecCancellation };

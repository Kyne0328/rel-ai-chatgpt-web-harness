
import * as crypto from 'node:crypto';
import { AsyncLocalStorage } from 'node:async_hooks';
import { combineAbortSignals } from './abortSignals.ts';
import {
  buildToolActivityDetails,
  completeProgress,
  createActivityEvent,
  deriveTaskTitle,
  incompleteProgress,
  normalizeTaskPlan,
  normalizeTaskProgress,
  sanitizeActivityEventRecord,
  sanitizeActivityMetadata,
  sanitizeCompletionSummary,
  sanitizeDisplayText,
  sanitizeTaskRecord,
  taskPlanRuntimeState
} from './taskObservability.js';
import { isTerminalTaskStatus, transitionTaskStatus } from './taskState.js';
import { TASK_RUNTIME_TERMINAL_PHASES } from './taskEvents.js';
import { DEFAULT_TASK_ACTIVITY_IDLE_MS, MAX_TASK_ACTIVITY_IDLE_MS, MIN_TASK_ACTIVITY_IDLE_MS } from './taskTiming.js';
import { canonicalTaskSnapshot, lifecycleChangedFields } from './taskLifecycle.js';
import { classifyTaskChangedFiles } from './taskSemanticProgress.js';
import { classifyTaskIntent } from './workflow/intent.js';
import { OPERATION_IDS as OP } from './tools/operationIds.js';
import { publishActivityLifecycleEvent } from './core/lifecycleEvents.ts';
const DEFAULT_TASK_IDLE_MS = DEFAULT_TASK_ACTIVITY_IDLE_MS;
const MAX_TASK_CHANGED_FILE_PREVIEW = 200;
const activityContext = new AsyncLocalStorage();
// Private to the existing Work history writer, not part of a public activity.
const installedObservationByEvent = new WeakMap();
const installedWorkObservationOf = event => installedObservationByEvent.get(event);

function createToolActivityTracker(options = {}) {
  const now = options.now || Date.now;
  const setTimer = options.setTimer || setTimeout;
  const clearTimer = options.clearTimer || clearTimeout;
  const idleMs = resolveIdleMs(options.idleMs);
  const tasksById = new Map();
  const inactiveObservationByTask = new WeakMap();
  const listeners = new Set();
  const lastEmittedTaskSnapshots = new Map();
  let activeToolCalls = 0;
  let activeConnectorCalls = 0;
  let lastTask = null;
  let revision = 0;

  function beginConnectorToolCall(details = {}) {
    if (details.trackTask === false) return beginObservedToolCall(details);
    if (isCompletedTaskRetry(details)) return beginCompletedTaskRetry(details);
    let finished = false;
    const startedAt = now();
    const scopeId = resolveScopeId(details);
    const requestedTaskId = normalizeTaskId(details.taskId);
    let task;

    if (details.createTask === true) {
      // Only the Work owner supplies this fresh reservation, never a public work_id.
      task = createTask(scopeId, details, startedAt, details.reservedBeginId);
      tasksById.set(task.id, task);
    } else {
      if (!requestedTaskId) {
        throw taskError('TASK_ID_REQUIRED', 'Task-scoped tool calls require the exact work_id returned by relai_work with action "begin".');
      }
      task = tasksById.get(requestedTaskId);
      if (!task) {
        task = createTask(scopeId, details, startedAt, requestedTaskId);
        tasksById.set(task.id, task);
      } else if (scopeId) {
        task.scopeId = scopeId;
      }
    }
    cancelCompletion(task);

    const connectorCall = details.connector !== false;
    const operationId = String(details.executionOperationId || '') || crypto.randomUUID();
    const installedObservation = details.installedWorkObservation;
    const operationAbortController = new AbortController();
    const internalOperation = String(details.internalOperation || details.tool || '');
    if (task.cancellationRequestedAt && !isCancellationControlOperation(internalOperation, details.input)) {
      throw taskError('INVALID_TASK_STATE', `Task ${task.id} is cancelling and cannot start new work.`);
    }
    const initialActivity = buildToolActivityDetails(
      internalOperation,
      details.input || {},
      null,
      null,
      { operation: details.operation, phase: 'running', metadata: { ...(details.metadata || {}), internalOperation } }
    );
    const operation = {
      id: operationId,
      tool: String(details.tool || ''),
      internalOperation,
      label: String(details.operation || initialActivity.title || defaultOperation(details.tool)),
      detail: String(details.detail || initialActivity.summary || ''),
      workspace: String(details.workspace || task.workspace || ''),
      startedAt,
      stopRequestedAt: null,
      activity: createActivityEvent({
        eventId: operationId,
        operationId,
        taskId: task.id,
        sequence: ++task.sequence,
        startedAt,
        ...initialActivity,
        tool: { name: String(details.tool || ''), operation: String(details.operation || initialActivity.title || '') }
      })
    };
    Object.defineProperty(operation, 'abortController', { value: operationAbortController, enumerable: false });

    if (task.titleSource === 'fallback' && operation.internalOperation !== OP.WORK_BEGIN) {
      task.title = deriveTaskTitle({
        tool: operation.internalOperation,
        operation: details.operation,
        workspace: details.workspace,
        ...(details.input || {})
      });
      task.titleSource = 'operation';
    }
    task.workspace = operation.workspace;
    task.correlation = mergeCorrelation(task.correlation, details.correlation, operation.workspace);
    task.lastTool = operation.tool;
    task.lastOperation = operation.label;
    task.lastOutcome = '';
    task.activeCalls += 1;
    task.calls += 1;
    task.lastActivityAt = startedAt;
    task.updatedAt = startedAt;
    const controlCall = operation.internalOperation === OP.WORK_CANCEL || operation.internalOperation === OP.WORK_STOP;
    if (!controlCall) {
      transitionTaskStatus(task, initialActivity.category === 'validation' ? 'validating' : 'running');
      task.currentStage = initialActivity.currentStage || operation.label;
      task.currentActivity = initialActivity.currentActivity || operation.detail;
      const planState = taskPlanRuntimeState(task.plan);
      task.progress = normalizeTaskProgress(planState?.progress || initialActivity.progress, task.status);
    }
    task.currentOperations.set(operationId, operation);
    task.events.push(operation.activity);
    if (task.events.length > 200) task.events.splice(0, task.events.length - 200);
    activeToolCalls += 1;
    if (connectorCall) activeConnectorCalls += 1;

    notify('started', task, {
      tool: operation.tool,
      workspace: operation.workspace,
      operation: operation.label,
      operationId,
      activityEvent: cloneActivityEvent(operation.activity)
    }, installedObservation);

    let finish;
    let requestedCompletion = null;
    const assertCompletionAvailable = () => {
      if (finished) throw taskError('INVALID_TASK_STATE', 'Cannot complete a task after the tool call has finished.');
      if (task.cancellationRequestedAt) throw taskError('INVALID_TASK_STATE', 'Cannot complete a task after cancellation has been requested.');
      if (isTerminalTaskStatus(task.status)) throw taskError('INVALID_TASK_STATE', 'Cannot complete a terminal task.');
      const conflicting = [...task.currentOperations.values()].filter(item =>
        item.id !== operationId
        && item.internalOperation !== OP.WORK_FINISH
        && item.internalOperation !== OP.WORK_STATUS
      );
      if (conflicting.length > 0) {
        throw taskError(
          'TASK_COMPLETION_IN_PROGRESS',
          'Cannot complete this task while another operation for the same task is still active.',
          { retryable: true }
        );
      }
    };
    const requestCompletion = (completion = {}) => {
      if (task.completionRequest) {
        return { taskId: task.id, scopeId: task.scopeId, duplicate: true };
      }
      assertCompletionAvailable();
      recordTaskChangedFiles(task, completion.changedFiles);
      task.completionRequest = {
        summary: sanitizeCompletionSummary(completion.summary, 2000),
        validationStatus: String(completion.validationStatus || 'passed'),
        validationLevel: String(completion.validationLevel || ''),
        validationAt: String(completion.validationAt || ''),
        changedFiles: mergeTaskChangedFiles(completion.changedFiles),
        residualChangedFiles: Array.isArray(completion.residualChangedFiles) ? completion.residualChangedFiles.map(String).filter(Boolean).slice(0, 200) : [],
        residualState: String(completion.residualState || 'clean')
      };
      requestedCompletion = task.completionRequest;
      notify('completion_requested', task, {
        tool: operation.tool,
        workspace: operation.workspace,
        operation: operation.label,
        operationId
      });
      return { taskId: task.id, scopeId: task.scopeId, duplicate: false };
    };
    const update = (patch = {}) => {
      if (finished) return;
      const current = task.currentOperations.get(operationId);
      if (!current || isTerminalTaskStatus(task.status) || task.cancellationRequestedAt) return;
      if (patch.operation != null) current.label = sanitizeDisplayText(patch.operation, 200);
      if (patch.detail != null) current.detail = sanitizeDisplayText(patch.detail, 500);
      if (patch.summary != null) current.detail = sanitizeDisplayText(patch.summary, 500);
      if (patch.workspace != null) current.workspace = sanitizeDisplayText(patch.workspace, 200);
      if (patch.tool != null) current.tool = sanitizeDisplayText(patch.tool, 200);
      recordTaskChangedFiles(task, patch.changedFiles, patch.metadata?.changedFiles, patch.activity?.metadata?.changedFiles);
      applyActivityPatch(current.activity, patch.activity && typeof patch.activity === 'object' ? patch.activity : patch);
      task.workspace = current.workspace || task.workspace;
      task.lastTool = current.tool || task.lastTool;
      task.lastOperation = current.label || task.lastOperation;
      task.lastActivityAt = now();
      task.updatedAt = task.lastActivityAt;
      task.currentStage = sanitizeDisplayText(patch.currentStage || current.activity?.title || task.currentStage || 'Running tool', 500);
      task.currentActivity = sanitizeDisplayText(patch.currentActivity || current.activity?.summary || current.detail || task.currentActivity || '', 500);
      if (patch.plan !== undefined) {
        task.plan = normalizeTaskPlan(patch.plan);
        const planState = taskPlanRuntimeState(task.plan);
        if (planState) {
          task.currentStage = planState.currentStage;
          task.currentActivity = planState.currentActivity;
          task.progress = normalizeTaskProgress(planState.progress, task.status);
        } else {
          task.progress = { mode: 'indeterminate', label: 'No task plan' };
        }
      }
      if (patch.status && !isTerminalTaskStatus(task.status)) {
        transitionTaskStatus(task, patch.status, { blockedMeansApproval: true });
      }
      if (patch.progress && patch.plan === undefined && !taskPlanRuntimeState(task.plan)) {
        task.progress = normalizeTaskProgress(patch.progress, task.status);
      }
      finish.operation = task.lastOperation;
      notify('progress', task, {
        tool: current.tool,
        workspace: current.workspace,
        operation: current.label,
        detail: current.detail,
        operationId,
        activityEvent: cloneActivityEvent(current.activity)
      });
    };

    finish = (result = {}) => {
      if (finished) return;
      finished = true;
      const finishedAt = now();
      const current = task.currentOperations.get(operationId) || operation;
      const terminalBeforeFinish = isTerminalTaskStatus(task.status);
      task.currentOperations.delete(operationId);
      task.activeCalls = Math.max(0, task.activeCalls - 1);
      task.lastTool = current.tool || task.lastTool;
      task.workspace = current.workspace || task.workspace;
      task.lastOperation = current.label || task.lastOperation;
      task.lastActivityAt = finishedAt;
      task.updatedAt = finishedAt;
      const completionActivity = result.activity && typeof result.activity === 'object'
        ? result.activity
        : buildToolActivityDetails(current.internalOperation || current.tool, {}, null, result.ok === false ? { message: result.error } : null, {
            operation: current.label,
            phase: 'complete'
          });
      const rawChangedFiles = uniqueTaskChangedFiles(
        result.changedFiles,
        result.taskOwnedChangedFiles,
        result.activity?.changedFiles,
        result.activity?.metadata?.changedFiles
      );
      const reportedChangedFileCount = Math.max(
        0,
        Number(result.changedFileCount || 0),
        Number(result.activity?.metadata?.changedFileCount || 0),
        rawChangedFiles.length
      );
      applyActivityPatch(current.activity, completionActivity);
      const terminalLabel = sanitizeDisplayText(completionActivity.title || current.activity?.title, 200);
      if (terminalLabel) {
        current.label = terminalLabel;
        task.lastOperation = terminalLabel;
        if (current.activity?.tool) current.activity.tool.operation = terminalLabel;
      }
      recordTaskChangedFiles(task, rawChangedFiles, current.activity?.metadata?.changedFiles);
      task.changedFileCount = Math.max(Number(task.changedFileCount || 0), reportedChangedFileCount);
      current.activity.status = terminalBeforeFinish && task.status === 'cancelled' && current.internalOperation !== OP.WORK_CANCEL
        ? 'cancelled'
        : completedActivityStatus(result, completionActivity);
      const blockedResult = current.activity.status === 'blocked';
      const validationStatus = String(current.activity?.metadata?.validationStatus || '');
      const validationTool = current.internalOperation === OP.VALIDATE_CHECKS;
      const recoverableValidationFailure = validationTool && ['failed', 'not_run'].includes(validationStatus);
      if (!terminalBeforeFinish && result.ok === false && !blockedResult && !recoverableValidationFailure) task.failures += 1;
      if (!terminalBeforeFinish) task.lastOutcome = blockedResult ? 'blocked' : result.ok === false ? 'failed' : 'succeeded';
      current.activity.completedAt = new Date(finishedAt).toISOString();
      current.activity.durationMs = Math.max(0, finishedAt - startedAt);
      const queueWaitMs = Number(current.activity?.metadata?.waitMs || 0);
      if (queueWaitMs > 0 && !/waited\s/i.test(current.activity.summary || '')) {
        current.activity.summary = `${current.activity.summary || 'Operation completed.'} Waited ${formatWait(queueWaitMs)} for the workspace execution queue.`;
      }
      if (!terminalBeforeFinish) {
        const planState = taskPlanRuntimeState(task.plan);
        const restorePlanState = Boolean(planState && (task.activeCalls === 0 || current.internalOperation === OP.WORK_PLAN));
        task.currentStage = (restorePlanState ? planState.currentStage : completionActivity.currentStage) || task.currentStage;
        task.currentActivity = (restorePlanState ? planState.currentActivity : completionActivity.currentActivity) || current.activity.summary || task.currentActivity;
        task.progress = normalizeTaskProgress(planState?.progress || completionActivity.progress || task.progress, task.status);
        task.successes += result.ok === false ? 0 : 1;
        task.errorSummary = result.ok === false && !blockedResult
          ? sanitizeDisplayText(result.error || current.activity.error?.message || '', 500)
          : '';
      }
      if (result.ok === false && requestedCompletion && task.completionRequest === requestedCompletion) task.completionRequest = null;
      if (!terminalBeforeFinish && task.activeCalls === 0 && !task.completionRequest) {
        const rejectedTaskStart = current.internalOperation === OP.WORK_BEGIN && result.ok === false && !blockedResult;
        if (task.cancellationRequestedAt) {
          if (task.cancellationExternalPending !== true) finalizeTaskCancellation(task, finishedAt, installedObservation);
        } else if (rejectedTaskStart) {
          transitionTaskStatus(task, 'failed');
          task.endReason = 'task_start_rejected';
          task.terminalReason = task.errorSummary || 'The work session could not be started.';
          task.endedAt = finishedAt;
          task.currentStage = 'Could not start';
          task.currentActivity = task.errorSummary || task.currentActivity;
          task.progress = { mode: 'indeterminate', label: 'Task could not be started' };
        } else if (recoverableValidationFailure) {
          transitionTaskStatus(task, 'validation_failed');
          task.currentStage = 'Validation failed';
          task.progress = incompleteProgress(task.progress, task.status, 'Fix issues and revalidate');
        } else if (current.activity.status === 'blocked') {
          transitionTaskStatus(task, 'blocked');
          task.currentStage = 'Blocked';
          task.progress = { mode: 'indeterminate', label: 'Blocked' };
        } else {
          transitionTaskStatus(task, 'planning');
          const preserveWorkflowProgress = task.progress?.mode === 'determinate';
          if (!preserveWorkflowProgress) {
            task.currentStage = 'Planning next step';
            task.progress = { mode: 'indeterminate', label: 'Waiting for the next task step' };
          }
        }
      }
      activeToolCalls = Math.max(0, activeToolCalls - 1);
      if (connectorCall) activeConnectorCalls = Math.max(0, activeConnectorCalls - 1);
      finish.operation = task.lastOperation;
      if (terminalBeforeFinish) lastTask = buildTerminalTaskSnapshot(task);

      notify('finished', task, {
        tool: task.lastTool,
        workspace: task.workspace,
        operation: task.lastOperation,
        operationId,
        ok: result.ok !== false,
        error: String(result.error || ''),
        durationMs: Math.max(0, finishedAt - startedAt),
        activityEvent: cloneActivityEvent(current.activity)
      }, installedObservation);
      if (task.activeCalls === 0) {
        if (isTerminalTaskStatus(task.status)) {
          lastTask = buildTerminalTaskSnapshot(task);
          removeTask(task);
        } else if (task.completionRequest) completeTask(task.id, installedObservation);
        else scheduleInactivity(task, installedObservation);
      }
    };

    finish.taskId = task.id;
    finish.scopeId = scopeId;
    finish.operationId = operationId;
    finish.operation = operation.label;
    finish.update = update;
    finish.requestCompletion = requestCompletion;
    finish.assertCompletionAvailable = assertCompletionAvailable;
    finish.signal = combineAbortSignals(task.abortController.signal, operationAbortController.signal);
    return finish;
  }

  function beginCompletedTaskRetry(details = {}) {
    const finish = beginObservedToolCall(details);
    const taskId = normalizeTaskId(details.taskId);
    finish.taskId = taskId;
    finish.requestCompletion = () => ({
      taskId,
      scopeId: finish.scopeId,
      duplicate: true
    });
    return finish;
  }

  function beginObservedToolCall(details = {}) {
    let finished = false;
    const startedAt = now();
    const connectorCall = details.connector !== false;
    const scopeId = resolveScopeId(details);
    const operationId = String(details.executionOperationId || '') || crypto.randomUUID();
    const internalOperation = String(details.internalOperation || details.tool || '');
    const initialActivity = buildToolActivityDetails(
      internalOperation,
      details.input || {},
      null,
      null,
      { operation: details.operation, phase: 'running', metadata: { ...(details.metadata || {}), internalOperation } }
    );
    const operation = {
      id: operationId,
      tool: String(details.tool || ''),
      internalOperation,
      label: String(details.operation || initialActivity.title || defaultOperation(details.tool)),
      detail: String(details.detail || initialActivity.summary || ''),
      workspace: String(details.workspace || ''),
      startedAt,
      activity: createActivityEvent({
        eventId: operationId,
        operationId,
        startedAt,
        ...initialActivity,
        tool: { name: String(details.tool || ''), operation: String(details.operation || initialActivity.title || '') }
      })
    };

    activeToolCalls += 1;
    if (connectorCall) activeConnectorCalls += 1;
    notifyObserved('started', {
      scopeId,
      tool: operation.tool,
      workspace: operation.workspace,
      operation: operation.label,
      operationId,
      activityEvent: cloneActivityEvent(operation.activity)
    });

    let finish;
    const update = (patch = {}) => {
      if (finished) return;
      if (patch.operation != null) operation.label = String(patch.operation);
      if (patch.detail != null) operation.detail = String(patch.detail);
      if (patch.workspace != null) operation.workspace = String(patch.workspace);
      if (patch.tool != null) operation.tool = String(patch.tool);
      applyActivityPatch(operation.activity, {
        ...(patch.metadata !== undefined ? { metadata: patch.metadata } : {}),
        ...(patch.operation != null ? { title: operation.label } : {}),
        ...(patch.detail != null ? { summary: operation.detail } : {}),
        tool: { name: operation.tool, operation: operation.label }
      });
      finish.operation = operation.label;
      notifyObserved('progress', {
        scopeId,
        tool: operation.tool,
        workspace: operation.workspace,
        operation: operation.label,
        detail: operation.detail,
        operationId,
        activityEvent: cloneActivityEvent(operation.activity)
      });
    };

    finish = (result = {}) => {
      if (finished) return;
      finished = true;
      const finishedAt = now();
      const completionActivity = result.activity && typeof result.activity === 'object'
        ? result.activity
        : buildToolActivityDetails(internalOperation, {}, null, result.ok === false ? { message: result.error } : null, {
            operation: operation.label,
            phase: 'complete'
          });
      applyActivityPatch(operation.activity, completionActivity);
      const terminalLabel = sanitizeDisplayText(completionActivity.title || operation.activity?.title, 200);
      if (terminalLabel) {
        operation.label = terminalLabel;
        if (operation.activity?.tool) operation.activity.tool.operation = terminalLabel;
      }
      operation.activity.status = completedActivityStatus(result, completionActivity);
      operation.activity.completedAt = new Date(finishedAt).toISOString();
      operation.activity.durationMs = Math.max(0, finishedAt - startedAt);
      activeToolCalls = Math.max(0, activeToolCalls - 1);
      if (connectorCall) activeConnectorCalls = Math.max(0, activeConnectorCalls - 1);
      finish.operation = operation.label;
      notifyObserved('finished', {
        scopeId,
        tool: operation.tool,
        workspace: operation.workspace,
        operation: operation.label,
        operationId,
        ok: result.ok !== false,
        error: String(result.error || ''),
        durationMs: Math.max(0, finishedAt - startedAt),
        activityEvent: cloneActivityEvent(operation.activity)
      });
    };

    finish.taskId = '';
    finish.scopeId = scopeId;
    finish.operationId = operationId;
    finish.operation = operation.label;
    finish.update = update;
    finish.requestCompletion = () => {
      throw taskError('TASK_ID_REQUIRED', 'Task completion requires an explicit work_id returned by relai_work with action "begin".');
    };
    return finish;
  }

  function createTask(scopeId, details, timestamp, requestedTaskId = '') {
    const id = requestedTaskId || crypto.randomUUID();
    const resumed = requestedTaskId && details.resumeTask && typeof details.resumeTask === 'object'
      ? canonicalTaskSnapshot(details.resumeTask)
      : null;
    const explicitTitle = String(details.title || '').trim();
    const resumedTitle = String(resumed?.title || '').trim();
    const objective = sanitizeDisplayText(details.objective || resumed?.objective, 500);
    const contextSummary = sanitizeDisplayText(details.contextSummary || resumed?.contextSummary, 3000);
    const calls = Math.max(0, Number(resumed?.toolCallCount ?? resumed?.calls ?? 0));
    const failures = Math.max(0, Number(resumed?.failedToolCallCount ?? resumed?.failures ?? 0));
    const successes = Math.max(0, Number(resumed?.successfulToolCallCount ?? Math.max(0, calls - failures)));
    const events = Array.isArray(resumed?.events) ? resumed.events.slice(-200) : [];
    const sequence = Math.max(calls, ...events.map(event => Math.max(0, Number(event?.sequence || 0))));
    const resumedStartedAt = Date.parse(String(resumed?.startedAtIso || resumed?.startedAt || ''));
    const plan = resumed?.plan ? normalizeTaskPlan(resumed.plan) : undefined;
    const resumedChangedFiles = uniqueTaskChangedFiles(resumed?.changedFiles);
    const resumedChangedFileClasses = classifyTaskChangedFiles(resumedChangedFiles);
    return {
      id,
      scopeId,
      title: deriveTaskTitle({
        title: explicitTitle || resumedTitle,
        objective,
        tool: details.internalOperation || details.tool,
        operation: details.operation,
        workspace: details.workspace || resumed?.workspace,
        ...(details.input || {})
      }),
      titleSource: explicitTitle ? 'explicit' : resumedTitle ? 'resume' : objective ? 'objective' : String(details.internalOperation || '') === OP.WORK_BEGIN ? 'fallback' : 'operation',
      objective,
      contextSummary,
      intent: resumed?.intent || classifyTaskIntent(objective),
      correlation: mergeCorrelation(resumed?.correlation || {}, details.correlation, details.workspace || resumed?.workspace),
      principalFingerprint: String(details.principalFingerprint || resumed?.principalFingerprint || ''),
      status: resumed?.status === 'inactive' ? String(resumed.resumeStatus || 'planning') : String(resumed?.status || 'queued'),
      progress: normalizeTaskProgress(resumed?.progress || { mode: 'indeterminate', label: resumed ? 'Planning task' : 'Queued' }, resumed?.status === 'inactive' ? resumed.resumeStatus || 'planning' : resumed?.status || 'queued'),
      plan,
      currentStage: String(resumed?.currentStage || (resumed ? 'Planning' : 'Queued')),
      currentActivity: String(details.operation || resumed?.currentActivity || ''),
      activeCalls: 0,
      calls,
      successes,
      failures,
      sequence,
      events,
      changedFiles: resumedChangedFiles.slice(0, MAX_TASK_CHANGED_FILE_PREVIEW),
      changedFileSet: new Set(resumedChangedFiles),
      changedFileCount: Math.max(Number(resumed?.changedFileCount || 0), resumedChangedFiles.length),
      productChangedFileCount: Math.max(Number(resumed?.productChangedFileCount || 0), resumedChangedFileClasses.productChangedFileCount),
      supportArtifactCount: Math.max(Number(resumed?.supportArtifactCount || 0), resumedChangedFileClasses.supportArtifactCount),
      errorSummary: String(resumed?.errorSummary || ''),
      workspace: String(details.workspace || resumed?.workspace || ''),
      lastTool: String(resumed?.lastTool || details.tool || ''),
      lastOperation: String(resumed?.lastOperation || resumed?.operation || details.operation || defaultOperation(details.tool)),
      lastOutcome: String(resumed?.lastOutcome || ''),
      completionRequest: null,
      abortController: new AbortController(),
      endReason: '',
      terminalReason: '',
      endedAt: null,
      cancelledAt: null,
      cancellationRequestedAt: null,
      cancellationReason: '',
      cancellationInitiator: '',
      cancellationExternalPending: false,
      createdAt: Number.isFinite(Date.parse(String(resumed?.createdAt || ''))) ? Date.parse(String(resumed.createdAt)) : timestamp,
      startedAt: Number.isFinite(resumedStartedAt) ? resumedStartedAt : timestamp,
      updatedAt: timestamp,
      lastActivityAt: timestamp,
      completionTimer: null,
      currentOperations: new Map()
    };
  }

  function removeTask(task) {
    tasksById.delete(task.id);
  }

  function isCompletedTaskRetry(details = {}) {
    return String(details.internalOperation || details.tool || '') === OP.WORK_FINISH
      && Boolean(normalizeTaskId(details.taskId))
      && details.resumeTask?.status === 'completed';
  }

  function cancelTask(taskId, details = {}) {
    const id = normalizeTaskId(taskId);
    const task = tasksById.get(id);
    if (!task) {
      if (lastTask?.taskId === id && lastTask.status === 'cancelled') {
        return cancellationResult(lastTask, true);
      }
      throw taskError('TASK_NOT_FOUND', 'The supplied work_id is not an active cancellable task.');
    }
    if (task.status === 'cancelled') return cancellationResult(buildTerminalTaskSnapshot(task), true);
    if (isTerminalTaskStatus(task.status)) throw taskError('INVALID_TASK_STATE', `Task ${id} is already ${task.status}.`);

    cancelCompletion(task);
    const requestedAt = now();
    const reason = sanitizeDisplayText(details.reason || 'Task cancelled by request.', 500) || 'Task cancelled by request.';
    const duplicate = Boolean(task.cancellationRequestedAt);
    if (!duplicate) {
      task.cancellationRequestedAt = requestedAt;
      task.cancellationReason = reason;
      task.cancellationInitiator = sanitizeDisplayText(details.initiator || 'client', 80) || 'client';
      task.cancellationExternalPending = details.externalPending === true;
      task.currentStage = 'Cancelling';
      task.currentActivity = reason;
      task.lastOutcome = 'cancelling';
      task.lastActivityAt = requestedAt;
      task.updatedAt = requestedAt;
      task.completionRequest = null;
      for (const operation of task.currentOperations.values()) {
        if (operation.internalOperation === OP.WORK_CANCEL) continue;
        operation.stopRequestedAt = requestedAt;
        operation.activity.status = 'stopping';
        operation.activity.summary = sanitizeDisplayText(`${operation.activity.summary || operation.label || 'Operation'} Cancellation requested: ${reason}`, 500);
      }
      if (!task.abortController.signal.aborted) task.abortController.abort(new Error(reason));
      notify('cancellation_requested', task, {
        task: taskSnapshot(task),
        terminalReason: reason,
        initiator: task.cancellationInitiator
      });
    }
    const ownedOperationStillRunning = [...task.currentOperations.values()]
      .some(operation => operation.internalOperation !== OP.WORK_CANCEL);
    if (!ownedOperationStillRunning && task.cancellationExternalPending !== true) finalizeTaskCancellation(task, requestedAt);
    return cancellationResult(task.status === 'cancelled' ? buildTerminalTaskSnapshot(task) : taskSnapshot(task), duplicate);
  }

  function releaseTaskCancellationHold(taskId) {
    const id = normalizeTaskId(taskId);
    const task = tasksById.get(id);
    if (!task || !task.cancellationRequestedAt) return false;
    task.cancellationExternalPending = false;
    const ownedOperationStillRunning = [...task.currentOperations.values()]
      .some(operation => operation.internalOperation !== OP.WORK_CANCEL);
    if (!ownedOperationStillRunning) finalizeTaskCancellation(task, now());
    return true;
  }

  function finalizeTaskCancellation(task, endedAt = now(), installedObservation) {
    if (task.status === 'cancelled') return buildTerminalTaskSnapshot(task);
    transitionTaskStatus(task, 'cancelled');
    const reason = task.cancellationReason || 'Task cancelled by request.';
    task.endReason = 'explicit_cancellation';
    task.terminalReason = reason;
    task.endedAt = endedAt;
    task.cancelledAt = endedAt;
    task.currentStage = 'Cancelled';
    task.currentActivity = reason;
    task.lastOutcome = 'cancelled';
    task.lastActivityAt = endedAt;
    task.updatedAt = endedAt;
    lastTask = buildTerminalTaskSnapshot(task);
    notify('cancelled', task, {
      task: lastTask,
      endReason: task.endReason,
      terminalReason: reason,
      initiator: task.cancellationInitiator
    }, installedObservation);
    if (task.activeCalls === 0) removeTask(task);
    return lastTask;
  }

  function stopTaskOperations(taskId, details = {}) {
    const id = normalizeTaskId(taskId);
    const task = tasksById.get(id);
    if (!task) throw taskError('TASK_NOT_FOUND', 'The supplied work_id is not an active task.');
    if (isTerminalTaskStatus(task.status)) throw taskError('INVALID_TASK_STATE', `Task ${id} is already ${task.status}.`);

    const requestedOperationId = sanitizeDisplayText(details.operationId, 200);
    const excludeOperationId = sanitizeDisplayText(details.excludeOperationId, 200);
    const reason = sanitizeDisplayText(details.reason || 'Running operation stopped by request.', 500) || 'Running operation stopped by request.';
    const stoppedAt = now();
    const candidates = [...task.currentOperations.values()].filter(operation => {
      if (operation.id === excludeOperationId) return false;
      if (operation.internalOperation === OP.WORK_STOP || operation.internalOperation === OP.WORK_CANCEL) return false;
      return !requestedOperationId || operation.id === requestedOperationId;
    });
    const stoppedOperationIds = [];
    for (const operation of candidates) {
      const controller = operation.abortController;
      if (!controller || controller.signal.aborted) continue;
      operation.stopRequestedAt = stoppedAt;
      operation.activity.status = 'stopping';
      operation.activity.summary = sanitizeDisplayText(`${operation.activity.summary || operation.label || 'Operation'} Stop requested: ${reason}`, 500);
      controller.abort(new Error(reason));
      stoppedOperationIds.push(operation.id);
    }
    task.lastActivityAt = stoppedAt;
    task.updatedAt = stoppedAt;
    if (stoppedOperationIds.length) {
      task.currentStage = 'Stopping operation';
      task.currentActivity = requestedOperationId
        ? 'Stopping the selected running operation.'
        : `Stopping ${stoppedOperationIds.length} running operation${stoppedOperationIds.length === 1 ? '' : 's'}.`;
      notify('progress', task, {
        operation: 'Stop running operations',
        operationId: excludeOperationId,
        stoppedOperationIds: [...stoppedOperationIds]
      });
    }
    return {
      taskId: task.id,
      status: task.status,
      duplicate: stoppedOperationIds.length === 0,
      requestedOperationId: requestedOperationId || undefined,
      stoppedOperationIds,
      stoppedOperationCount: stoppedOperationIds.length
    };
  }

  function cancellationResult(task, duplicate) {
    const terminal = task.status === 'cancelled';
    return {
      taskId: task.taskId || task.id,
      status: terminal ? 'cancelled' : 'cancelling',
      duplicate,
      endReason: terminal ? (task.endReason || 'explicit_cancellation') : 'cancellation_requested',
      terminalReason: task.terminalReason || task.cancellationReason || task.currentActivity || 'Task cancellation requested.',
      endedAt: terminal ? (task.endedAt || null) : null,
      cancelledAt: terminal ? (task.cancelledAt || task.endedAt || null) : null,
      progress: normalizeTaskProgress(task.progress, terminal ? 'cancelled' : task.status)
    };
  }

  function buildTerminalTaskSnapshot(task) {
    const endedAt = Number(task.endedAt || now());
    return sanitizeTaskRecord({
      ...taskSnapshot(task),
      state: 'ended',
      status: task.status,
      completionKnown: task.status === 'completed',
      endReason: task.endReason || (task.status === 'cancelled' ? 'explicit_cancellation' : 'terminal'),
      terminalReason: task.terminalReason || task.currentActivity,
      cancellationInitiator: task.cancellationInitiator || undefined,
      endedAt,
      cancelledAt: task.cancelledAt || undefined,
      completedAt: task.status === 'completed' ? endedAt : undefined,
      updatedAt: new Date(task.updatedAt || endedAt).toISOString(),
      durationMs: Math.max(0, endedAt - task.startedAt)
    });
  }

  function resolveScopeId(details) {
    const explicit = String(details.scopeId || '').trim();
    if (explicit) return explicit;
    const workspace = String(details.workspace || '').trim();
    if (workspace) return `workspace:${workspace}`;
    return 'connector:default';
  }

  function scheduleInactivity(task, installedObservation) {
    cancelCompletion(task);
    if (installedObservation) inactiveObservationByTask.set(task, installedObservation);
    else inactiveObservationByTask.delete(task);
    task.completionTimer = setTimer(() => closeInactiveSession(task.id), idleMs);
    task.completionTimer?.unref?.();
  }

  function closeInactiveSession(taskId) {
    const task = tasksById.get(taskId);
    if (!task || task.activeCalls > 0) return;
    cancelCompletion(task);
    const inactiveAt = now();
    const resumeStatus = task.status;
    const status = transitionTaskStatus(task, 'inactive');
    removeTask(task);
    const fileStats = taskChangedFileStats(task);
    lastTask = sanitizeTaskRecord({
      taskId: task.id,
      sessionId: task.id,
      id: task.id,
      title: task.title,
      objective: task.objective,
      contextSummary: task.contextSummary,
      intent: task.intent,
      status,
      resumeStatus,
      progress: normalizeTaskProgress(task.progress, status),
      plan: task.plan,
      currentStage: 'Inactive',
      currentActivity: task.currentActivity,
      calls: task.calls,
      toolCallCount: task.calls,
      successfulToolCallCount: task.successes,
      failedToolCallCount: task.failures,
      failures: task.failures,
      ...fileStats,
      workspace: task.workspace,
      lastTool: task.lastTool,
      operation: task.lastOperation,
      lastOutcome: task.lastOutcome,
      errorSummary: task.errorSummary,
      correlation: { ...task.correlation },
      createdAt: new Date(task.createdAt).toISOString(),
      startedAt: task.startedAt,
      startedAtIso: new Date(task.startedAt).toISOString(),
      updatedAt: new Date(inactiveAt).toISOString(),
      lastActivityAt: task.lastActivityAt,
      inactiveAt: new Date(inactiveAt).toISOString(),
      endedAt: null,
      completedAt: null,
      cancelledAt: null,
      durationMs: Math.max(0, inactiveAt - task.startedAt),
      activeCalls: 0,
      currentOperations: [],
      events: task.events
    });
    notify('inactive', task, { task: lastTask }, inactiveObservationByTask.get(task));
  }

  function completeTask(taskId, installedObservation) {
    const task = tasksById.get(taskId);
    if (!task || task.activeCalls > 0 || !task.completionRequest) return;
    cancelCompletion(task);
    const completedAt = now();
    const completion = task.completionRequest;
    const status = transitionTaskStatus(task, 'completed');
    removeTask(task);
    recordTaskChangedFiles(task, completion.changedFiles);
    const fileStats = taskChangedFileStats(task);
    lastTask = sanitizeTaskRecord({
      taskId: task.id,
      principalFingerprint: task.principalFingerprint,
      sessionId: task.id,
      id: task.id,
      title: task.title,
      objective: task.objective,
      contextSummary: task.contextSummary,
      intent: task.intent,
      status,
      progress: completeProgress('Task completed'),
      plan: task.plan,
      currentStage: 'Completed',
      currentActivity: completion.summary || task.currentActivity,
      completionKnown: true,
      endReason: 'explicit_completion',
      summary: completion.summary,
      resultSummary: completion.summary,
      validationStatus: completion.validationStatus,
      validationLevel: completion.validationLevel,
      validationAt: completion.validationAt,
      ...fileStats,
      residualChangedFiles: completion.residualChangedFiles,
      residualState: completion.residualState,
      calls: task.calls,
      toolCallCount: task.calls,
      successfulToolCallCount: task.successes,
      failedToolCallCount: task.failures,
      failures: task.failures,
      workspace: task.workspace,
      lastTool: task.lastTool,
      operation: task.lastOperation,
      lastOutcome: task.lastOutcome,
      errorSummary: task.errorSummary,
      correlation: { ...task.correlation },
      createdAt: new Date(task.createdAt).toISOString(),
      startedAt: task.startedAt,
      startedAtIso: new Date(task.startedAt).toISOString(),
      updatedAt: new Date(completedAt).toISOString(),
      endedAt: completedAt,
      completedAt,
      completedAtIso: new Date(completedAt).toISOString(),
      durationMs: Math.max(0, completedAt - task.startedAt),
      terminalReason: 'Task completion was accepted explicitly.',
      events: task.events
    });
    notify('completed', task, { task: lastTask, endReason: lastTask.endReason }, installedObservation);
  }

  function cancelCompletion(task) {
    if (task.completionTimer == null) return;
    clearTimer(task.completionTimer);
    task.completionTimer = null;
  }

  function onToolActivity(listener) {
    if (typeof listener !== 'function') throw new TypeError('Tool activity listener must be a function.');
    listeners.add(listener);
    return () => listeners.delete(listener);
  }

  function reapInactiveTasks() {
    const timestamp = now();
    const inactiveTaskIds = [...tasksById.values()]
      .filter(task => task.activeCalls === 0 && !task.completionRequest && timestamp - task.lastActivityAt >= idleMs)
      .map(task => task.id);
    for (const taskId of inactiveTaskIds) closeInactiveSession(taskId);
  }

  // The existing live Work object adopts only the matched durable scope
  // committed by its Work writer, never a competing progress/terminal update.
  // This check is synchronous inside the DB transaction; the returned
  // publisher runs only after COMMIT, before the event loop can schedule a writer.
  function prepareCommittedWorkScope(previous, next) {
    const task = tasksById.get(previous.id);
    if (!task) return () => {};
    if (task.principalFingerprint !== previous.principalFingerprint
      || (task.workspace || '') !== (previous.workspace || '')
      || Number(task.plan?.revision || 0) !== Number(previous.plan?.revision || 0)
      || JSON.stringify(task.plan?.steps || []) !== JSON.stringify(previous.plan?.steps || [])
      || task.cancellationRequestedAt || task.completionRequest || isTerminalTaskStatus(task.status)) {
      throw taskError('TASK_HISTORY_WRITE_CONFLICT', 'Live Work changed before its committed scope could be installed.');
    }
    return () => {
      task.workspace = next.workspace;
      if (next.plan) {
        task.plan = next.plan;
        const details = taskPlanRuntimeState(task.plan);
        if (details) {
          task.currentStage = details.currentStage;
          task.currentActivity = details.currentActivity;
          task.progress = normalizeTaskProgress(details.progress, task.status);
        }
      }
    };
  }

  // An owner deciding whether to stop a live listener must not invoke the
  // activity projection: it can reap inactive tasks and publish history.
  function hasLiveToolWork() {
    return activeToolCalls !== 0 || activeConnectorCalls !== 0 || tasksById.size !== 0;
  }

  function getToolActivity() {
    reapInactiveTasks();
    const tasks = [...tasksById.values()]
      .map(taskSnapshot)
      .sort((left, right) => left.startedAt - right.startedAt);
    const primary = tasks.find(task => task.activeCalls > 0) || tasks[0] || null;
    return {
      state: activeToolCalls > 0 ? 'working' : tasks.length ? 'waiting' : 'idle',
      completionKnown: false,
      revision,
      activeConnectorCalls,
      activeCalls: activeToolCalls,
      activeTaskCount: tasks.length,
      tasks,
      taskId: primary?.id || lastTask?.taskId || '',
      calls: primary?.calls || 0,
      failures: primary?.failures || 0,
      workspace: tasks.length === 1 ? primary?.workspace || '' : '',
      tool: primary?.lastTool || '',
      operation: primary?.operation || '',
      startedAt: primary?.startedAt || null,
      lastTask
    };
  }

  function taskSnapshot(task) {
    const currentOperations = [...task.currentOperations.values()]
      .map(item => ({ ...item }))
      .sort((left, right) => left.startedAt - right.startedAt);
    const current = currentOperations[0] || null;
    const fileStats = taskChangedFileStats(task);
    return canonicalTaskSnapshot({
      id: task.id,
      taskId: task.id,
      sessionId: task.id,
      scopeId: task.scopeId,
      title: task.title,
      objective: task.objective,
      contextSummary: task.contextSummary,
      intent: task.intent,
      status: task.status,
      state: task.activeCalls > 0 ? 'working' : 'waiting',
      progress: normalizeTaskProgress(task.progress, task.status),
      plan: task.plan,
      currentStage: task.currentStage,
      currentActivity: task.currentActivity,
      completionKnown: false,
      activeCalls: task.activeCalls,
      calls: task.calls,
      toolCallCount: task.calls,
      successfulToolCallCount: task.successes,
      failedToolCallCount: task.failures,
      failures: task.failures,
      ...fileStats,
      workspace: task.workspace,
      tool: current?.tool || task.lastTool,
      lastTool: task.lastTool,
      operation: current?.label || task.lastOperation,
      lastOperation: task.lastOperation,
      lastOutcome: task.lastOutcome,
      errorSummary: task.errorSummary,
      correlation: { ...task.correlation },
      principalFingerprint: task.principalFingerprint,
      currentOperations,
      events: task.events,
      createdAt: new Date(task.createdAt).toISOString(),
      startedAt: task.startedAt,
      startedAtIso: new Date(task.startedAt).toISOString(),
      updatedAt: new Date(task.updatedAt).toISOString(),
      lastActivityAt: task.lastActivityAt,
      endReason: task.endReason || undefined,
      terminalReason: task.terminalReason || undefined,
      endedAt: task.endedAt || undefined,
      cancelledAt: task.cancelledAt || undefined,
      cancellationInitiator: task.cancellationInitiator || undefined
    }, { eventsAlreadySanitized: true });
  }

  function notify(phase, task, extras = {}, installedObservation) {
    emitActivity({
      phase,
      taskId: task.id,
      scopeId: task.scopeId,
      taskActiveCalls: task.activeCalls,
      taskCalls: task.calls,
      taskFailures: task.failures,
      ...extras
    }, task.id, installedObservation);
  }

  function notifyObserved(phase, extras = {}) {
    emitActivity({
      phase,
      taskId: '',
      taskActiveCalls: 0,
      taskCalls: 0,
      taskFailures: 0,
      ...extras
    });
  }

  function emitActivity(extras = {}, eventTaskId = '', installedObservation) {
    revision += 1;
    const liveTask = eventTaskId ? tasksById.get(eventTaskId) : null;
    const eventTask = extras.task
      ? canonicalTaskSnapshot(extras.task)
      : liveTask ? taskSnapshot(liveTask) : null;
    const previousTask = eventTaskId ? lastEmittedTaskSnapshots.get(eventTaskId) || null : null;
    const changedFields = eventTask ? lifecycleChangedFields(previousTask, eventTask) : [];
    if (eventTaskId && eventTask) lastEmittedTaskSnapshots.set(eventTaskId, eventTask);
    if (eventTaskId && !eventTask && TASK_RUNTIME_TERMINAL_PHASES.includes(extras.phase)) lastEmittedTaskSnapshots.delete(eventTaskId);
    const snapshot = Object.freeze({
      revision,
      activeConnectorCalls,
      activeCalls: activeToolCalls,
      activeTaskCount: tasksById.size,
      changedFields,
      ...(eventTask ? { task: eventTask } : {}),
      ...extras
    });
    if (installedObservation) installedObservationByEvent.set(snapshot, installedObservation);
    publishActivityLifecycleEvent(snapshot);
    for (const listener of listeners) {
      try {
        listener(snapshot);
      } catch (error) {
        if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] tool activity listener:', error);
      }
    }
  }

  function reset() {
    for (const task of tasksById.values()) {
      cancelCompletion(task);
      if (!task.abortController.signal.aborted) task.abortController.abort(new Error('Task tracker reset.'));
    }
    tasksById.clear();
    lastEmittedTaskSnapshots.clear();
    activeToolCalls = 0;
    activeConnectorCalls = 0;
    lastTask = null;
    revision += 1;
  }

  return {
    beginConnectorToolCall,
    cancelTask,
    releaseTaskCancellationHold,
    stopTaskOperations,
    onToolActivity,
    prepareCommittedWorkScope,
    hasLiveToolWork,
    getToolActivity,
    reset,
    idleMs
  };
}

function uniqueTaskChangedFiles(...sources) {
  return [...new Set(sources.flatMap(files => Array.isArray(files) ? files : []).map(String).filter(Boolean))];
}

function mergeTaskChangedFiles(...sources) {
  return uniqueTaskChangedFiles(...sources).slice(0, MAX_TASK_CHANGED_FILE_PREVIEW);
}

function recordTaskChangedFiles(task, ...sources) {
  if (!task) return;
  if (!(task.changedFileSet instanceof Set)) task.changedFileSet = new Set(uniqueTaskChangedFiles(task.changedFiles));
  for (const file of uniqueTaskChangedFiles(...sources)) task.changedFileSet.add(file);
  const files = [...task.changedFileSet];
  const classified = classifyTaskChangedFiles(files);
  task.changedFiles = files.slice(0, MAX_TASK_CHANGED_FILE_PREVIEW);
  task.changedFileCount = Math.max(Number(task.changedFileCount || 0), files.length);
  task.productChangedFileCount = Math.max(Number(task.productChangedFileCount || 0), classified.productChangedFileCount);
  task.supportArtifactCount = Math.max(Number(task.supportArtifactCount || 0), classified.supportArtifactCount);
}

function taskChangedFileStats(task) {
  const files = task?.changedFileSet instanceof Set
    ? [...task.changedFileSet]
    : uniqueTaskChangedFiles(task?.changedFiles);
  const classified = classifyTaskChangedFiles(files);
  const changedFileCount = Math.max(Number(task?.changedFileCount || 0), files.length);
  const productChangedFileCount = Math.max(Number(task?.productChangedFileCount || 0), classified.productChangedFileCount);
  const supportArtifactCount = Math.max(Number(task?.supportArtifactCount || 0), classified.supportArtifactCount);
  const changedFiles = files.slice(0, MAX_TASK_CHANGED_FILE_PREVIEW);
  return {
    changedFiles,
    changedFileCount,
    changedFilesTruncated: changedFileCount > changedFiles.length,
    productChangedFileCount,
    supportArtifactCount
  };
}

function completedActivityStatus(result = {}, completionActivity = {}) {
  if (result.ok === false) return completionActivity.status || 'failed';
  const status = String(completionActivity.status || '');
  return ['failed', 'blocked', 'cancelled'].includes(status) ? status : 'succeeded';
}

function applyActivityPatch(activity, patch = {}) {
  if (!activity || !patch || typeof patch !== 'object') return activity;
  for (const key of ['category', 'action', 'status', 'title', 'summary', 'target', 'result', 'error', 'command', 'stdout', 'stderr']) {
    if (patch[key] !== undefined) activity[key] = patch[key];
  }
  if (patch.metadata !== undefined) {
    activity.metadata = {
      ...(activity.metadata || {}),
      ...(sanitizeActivityMetadata(patch.metadata) || {})
    };
  }
  if (patch.tool && typeof patch.tool === 'object') activity.tool = { ...(activity.tool || {}), ...patch.tool };
  activity.timestamp = new Date().toISOString();
  Object.assign(activity, sanitizeActivityEventRecord(activity));
  return activity;
}

function compactCorrelation(value = {}, workspace = '') {
  return Object.fromEntries(Object.entries({
    requestId: sanitizeDisplayText(value?.requestId, 200),
    traceId: sanitizeDisplayText(value?.traceId, 200),
    workspaceId: sanitizeDisplayText(value?.workspaceId || workspace, 200),
    conversationId: sanitizeDisplayText(value?.conversationId, 200)
  }).filter(([, item]) => item));
}

function mergeCorrelation(current = {}, incoming = {}, workspace = '') {
  return { ...compactCorrelation(incoming, workspace), ...current };
}

function formatWait(waitMs) {
  return waitMs < 1000 ? `${Math.max(0, Math.round(waitMs))} ms` : `${(waitMs / 1000).toFixed(1)} seconds`;
}

function cloneActivityEvent(activity) {
  if (!activity) return null;
  return sanitizeActivityEventRecord(activity);
}

function runWithToolActivity(activity, callback) {
  if (!activity || typeof callback !== 'function') return callback();
  return activityContext.run(activity, callback);
}

function updateCurrentToolActivity(details = {}) {
  const activity = activityContext.getStore();
  activity?.update?.(details);
}

function requestCurrentTaskCancellation(details = {}) {
  const activity = activityContext.getStore();
  if (!activity?.taskId) {
    throw taskError('CONNECTION_CONTEXT_UNAVAILABLE', 'Task cancellation is only available inside an active task-scoped Rel.AI tool call.');
  }
  return defaultTracker.cancelTask(activity.taskId, details);
}

function releaseTaskCancellationHold(taskId) {
  return defaultTracker.releaseTaskCancellationHold(taskId);
}

function requestCurrentTaskOperationStop(details = {}) {
  const activity = activityContext.getStore();
  if (!activity?.taskId) {
    throw taskError('CONNECTION_CONTEXT_UNAVAILABLE', 'Stopping task operations is only available inside an active task-scoped Rel.AI tool call.');
  }
  return defaultTracker.stopTaskOperations(activity.taskId, {
    ...details,
    excludeOperationId: activity.operationId
  });
}

function getCurrentTaskAbortSignal() {
  return activityContext.getStore()?.signal;
}

function requestCurrentTaskCompletion(details = {}) {
  const activity = activityContext.getStore();
  if (!activity?.requestCompletion) {
    throw taskError('CONNECTION_CONTEXT_UNAVAILABLE', 'Task completion is only available inside an active Rel.AI tool call.');
  }
  return activity.requestCompletion(details);
}

function getCurrentToolActivityContext() {
  const activity = activityContext.getStore();
  if (!activity) return null;
  return {
    taskId: activity.taskId || '',
    scopeId: activity.scopeId || '',
    operationId: activity.operationId || '',
    operation: activity.operation || ''
  };
}

function taskError(code, message, details = {}) {
  const error = new Error(message);
  error.code = code;
  error.source = 'rel-ai-mcp';
  error.operation = 'task_resolution';
  error.retryable = details.retryable === true;
  error.requiresUserConfirmation = false;
  error.allowedAlternatives = Array.isArray(details.allowedAlternatives)
    ? details.allowedAlternatives.map(String).filter(Boolean)
    : [
        'Use the work_id for the current meaningful Rel.AI user goal when one exists.',
        'Omit work_id only for an intentionally taskless control, recovery, observation, or resource operation.'
      ];
  if (Number.isFinite(details.candidateCount)) error.candidateCount = Number(details.candidateCount);
  return error;
}

function normalizeTaskId(value) {
  const id = String(value || '').trim();
  if (!id) return '';
  const hasControlCharacter = [...id].some((character) => {
    const code = character.charCodeAt(0);
    return code <= 0x1f || code === 0x7f;
  });
  if (id.length > 200 || hasControlCharacter) {
    throw taskError('TASK_NOT_FOUND', 'The supplied work_id is invalid.');
  }
  return id;
}

function isCancellationControlOperation(operation, input = {}) {
  if (new Set([OP.WORK_CANCEL, OP.WORK_STOP, OP.WORK_STATUS, OP.PROCESS_STOP, OP.PROCESS_READ, OP.PROCESS_LIST]).has(operation)) return true;
  if (new Set([OP.UI, OP.BROWSER, OP.COMPUTER]).has(operation)) {
    return new Set(['stop', 'status', 'tabs']).has(String(input?.action || '').trim().toLowerCase());
  }
  return false;
}

function defaultOperation(tool) {
  const value = String(tool || '').replace(/^relai_/, '').replaceAll('_', ' ');
  return value ? value.charAt(0).toUpperCase() + value.slice(1) : 'Using Rel.AI';
}

function resolveIdleMs(value) {
  const configured = Number(value ?? process.env.REL_AI_MCP_TASK_IDLE_MS ?? DEFAULT_TASK_IDLE_MS);
  if (!Number.isFinite(configured)) return DEFAULT_TASK_IDLE_MS;
  return Math.min(Math.max(configured, MIN_TASK_ACTIVITY_IDLE_MS), MAX_TASK_ACTIVITY_IDLE_MS);
}

const defaultTracker = createToolActivityTracker();
const beginConnectorToolCall = defaultTracker.beginConnectorToolCall;
const onToolActivity = defaultTracker.onToolActivity;
const getToolActivity = defaultTracker.getToolActivity;
const hasLiveToolWork = defaultTracker.hasLiveToolWork;
const prepareCommittedWorkScope = defaultTracker.prepareCommittedWorkScope;
const resetToolActivity = defaultTracker.reset;

export {
  DEFAULT_TASK_IDLE_MS,
  createToolActivityTracker,
  beginConnectorToolCall,

  onToolActivity,
  prepareCommittedWorkScope,
  getToolActivity,
  hasLiveToolWork,
  installedWorkObservationOf,
  resetToolActivity,  runWithToolActivity,
  updateCurrentToolActivity,
  requestCurrentTaskCancellation,
  releaseTaskCancellationHold,
  requestCurrentTaskOperationStop,
  requestCurrentTaskCompletion,
  getCurrentTaskAbortSignal,
  getCurrentToolActivityContext,
  taskError,
  normalizeTaskId
};

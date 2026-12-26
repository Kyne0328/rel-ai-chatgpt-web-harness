import * as path from 'node:path';
import { isInternalReadOnlyProcessOutcome } from '../process.ts';
import { createOperationTimeline } from '../operationTimeline.js';
import { safeLogAudit } from '../audit.js';
import { readInstalledWorkObservation, withTaskHistoryPersistenceBarrier } from '../taskHistoryStore.ts';
import { principalFingerprint, principalForContext, principalKind } from '../mcp/principal.ts';
import { PRINCIPAL_KIND } from '../mcp/contracts.ts';

import { combineAbortSignals, isTimeoutAbort } from '../abortSignals.ts';
import { hasAgentCancellationHandle } from '../executionControl.js';
import { isClearlyReadOnlyExec } from '../executionClassification.js';
import { resolveWorkspace } from '../config.js';
import { resolveSafePath } from '../safety.js';
import { fallbackExecutionsStatus, updateFallbackExecutionPhase } from '../mcp/fallbackExecutions.js';
import { addSpanEvent, runSpan, setSpanAttributes, safeTelemetryErrorCode } from '../telemetry.js';
import { failureCategoryFromCode } from '../analyticsFailureCategory.ts';
import { assertTaskWorkspaceRoot, claimTaskChangedFiles, ensureTaskBaseline, captureNativeMutationPaths } from '../taskIntegrity.ts';
import { beginConnectorToolCall, getCurrentTaskAbortSignal, runWithToolActivity, updateCurrentToolActivity } from '../toolActivity.js';
import { bindWorkspaceOperationIdentity, blockWorkspaceMutations, clearOwnedWorkspaceMutationBlock, runWorkspaceOperation } from '../workspaceOperationQueue.js';
import { isCurrentLiveValidationProcessRecord, listMutationProcessRecords, runWithMutationProcessOwnership } from '../mutationProcessOwnership.js';
import { mutationAutoRecoveryCheckpointInvalid } from '../mutationAutoRecovery.js';
import { inspectStructuredPatchTransaction, recoverStructuredPatchTransaction } from '../structuredPatchTransaction.js';
import { authorizedWorkspaceAliases } from '../mcp/authorizationPolicy.ts';
import {
  measurePerformancePhase,
  performanceTimingAttributes,
  recordPerformancePhase
} from '../performanceObservability.js';
import { maybeStartSession } from './session.js';
import { taskAuditContext } from './task.js';
import { OPERATION_IDS as OP } from './operationIds.js';
import { beginCommandActivity } from '../commandActivity.js';
import { prepareIsolatedCommand, releaseIsolatedCommand } from '../isolatedExecution.js';

const DEFAULT_FOREGROUND_WORKSPACE_QUEUE_TIMEOUT_MS = 30_000;
const DEFAULT_MUTATION_WATCHDOG_MS = 5 * 60_000;
const MUTATION_WATCHDOG_TERMINATION_GRACE_MS = 15_000;

// Canonical actions join the *existing* Work and workspace scheduler only
// after Rust returns the owner-issued, effect-free ready scope. This never
// receives raw tool arguments, builds a path grant, or invokes a Node handler.
function createInstalledActionLifecycle({ config, name, executionName = name, context, started = Date.now(), deadlineAtMs }) {
  let activity = null;
  let entered = false;
  let admitted = false;
  let finishedActivity = false;
  const timeline = createOperationTimeline({
    acceptedAtMs: started,
    deadlineKind: Number(context.deadlineAtMs) > 0 ? 'operation' : 'admission',
    onUpdate: snapshot => {
      activity?.update?.({metadata:{timeline:snapshot}});
      updateFallbackExecutionPhase(context.fallbackOperationId, snapshot.phase, config, snapshot);
    }
  });
  const markFailure = error => {
    const failed = timeline.finish({errorCode:error?.code});
    if (error && typeof error === 'object' && Object.isExtensible(error)) {
      error.timeline = failed;
      error.executed = failed.executed;
      error.deadlineKind = failed.deadlineKind;
    }
    return error;
  };

  function markRunning() {
    if (!admitted || timeline.snapshot().phase !== 'preparing') {
      throw Object.assign(new Error('The native action did not have a running workspace turn.'), {code:'NATIVE_ACTION_UNAVAILABLE'});
    }
    timeline.transition('running', {executed:true});
  }

  function finishRefusal(value) {
    // Actual Rust pre-effect denial: never claim it entered the body or
    // advanced a result/audit write just to fill the phase list.
    timeline.transition('result-ready');
    return { ...value, timeline:timeline.finish({errorCode:value.errorCode}) };
  }

  async function schedule(scope, execute, channelSignal) {
    if (entered) throw Object.assign(new Error('The native action scope was already scheduled.'), {code:'NATIVE_ACTION_UNAVAILABLE'});
    entered = true;
    const workId = scope.workId ?? '';
    const terminal = scope.workPhase === 'terminal';
    const trackWork = scope.workPhase === 'active' && context.trackTaskActivity !== false;
    const fingerprint = principalFingerprint(context.principal);
    const leaseSignal = combineAbortSignals(context.signal, channelSignal);
    try {
      // The existing scheduler keys aliases by physical workspace identity.
      // Here the only selector is the canonical alias Rust already admitted;
      // rechecking it for scheduling cannot authorize the native effect.
      const direct = scope.workspaceAlias === '@filesystem';
      const workspace = direct ? {alias:'@filesystem'} : resolveWorkspace(config, scope.workspaceAlias);
      if (workspace.alias !== scope.workspaceAlias) {
        throw Object.assign(new Error('The canonical action workspace changed before scheduling.'), {code:'NATIVE_WORKSPACE_UNAVAILABLE'});
      }
      if (!direct) bindWorkspaceOperationIdentity(workspace.alias, workspace.path);
      leaseSignal?.throwIfAborted();
      const operation = executionName === OP.CHANGES_REPLAY ? 'Replaying a review checkpoint'
        : executionName === OP.SEARCH_TEXT ? 'Searching project text' : 'Reading project context';
      // Like the existing direct route, queue under @filesystem but never
      // write this display alias on a genuinely unbound Work row.
      const workAlias = direct ? '' : workspace.alias;
      const observation = workId ? Object.freeze({
        workId, principalFingerprint:fingerprint, workspace:workAlias,
        clearRevision:scope.clearRevision, terminal
      }) : null;
      const startActivity = () => {
        const resume = observation ? readInstalledWorkObservation(config, observation) : null;
        return beginConnectorToolCall({
          tool:name, internalOperation:executionName, workspace:workAlias,
          scopeId:workId ? `task:${workId}` : (context.publicHttpOnly ? 'mcp:request' : 'local:default'),
          taskId:workId, principalFingerprint:fingerprint, trackTask:trackWork,
          resumeTask:trackWork ? resume : null, connector:context.publicHttpOnly === true, operation,
          installedWorkObservation:trackWork ? observation : undefined,
          executionOperationId:context.fallbackOperationId,
          correlation:{requestId:context.requestId, conversationId:context.conversationId}
        });
      };
      activity = observation
        ? await withTaskHistoryPersistenceBarrier(config, workId, startActivity, {signal:leaseSignal, deadlineAtMs})
        : startActivity();
      const signal = combineAbortSignals(leaseSignal, activity?.signal);
      const scheduledTask = workId || detachedQueueTaskId(context, 'task');
      return await runWithToolActivity(activity, async () => {
        timeline.transition('queued');
        const value = await runWorkspaceOperation(workspace.alias, async () => {
          signal?.throwIfAborted();
          admitted = true;
          timeline.transition('admitted');
          // The established queue lease now allows the already-authorized
          // Rust request to recheck its scope and enter the actual effect.
          timeline.transition('preparing');
          return execute(signal);
        }, queueOptions('read', 'task', scheduledTask, signal, Math.max(1, deadlineAtMs - Date.now()), {
          taskId:workId,
          operationId:activity?.operationId || '',
          principalFingerprint:fingerprint,
          operation,
          startedAt:new Date(started).toISOString()
        }, timeline));
        if (!timeline.snapshot().executed) {
          if (value.ok !== false) {
            throw Object.assign(new Error('The canonical action did not confirm execution.'), {code:'NATIVE_ACTION_UNAVAILABLE'});
          }
          signal?.throwIfAborted();
          activity?.({ok:false,error:'The canonical action was refused before execution.'});
          finishedActivity = true;
          if (observation) await withTaskHistoryPersistenceBarrier(config, workId,
            () => readInstalledWorkObservation(config, observation), {signal,deadlineAtMs});
          return finishRefusal(value);
        }
        signal?.throwIfAborted();
        if (observation) await withTaskHistoryPersistenceBarrier(config, workId,
          () => readInstalledWorkObservation(config, observation), {signal,deadlineAtMs});
        timeline.transition('persisting');
        const ok = value.ok !== false;
        // This is the same generic task/audit lifecycle as other actions.
        // Do not put paths, native file data, or a terminal result into Work.
        const audit = await safeLogAudit(config, {
          ...taskAuditContext(context, activity, workId, executionName, ok, value),
          tool:executionName, publicTool:name, operation, workspace:workAlias, ok,
          taskIntegrityEligible:false, taskResultFactsEligible:!terminal,
          ...(ok ? {} : {errorCode: safeTelemetryErrorCode(value.errorCode || value.error?.code)}),
          metadata:{timeline:timeline.snapshot()}
        }, {strictHistory:Boolean(workId), optionalIntegrity:true, installedWorkObservation:observation});
        if (workId && !audit) {
          throw Object.assign(new Error('The native action outcome was not persisted.'), {code:'TASK_HISTORY_UNAVAILABLE'});
        }
        activity?.({ok,
          ...(ok ? {} : {error:'The native action returned a failure.'})
        });
        finishedActivity = true;
        if (observation) await withTaskHistoryPersistenceBarrier(config, workId,
          () => readInstalledWorkObservation(config, observation), {signal,deadlineAtMs});
        signal?.throwIfAborted();
        timeline.transition('result-ready');
        return { ...value, timeline:timeline.finish() };
      });
    } catch (error) {
      throw markFailure(error);
    } finally {
      if (!finishedActivity) activity?.({ok:false,error:'The installed native action did not finish.'});
    }
  }
  return {schedule,markRunning,markFailure,finishRefusal};
}

async function executeToolCall({ config, name, executionName = name, effectiveArgs, context, requestTaskContext = null, finishActivity, definition, started, workspaceOverride = null, activateReadInput = null }) {
  let sessionStart = { started: false, alias: '' };
  let timeline;
  const commandActivity = executionName === OP.EXEC && finishActivity ? beginCommandActivity(config, {
    operationId: finishActivity.operationId,
    workId: finishActivity.taskId || '',
    taskTitle: requestTaskContext?.session?.title || '',
    workspace: workspaceOverride?.alias || effectiveArgs?.workspace || '', args: effectiveArgs, startedAtMs: started,
    cancellable: Boolean(finishActivity.taskId || context?.fallbackOperationId)
  }) : null;
  const queuePrincipal = principalForContext(context, context?.publicHttpOnly === true);
  const queuePrincipalFingerprint = principalKind(queuePrincipal) === PRINCIPAL_KIND.CONNECTOR_ANONYMOUS
    ? '' : principalFingerprint(queuePrincipal);
  const spanTaskId = String(finishActivity?.taskId || requestTaskContext?.taskId || effectiveArgs?.work_id || '').trim();
  const value = await runWithToolActivity(finishActivity, () => runSpan(config,
    executionName === OP.WORK_BEGIN ? 'relai.logical_task.start' : 'relai.tool.call',
    spanAttributes(name, effectiveArgs, context, spanTaskId),
    async () => {
      const taskId = String(finishActivity?.taskId || effectiveArgs?.work_id || '').trim();
      const backgroundReference = String(effectiveArgs?.operationId || taskId || '').trim();
      // Compact connector status is control-plane work even when the requested
      // operation is completed, unknown, or not represented by a fallback record.
      const compactStatusMode = [OP.WORK_RESULT, OP.WORK_HISTORY].includes(executionName) || (executionName === OP.WORK_STATUS
        && context?.publicHttpOnly === true
        && effectiveArgs?.detail !== 'full');
      const backgroundStatusMode = compactStatusMode || (executionName === OP.WORK_STATUS
        && Boolean(backgroundReference)
        && fallbackExecutionsStatus(backgroundReference, { config, workId: taskId }).some(record => record.status === 'running'));
      const workspace = workspaceOverride || (effectiveArgs?.workspace ? resolveWorkspace(config, effectiveArgs.workspace) : null);
      const directFilesystem = workspace?.directFilesystem === true;
      const noSourceMutation = effectiveArgs?.dryRun === true || (executionName === OP.EDIT
        && (['list', 'compare'].includes(String(effectiveArgs?.envAction || ''))
          || ['start', 'append', 'abort'].includes(String(effectiveArgs?.stage || '').toLowerCase())));
      if (workspace && !directFilesystem) {
        // The selected physical identity joins the existing alias/legacy-block
        // owner. Unrelated configured roots are not an admission prerequisite.
        bindWorkspaceOperationIdentity(workspace.alias, workspace.path);
      }
      const branchChange = isExplicitBranchChange(executionName, effectiveArgs);
      const readOnlyExec = executionName === OP.EXEC && isClearlyReadOnlyExec(effectiveArgs);
      const isolated = executionName === OP.EXEC && Boolean(effectiveArgs?.containerImage);
      if (isolated && (!taskId || !workspace || directFilesystem)) {
        throw Object.assign(new Error('Isolated container execution requires a configured workspace and durable work_id.'), { code: 'ISOLATION_REQUIRES_WORK_ID' });
      }
      const scopedPaths = exactEditPathKeys(executionName, effectiveArgs, workspace);
      const queueMode = isolated ? 'write' : queueModeFor(executionName, definition, readOnlyExec);
      const queueScope = isolated ? 'task' : scopedPaths.length ? 'paths' : queueScopeFor(executionName, definition, branchChange, readOnlyExec);
      const queueTaskId = taskId || detachedQueueTaskId(context, queueScope);
      const requestedTimeoutMs = Number(effectiveArgs?.timeoutMs);
      const inheritedDeadlineAtMs = Number(context?.deadlineAtMs);
      const deadlineAtMs = Number.isFinite(inheritedDeadlineAtMs) && inheritedDeadlineAtMs > 0
        ? Math.floor(inheritedDeadlineAtMs)
        : Number.isFinite(requestedTimeoutMs) && requestedTimeoutMs > 0
          ? Date.now() + Math.floor(requestedTimeoutMs)
          : 0;
      const remainingDeadlineMs = deadlineAtMs - Date.now();
      const deadlineSignal = deadlineAtMs > 0
        ? remainingDeadlineMs <= 0
          ? AbortSignal.abort(new DOMException('Execution deadline expired before admission.', 'TimeoutError'))
          : AbortSignal.timeout(remainingDeadlineMs)
        : undefined;
      // Already-requested cancellation is the first cause even when a deadline
      // expired while synchronous preparation prevented timer delivery.
      const requestSignal = combineAbortSignals(context?.signal, finishActivity?.signal, deadlineSignal);
      timeline = createOperationTimeline({
        acceptedAtMs: started,
        deadlineKind: deadlineAtMs > 0 ? 'operation' : 'admission',
        onUpdate: snapshot => {
          commandActivity?.phase(snapshot);
          updateCurrentToolActivity({ metadata: { timeline: snapshot } });
          updateFallbackExecutionPhase(context?.fallbackOperationId, snapshot.phase, config, snapshot);
        }
      });
      let taskBaselineStatusOutput;
      let preparedIsolated = null;

      const invokeHandler = async (args, signal = requestSignal) => {
        if (typeof definition?.handler !== 'function') throw new Error(`Tool '${name}' has no executable handler.`);
        if (executionName !== OP.EXEC) timeline.transition('running', { executed: true });
        const handled = await measurePerformancePhase('tool.execution', () => definition.handler(config, args || {}, {
          connector: Boolean(context?.publicHttpOnly),
          taskId,
          requestHeaders: context?.requestHeaders || {},
          mcp: context?.mcp || {},
          conversationId: context?.conversationId,
          transportSessionId: context?.transportSessionId,
          signal,
          // A successful Cancel aborts this Work's own signal. Its receipt
          // still belongs to the original caller and operation deadline.
          ...(executionName === OP.WORK_CANCEL
            ? {cancelControlSignal:combineAbortSignals(context?.signal, deadlineSignal)} : {}),
          resultWaitSignal: context?.resultWaitSignal,
          onOperationPhase: event => timeline.transition(event.phase, event),
          onOperationOutput: commandActivity ? (stream, chunk) => commandActivity.output(stream, chunk) : undefined,
          ...(deadlineAtMs > 0 ? { deadlineAtMs } : {}),
          beforeNativeMutation: workspace && taskId ? (paths, options) => captureNativeMutationPaths(config, taskId, workspace.alias, paths, options) : undefined,
          principal: queuePrincipal,
          // Activate only at the actual invocation; never accept a wire/context ticket.
          ...(executionName === OP.READ && activateReadInput
            ? { issuerReadTicket: activateReadInput(signal, deadlineAtMs) } : {}),
          ...(executionName === OP.COMPOSE ? { invokeTool: context.invokeTool } : {}),
          authorizedWorkspaces: authorizedWorkspaceAliases(queuePrincipal, Object.keys(config.workspaces || {})),

          transportType: context?.transportType,
          executionMode: context?.executionMode || '',
          cancel: context?.cancel || null,
          requestTaskContext,
          backgroundStatusMode,
          fallbackOperationId: context?.fallbackOperationId || '',
          mutationTrackingRequired: workspace?.generalMachine === true ? false : executionName !== OP.EXEC || (!readOnlyExec && !isolated),
          ...(preparedIsolated ? { isolatedExecution: preparedIsolated } : {}),
          resourceClass: readOnlyExec ? 'light' : 'heavy',
          ...(taskBaselineStatusOutput !== undefined ? { preExecutionGitStatus: taskBaselineStatusOutput } : {}),
          workspaceOverride: workspaceOverride || undefined
        }));
        if (workspace
          && !directFilesystem
          && taskId
          && effectiveArgs?.dryRun !== true
          && handled?.mutationEffect !== 'none'
          && handled?.mutationEffect !== 'unknown'
          && handled?.mutationUnknown !== true
          && (executionName === OP.EDIT || executionName === OP.EXEC)
          && Array.isArray(handled?.changedFiles)
          && handled.changedFiles.length) {
          try {
            timeline.transition('persisting');
            claimTaskChangedFiles(config, taskId, workspace.alias, handled.changedFiles);
          } catch (error) {
            const code = String(error?.code || '');
            if (code !== 'TASK_INTEGRITY_PERSISTENCE_FAILED' && code !== 'ERR_SQLITE_ERROR'
              && !['EACCES', 'ENOSPC', 'EROFS', 'EMFILE', 'ENFILE', 'EIO'].includes(code)) throw error;
            const failure = new Error(`Workspace/task integrity state could not be persisted for '${workspace.alias}'.`, { cause: error });
            failure.code = 'TASK_INTEGRITY_PERSISTENCE_FAILED';
            failure.retryable = false;
            failure.handlerResultKnown = true;
            failure.handlerResult = handled;
            throw failure;
          }
        }
        if (handled && typeof handled === 'object' && !Array.isArray(handled) && handled.ok === false && handled.error?.code === 'CANCELLED') {
          context?.cancel?.throwIfCancelled?.();
        }
        return handled;
      };

      if (executionName === OP.WORK_FINISH) finishActivity?.assertCompletionAvailable?.();
      const operationSignal = combineAbortSignals(requestSignal, finishActivity?.signal);
      // The coordinator cannot hold the task/workspace queue while its children
      // acquire it. Every child enters this same execution path independently.
      if (executionName === OP.COMPOSE) {
        operationSignal?.throwIfAborted();
        timeline.transition('admitted');
        return invokeHandler(effectiveArgs, operationSignal);
      }
      timeline.transition('queued');
      if (isolated) {
        // Hold the mutation lane only while capturing a consistent source copy.
        // The Docker command itself cannot mount or modify the live workspace.
        preparedIsolated = await runWorkspaceOperation(workspace.alias,
          () => {
            assertNoRecoveredMutationProcess(config, workspace.alias, workspace.path);
            recoverStructuredPatchTransaction(config, workspace);
            return prepareIsolatedCommand(workspace, config, effectiveArgs, { signal: operationSignal });
          },
          queueOptions('write', 'mutation', taskId, operationSignal, 0, {
            taskId, operation: 'Preparing isolated workspace', principalFingerprint: queuePrincipalFingerprint
          }, timeline, true));
      }
      let result;
      try { result = await runWorkspaceOperation(
        executionName === OP.WORK_BEGIN || executionName === OP.WORK_STOP || executionName === OP.WORK_CANCEL || executionName === OP.PROCESS_STOP || executionName === OP.PROCESS_READ || executionName === OP.PROCESS_LIST || backgroundStatusMode
          ? ''
          : workspaceOverride?.alias || effectiveArgs?.workspace,
        async () => {
          timeline.transition('admitted');
          timeline.transition('preparing');
          const watchdog = createMutationWatchdog(
            queueScope,
            executionName,
            effectiveArgs,
            combineAbortSignals(requestSignal, getCurrentTaskAbortSignal()),
            workspace?.alias,
            hasAgentCancellationHandle(effectiveArgs, { taskId })
          );
          let safelySettled = false;
          try {
            if (workspace && !directFilesystem && isMutationScope(queueScope)) {
              if (taskId) assertTaskWorkspaceRoot(config, taskId, workspace);
              if (noSourceMutation) {
                if (inspectStructuredPatchTransaction(config, workspace).pending === true) {
                  const error = new Error('This non-source operation cannot proceed while active edit recovery is pending. Inspect the retained recovery state before requesting a real mutation.');
                  error.code = 'WORKSPACE_EDIT_RECOVERY_PENDING';
                  error.executed = false;
                  error.retryable = false;
                  throw error;
                }
              } else {
                assertNoRecoveredMutationProcess(config, workspace.alias, workspace.path);
                recoverStructuredPatchTransaction(config, workspace);
              }
            }
            if (taskId && workspace && !directFilesystem && !noSourceMutation
              && taskBaselineRequired(executionName, queueScope)) {
              try {
                const integrity = await ensureTaskBaseline(config, taskId, workspace.alias, {
                  signal: watchdog.signal,
                  onStatusOutput: statusOutput => { taskBaselineStatusOutput = statusOutput; }
                });
                if (requestTaskContext && integrity) requestTaskContext.integrity = integrity;
              } catch (error) {
                // A finite exec can be stopped while its first-use ownership baseline
                // is still being captured. Let the exec handler observe the aborted
                // signal so it returns the same structured cancelled result as a
                // command stopped after spawn, rather than leaking the abort reason
                // as an exceptional tool failure.
                if (!(executionName === OP.EXEC && watchdog.signal?.aborted)) throw error;
              }
            }
            sessionStart = await measurePerformancePhase(
              'tool.session',
              () => maybeStartSession(config, executionName, effectiveArgs || {}, { taskId })
            );
            const handled = await (workspace && !directFilesystem && isMutationScope(queueScope)
              ? runWithMutationProcessOwnership(config, workspace.alias, () => invokeHandler(effectiveArgs, watchdog.signal), workspace.path,
                { taskId, operationId: String(finishActivity?.operationId || context?.requestId || '') })
              : invokeHandler(effectiveArgs, watchdog.signal));
            if (workspace && isMutationScope(queueScope) && hasUnconfirmedTermination(handled)
              && !hasDurableMutationOwnership(config, workspace)) {
              blockWorkspaceMutations(workspace.alias, 'A mutating subprocess was cancelled or timed out, but Rel.AI could not confirm that its process tree exited.');
            }
            safelySettled = watchdog.hasOwnedQuarantine()
              && !hasUnconfirmedTermination(handled) && handled?.mutationUnknown !== true
              && (!workspace || !hasDurableMutationOwnership(config, workspace));
            const failedCode = handled?.ok === false
              ? safeTelemetryErrorCode(handled?.errorCode || handled?.error?.code)
              : '';
            setSpanAttributes({
              'relai.tool.ok': handled?.ok !== false,
              'relai.tool.outcome': handled?.ok === false ? 'failed_result' : 'success',
              ...(failedCode ? {
                'relai.error.code': failedCode,
                'relai.error.category': failureCategoryFromCode(failedCode, name)
              } : {}),
              'relai.tool.long_running': definition?.behavior?.longRunning === true,
              ...performanceTimingAttributes()
            });
            return handled;
          } catch (error) {
            if (workspace && isMutationScope(queueScope) && error?.terminationConfirmed === false && !isInternalReadOnlyProcessOutcome(error)
              && !hasDurableMutationOwnership(config, workspace)) {
              blockWorkspaceMutations(workspace.alias, 'A mutating subprocess failed and process-tree termination remains unconfirmed.');
            }
            if (watchdog.hasOwnedQuarantine() && error?.terminationConfirmed === true
              && (!workspace || !hasDurableMutationOwnership(config, workspace))) {
              safelySettled = true;
            }
            throw error;
          } finally {
            watchdog.dispose({ safelySettled });
          }
        },
        queueOptions(
          queueMode,
          queueScope,
          queueTaskId,
          operationSignal,
          deadlineAtMs > 0
            ? Math.max(1, deadlineAtMs - Date.now())
            : context?.backgroundFallbackExecution === true
              ? positiveMilliseconds(process.env.REL_AI_MCP_WORKSPACE_QUEUE_TIMEOUT_MS, DEFAULT_FOREGROUND_WORKSPACE_QUEUE_TIMEOUT_MS)
              : queueMode === 'write' && isMutationScope(queueScope)
                  ? positiveMilliseconds(process.env.REL_AI_MCP_WORKSPACE_QUEUE_TIMEOUT_MS, DEFAULT_FOREGROUND_WORKSPACE_QUEUE_TIMEOUT_MS)
                  : 0,
          {
            taskId,
            operationId: String(finishActivity?.operationId || ''),
            principalFingerprint: queuePrincipalFingerprint,
            operation: String(finishActivity?.operation || executionName),
            startedAt: new Date().toISOString()
          },
          timeline,
          executionName === OP.EXEC || executionName === OP.EDIT,
          scopedPaths
        )
      );
      } finally {
        if (preparedIsolated && (!preparedIsolated.started || preparedIsolated.safeToCleanup)) {
          // Cleanup is best effort; an unverified container is never considered dead.
          try { await releaseIsolatedCommand(workspace, config, preparedIsolated); } catch {}
        }
      }
      return result;
    }, { carrier: context?.requestHeaders || {} }
  )).catch(error => {
    if (timeline && error && typeof error === 'object') {
      error.timeline = timeline.finish({ errorCode: error.code });
      error.executed = error.timeline.executed;
      error.deadlineKind = error.timeline.deadlineKind;
      error.terminationCertainty = error.terminationCertainty || error.timeline.terminationCertainty;
    }
    const abortSignal = finishActivity?.signal?.aborted ? finishActivity.signal : context?.signal;
    commandActivity?.finish({ ...error?.handlerResult,
      cancelled: abortSignal?.aborted === true && !isTimeoutAbort(abortSignal) }, error);
    throw error;
  });
  commandActivity?.finish(value);
  return { value: value && typeof value === 'object' && !Array.isArray(value) ? { ...value, timeline: timeline?.snapshot() } : value, sessionStart, timeline };
}

function isMutationScope(scope) {
  return scope === 'mutation' || scope === 'paths' || scope === 'workspace';
}

function exactEditPathKeys(executionName, args = {}, workspace = null) {
  if (executionName !== OP.EDIT || !workspace || args.updateText || args.semantic || args.symbolEdit
    || args.runChecks || args.stage || args.envAction || args.file || args.dryRun) return [];
  const edits = Array.isArray(args.edits) && args.edits.length ? args.edits : [args];
  if (edits.length > 100 || edits.some(item => !item?.path || item.file || item.symbolEdit || item.updateText
    || !(item.content !== undefined || item.oldText !== undefined || Array.isArray(item.replacements)))) return [];
  try {
    return [...new Set(edits.map(item => {
      const safe = resolveSafePath(workspace.path, item.path, { operation: 'write', label: 'Edit path' });
      return process.platform === 'win32' ? safe.absolutePath.toLowerCase() : safe.absolutePath;
    }))].sort();
  } catch { return []; } // Unknown or protected effects keep the shared mutation lane.
}

// Durable subprocess ownership already gates the next mutation at admission.
// Do not add a second, permanent in-memory quarantine with no release path.
function hasDurableMutationOwnership(config, workspace) {
  try { return listMutationProcessRecords(config, workspace.alias, workspace.path).length > 0; }
  catch { return true; } // Unreadable recovery state must never authorize unlock.
}

function assertNoRecoveredMutationProcess(config, workspace, workspacePath = '') {
  for (const record of listMutationProcessRecords(config, workspace, workspacePath)) {
    // Live validation already used optimistic fingerprint revalidation before
    // completion; only interrupted or recovered checks quarantine new edits.
    if (isCurrentLiveValidationProcessRecord(record)) continue;
    if (record.incomplete === true) {
      const error = new Error('Mutation recovery inventory exceeded its bounded limit; ownership remains incomplete and mutations are blocked until the outstanding state is reviewed.');
      error.code = 'WORKSPACE_MUTATION_RECOVERY_INCOMPLETE';
      error.retryable = false;
      error.executed = false;
      error.terminationCertainty = 'unconfirmed';
      throw error;
    }
    if (record.invalid === true) {
      const error = new Error(`Workspace '${workspace}' has invalid recovered mutation ownership state. Remove the invalid state only after confirming no stale mutating process is running.`);
      error.code = 'WORKSPACE_MUTATION_RECOVERY_STATE_INVALID';
      error.retryable = false;
      throw error;
    }
    if (record.legacyAuthorityUnknown === true) {
      const error = new Error('Legacy mutation ownership lacks a verified physical workspace identity. Existing unbound recovery state must be reviewed before another workspace mutation.');
      error.code = 'WORKSPACE_MUTATION_LEGACY_AUTHORITY_UNCERTAIN';
      error.retryable = false;
      error.executed = false;
      error.terminationCertainty = 'unconfirmed';
      throw error;
    }
    if (record) {
      const error = new Error(`Workspace '${workspace}' retains unconfirmed process-tree termination for PID ${record.pid}. Restart or root-PID disappearance cannot clear this uncertainty. Rel.AI will recover automatically when reliable termination or later-boot evidence becomes available.`);
      error.code = 'WORKSPACE_MUTATION_TERMINATION_UNCERTAIN';
      error.retryable = false;
      error.pid = record.pid;
      error.executed = false;
      error.terminationCertainty = 'unconfirmed';
      throw error;
    }
  }
  if (mutationAutoRecoveryCheckpointInvalid(config, workspace, workspacePath)) {
    const error = new Error('Saved recovery evidence is missing or altered; Rel.AI cannot safely resume changes.');
    error.code = 'WORKSPACE_MUTATION_RECOVERY_STATE_INVALID';
    error.retryable = false;
    error.executed = false;
    throw error;
  }
}

function mutationWatchdogTimeoutMs(executionName, args = {}, scope = '', agentControlled = false) {
  if (!isMutationScope(scope)) return 0;
  const requested = Number(args?.timeoutMs);
  if (Number.isFinite(requested) && requested > 0) {
    const explicitDeadline = Math.floor(requested) + MUTATION_WATCHDOG_TERMINATION_GRACE_MS;
    if (agentControlled) return explicitDeadline;
    const configured = positiveMilliseconds(process.env.REL_AI_MCP_MUTATION_WATCHDOG_MS, DEFAULT_MUTATION_WATCHDOG_MS);
    return Math.max(configured, explicitDeadline);
  }
  if (agentControlled) return 0;
  return positiveMilliseconds(process.env.REL_AI_MCP_MUTATION_WATCHDOG_MS, DEFAULT_MUTATION_WATCHDOG_MS);
}

function createMutationWatchdog(scope, executionName, args, callerSignal, workspaceAlias = '', agentControlled = false) {
  if (!isMutationScope(scope)) return { signal: callerSignal, hasOwnedQuarantine() { return false; }, dispose() {} };
  const timeoutMs = mutationWatchdogTimeoutMs(executionName, args, scope, agentControlled);
  const controller = new AbortController();
  const signal = combineAbortSignals(callerSignal, controller.signal);
  let quarantineTimer = null;
  let quarantineToken = null;
  let timer = null;

  const scheduleQuarantine = () => {
    // relai_exec keeps the mutation lane until process cleanup settles, and its
    // durable process ownership plus terminationConfirmed result decide whether
    // the workspace must be quarantined. Cleanup latency alone is not evidence
    // that an exec subprocess is still mutating the workspace.
    if (executionName === OP.EXEC || !workspaceAlias || quarantineTimer) return;
    const reason = signal?.reason instanceof Error && signal.reason.message
      ? signal.reason.message
      : 'Mutation cancellation was requested.';
    quarantineTimer = setTimeout(() => {
      const block = blockWorkspaceMutations(workspaceAlias, `${reason} The mutating operation did not settle within ${MUTATION_WATCHDOG_TERMINATION_GRACE_MS}ms after cancellation.`);
      if (block?.created) quarantineToken = block.token;
    }, MUTATION_WATCHDOG_TERMINATION_GRACE_MS);
  };
  const onAbort = () => scheduleQuarantine();
  if (signal?.aborted) onAbort();
  else signal?.addEventListener?.('abort', onAbort, { once: true });

  if (timeoutMs > 0) {
    timer = setTimeout(() => {
      if (controller.signal.aborted) return;
      const error = new Error(`Workspace mutation execution exceeded ${timeoutMs}ms and was cancelled before the mutation lock could be released.`);
      error.code = 'WORKSPACE_MUTATION_TIMEOUT';
      controller.abort(error);
    }, timeoutMs);
  }
  return {
    signal,
    hasOwnedQuarantine() { return Boolean(quarantineToken); },
    dispose({ safelySettled = false } = {}) {
      if (timer) clearTimeout(timer);
      if (quarantineTimer) clearTimeout(quarantineTimer);
      signal?.removeEventListener?.('abort', onAbort);
      if (safelySettled && quarantineToken) clearOwnedWorkspaceMutationBlock(workspaceAlias, quarantineToken);
    }
  };
}

function hasUnconfirmedTermination(value, depth = 0) {
  if (!value || typeof value !== 'object' || depth > 5 || isInternalReadOnlyProcessOutcome(value)) return false;
  if (value.terminationConfirmed === false) return true;
  if (Array.isArray(value)) return value.slice(0, 100).some(item => hasUnconfirmedTermination(item, depth + 1));
  for (const item of Object.values(value)) {
    if (hasUnconfirmedTermination(item, depth + 1)) return true;
  }
  return false;
}

function positiveMilliseconds(value, fallback) {
  const numeric = Number(value);
  return Number.isFinite(numeric) && numeric > 0 ? Math.max(1, Math.floor(numeric)) : fallback;
}

function queueModeFor(executionName, definition, readOnlyExec) {
  if (definition?.annotations?.readOnlyHint === true || readOnlyExec) return 'read';
  if (executionName === OP.VALIDATE_CHECKS || executionName === OP.VALIDATE_DIAGNOSTICS) return 'read';
  return 'write';
}

function taskBaselineRequired(executionName, queueScope) {
  if (executionName === OP.WORK_FINISH) return false;
  return isMutationScope(queueScope) || executionName === OP.VALIDATE_CHECKS;
}

function queueScopeFor(executionName, definition, branchChange, readOnlyExec) {
  if (branchChange) return 'workspace';
  if (executionName === OP.EXEC) return readOnlyExec ? 'task' : 'mutation';
  const scope = String(definition?.behavior?.concurrencyScope || 'task');
  return scope === 'workspace' || scope === 'mutation' ? scope : 'task';
}

function gitSubcommandIndex(argv = []) {
  const tokens = argv.map(value => String(value || ''));
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    const lower = token.toLowerCase();
    if (['-c', '--git-dir', '--work-tree', '--namespace', '--super-prefix', '--config-env'].includes(lower)) {
      index += 1;
      continue;
    }
    if (/^--(?:git-dir|work-tree|namespace|super-prefix|config-env)=/i.test(token)) continue;
    if (token.startsWith('-')) continue;
    return index;
  }
  return -1;
}

function isExplicitBranchChange(executionName, args = {}) {
  if (executionName !== OP.EXEC) return false;
  const executable = path.basename(String(args.executable || '')).toLowerCase();
  if (executable === 'git' || executable === 'git.exe') {
    const argv = Array.isArray(args.argv) ? args.argv.map(value => String(value || '')) : [];
    const commandIndex = gitSubcommandIndex(argv);
    const command = commandIndex >= 0 ? argv[commandIndex].toLowerCase() : '';
    // Every Git command not proven read-only may alter the shared index,
    // refs, worktree metadata or repository configuration.
    if (!command || isClearlyReadOnlyExec(args)) return false;
    if (command !== 'checkout') return true;
    const tail = argv.slice(commandIndex + 1);
    if (tail.includes('--')) return false;
    if (tail.some(value => ['-b', '-B', '--detach', '--orphan'].includes(value))) return true;
    return tail.filter(value => value && !value.startsWith('-')).length === 1;
  }
  const command = String(args.command || '');
  if (!/\bgit(?:\.exe)?\b/i.test(command) || isClearlyReadOnlyExec(args)) return false;
  if (/[\r\n;&|]/u.test(command)) return true;
  if (/\bgit(?:\.exe)?\b[^\r\n;&|]*\bcheckout\b[^\r\n;&|]*\s--(?:\s|$)/i.test(command)) return false;
  return true;
}

function detachedQueueTaskId(context = {}, queueScope = '') {


  if (context?.backgroundFallbackExecution !== true && queueScope !== 'mutation') return '';
  return String(context?.requestId || '').trim();
}

function queueOptions(mode, scope, taskId, signal, queueTimeoutMs = 0, owner = null, timeline = null, bypassTaskLane = false, pathKeys = []) {
  return {
    mode,
    scope,
    taskId,
    ...(bypassTaskLane ? { bypassTaskLane: true } : {}),
    ...(pathKeys.length ? { pathKeys } : {}),
    ...(owner ? { owner } : {}),
    ...(signal ? { signal } : {}),
    ...(queueTimeoutMs > 0 ? { queueTimeoutMs } : {}),
    onQueueState: details => timeline?.transition('queued', {
      queuePosition: details.queuePosition,
      blocking: details.blocking
    }),
    onWait: (waitMs, details) => {
      timeline?.transition('admitted', { queueWaitMs: waitMs });
      addSpanEvent('workspace.queue.admitted', {
        'relai.workspace': details.workspace,
        'relai.queue.mode': details.mode,
        'relai.queue.scope': details.scope,
        'relai.queue.wait_ms': waitMs,
        'relai.queue.pending': details.queued
      });
      recordPerformancePhase('tool.queue', waitMs);
      if (waitMs > 0) {
        updateCurrentToolActivity({
          currentStage: 'Workspace queue admitted',
          currentActivity: `Waited ${formatWait(waitMs)} for the workspace execution queue.`,
          metadata: { waitMs, queueMode: details.mode, queueScope: details.scope, queued: details.queued }
        });
      }
    }
  };
}

function spanAttributes(name, args, context, workId = '') {
  return {
    'relai.tool.name': name,
    'relai.workspace': String(args?.workspace || ''),
    'relai.work.id': String(workId || ''),
    'relai.transport': String(context?.transportType || ''),
    'relai.client.name': String(context?.clientName || ''),
    'relai.client.version': String(context?.clientVersion || '')
  };
}

function formatWait(waitMs) {
  return waitMs < 1000 ? `${Math.max(0, Math.round(waitMs))} ms` : `${(waitMs / 1000).toFixed(1)} seconds`;
}

export { assertNoRecoveredMutationProcess, createInstalledActionLifecycle, executeToolCall, isClearlyReadOnlyExec, isExplicitBranchChange, queueModeFor, taskBaselineRequired };

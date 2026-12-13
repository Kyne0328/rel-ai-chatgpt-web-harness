import { setTimeout as setNodeTimeout } from 'node:timers';

// @ts-check


import { resolveWorkspace } from '../config.js';
import { legacyPublicDiff } from '../bridge/legacyPublicDiff.js';
import { readProjectInstructions } from '../projectInstructions.js';
import { invokeInstalledWorkBootstrap, isInstalledRustBinding } from '../mcp/installedRustActions.ts';
import { principalFingerprint } from '../mcp/principal.ts';
import { repoSnapshot, relaiReadAsync, workspaceTidyPlan, workspaceTidyRun, relaiVerify, relaiHttpProbe, relaiDiff, relaiRestorePaths, relaiGitCommit, relaiGitPush, relaiGitDraftPr } from '../localRepoBridge.js';
import { planEdit } from '../executionPlanner.js';
import { workspaceHistory } from '../mcp/installedWorkHistoryOwnership.js';
import { relaiStatus } from '../mcp/installedWorkStatusOwnership.js';
import { operationResult } from '../mcp/installedWorkResultOwnership.js';
import { completeTask } from './completion.js';
import { cancelTask, stopTaskOperations } from './cancellation.js';
import { activateGoal, goalControllerSummary, goalStatus, stopGoal, pauseGoal, resumeGoal, updateGoal } from '../chatgptGoalMode.js';
import { acceptNormalWorkMode, ensureChatLink, loadGoal } from '../chatgptGoalState.js';
import { chatPairingMarker } from '../chatgptChatLink.js';
import { validateWorkMode } from '../goalCommands.js';
import { selectSearchHandler } from '../mcp/installedSearchOwnership.js';
import { workflowPathEvidence } from '../workflow/searchEvidence.js';
import { relaiCodeInspect } from '../bridge/codeIntelligence.js';
import { relaiExec } from '../bridge/exec.js';
import { retryStateDatabaseBusy } from '../stateDatabase.ts';
import { startTask, taskBootstrapFromSnapshot } from './task.js';
import { startManagedProcess, readManagedProcessAsync, writeManagedProcess, stopManagedProcess, listManagedProcessesAsync } from '../processManager.js';
import { runUiAction } from '../webAutomationManager.js';
import { runLocalBrowserAction } from '../browser/localBrowserManager.ts';
import { runDesktopAction } from '../desktopManager.ts';
import { runComputerAction } from '../computerManager.js';
import { relaiSemanticSearch } from '../bridge/semanticSearch.js';
import { repositoryIntelligence } from '../repository/intelligence/service.js';
import { relaiDiagnosticsRun } from '../bridge/diagnosticsRunner.js';
import { deliverableTaskOwnedFiles, readTaskIntegrity, releaseTaskChangedFiles, taskCommitOwnership, taskOwnedChangedFiles } from '../taskIntegrity.ts';
import { readRecentWorkflowEvidence, readRelevantTaskEpisodes } from '../taskHistoryStore.ts';
import { selectRelevantSkills } from '../skillDiscovery.js';
import { buildTaskContinuity, rankBootstrapGroups } from '../context/taskContinuity.js';
import { knowledgeSettings } from '../knowledgeStore.js';
import { discoverRepositoryTopology, packageForPath } from '../workflow/topology.js';
import { createReviewCheckpoint, replayReviewCheckpointAsync } from '../reviewCheckpoints.js';
import { compactSessionSummary } from '../context/session-compactor.js';
import { compactActiveRelatedWork } from '../context/activeRelatedWork.js';
import { getToolActivity, getCurrentTaskAbortSignal, taskError } from '../toolActivity.js';
import { combineAbortSignals } from '../abortSignals.js';
import { composeTools } from './composition.js';
import { applyTaskProgressPatch } from './taskProgress.js';
function resolveOptionalWorkspace(config, args = {}) {
  const reference = String(args.workspace || '').trim();
  return reference ? resolveWorkspace(config, reference) : null;
}

const startTaskHandler = async (config, args = {}, context = {}) => {
  const mode = validateWorkMode(args);
  const workspace = resolveOptionalWorkspace(config, args);
  const projectInstructions = taskProjectInstructions(workspace, args);
  const task = startTask(workspace, args);
  const recovered = context?.requestTaskContext?.session;
  const activity = getToolActivity();
  const current = activity.tasks.find(item => String(item.id || item.taskId || '') === task.work_id);
  const hasPlan = Array.isArray(current?.plan?.steps) && current.plan.steps.length > 0;
  const initialSteps = Array.isArray(args.steps) && args.steps.length ? args.steps : defaultTaskSteps(args);
  const progress = hasPlan ? null : await applyTaskProgressPatch(config, task.work_id, { steps: initialSteps }, undefined, context);
  const activeRelatedWork = compactActiveRelatedWork(activity, current || {});
  let chatLink;
  let modeAcknowledgement;
  if (mode !== 'normal') {
    const existing = loadGoal(config, task.work_id);
    if (existing && existing.mode !== mode) throw new Error('Use goal_update with this exact work_id to change its monitoring mode.');
    const goal = existing ? goalControllerSummary(config, { work_id: task.work_id }, context) : activateGoal(config,
      { ...args, work_id: task.work_id, objective: args.objective || current?.objective || args.title,
        ...(!args.strategy ? { strategy: args.goal === true ? 'fixed' : 'adaptive' } : {}) },
      { ...context, requestTaskContext: { session: current || { ...task, status: 'planning', workspace: workspace?.alias || '', objective: args.objective || args.title } } });
    chatLink = ensureChatLink(config, task.work_id, context);
    modeAcknowledgement = { requested: mode, effective: goal.mode,
      readiness: goal.modeAcknowledgement.readiness };
  } else {
    // Retry only the idempotent receipt transaction, not task start or progress.
    modeAcknowledgement = await retryStateDatabaseBusy(() => acceptNormalWorkMode(config, task.work_id, context),
      { signal: combineAbortSignals(context.signal, getCurrentTaskAbortSignal()), deadlineAtMs: context.deadlineAtMs });
  }
  return {
    ...task,
    modeAcknowledgement,
    ...(chatLink ? { chat_link: chatLink,
      pairingMarker: chatPairingMarker(task.work_id, chatLink.link_id),
      nextAction: 'Include pairingMarker exactly once as a plain-text line in your first normal reply to this chat. Do not read or materialize a file. Chat linking proceeds automatically after that reply is saved; do not claim it is linked until verified.' } : {}),
    plan: progress?.plan || current?.plan,
    ...(activeRelatedWork.length ? { activeRelatedWork } : {}),
    ...((projectInstructions || recovered) ? { bootstrap: {
      ...(projectInstructions ? { projectInstructions } : {}),
      ...(recovered ? { recoveredTask: compactSessionSummary(recovered) } : {})
    } } : {})
  };
};

function taskProjectInstructions(workspace, args = {}) {
  if (!workspace) return undefined;
  return taskBootstrapFromSnapshot({
    projectInstructions: readProjectInstructions(workspace, { targetPath: args.instructionPath })
  }, 'compact').projectInstructions;
}

function defaultTaskSteps(args = {}) {
  const title = String(args.title || args.objective || 'Complete requested work').trim().slice(0, 300) || 'Complete requested work';
  const objective = String(args.objective || '').trim();
  return [{
    id: 'goal',
    title,
    ...(objective && objective !== title ? { detail: objective.slice(0, 500) } : {}),
    status: 'in_progress'
  }];
}

const taskContextHandler = async (config, inputArgs = {}, context = {}) => {
  const args = { ...context?.requestTaskContext?.session, ...inputArgs };
  const workspace = resolveOptionalWorkspace(config, args);
  const task = startTask(workspace, args);
  const taskActivity = getToolActivity();
  const currentTask = taskActivity.tasks.find(item => String(item.id || item.taskId || '') === task.work_id) || null;
  const activeRelatedWork = compactActiveRelatedWork(taskActivity, currentTask || {});
  const taskResult = activeRelatedWork.length ? { ...task, activeRelatedWork } : task;
  const bootstrapMode = String(args.bootstrap || 'compact').toLowerCase();
  if (!workspace) return taskResult;
  if (bootstrapMode === 'none') {
    scheduleIntelligenceWarmup(workspace, config);
    const projectInstructions = taskProjectInstructions(workspace, args);
    return projectInstructions ? { ...taskResult, bootstrap: { projectInstructions } } : taskResult;
  }
  const snapshot = isInstalledRustBinding('relai_snapshot')
    ? await invokeInstalledWorkBootstrap(config, workspace.alias, task.work_id, bootstrapMode === 'full', args.instructionPath, context)
    : await repoSnapshot(workspace, config, {
      maxEntries: bootstrapMode === 'full' ? undefined : 64,
      includeFiles: bootstrapMode === 'full',
      instructionPath: args.instructionPath
    }, context);
  const hostContextSummary = String(args.contextSummary || '').trim().slice(0, 3000);
  const taskQuery = [task.objective, task.title, hostContextSummary].filter(Boolean).join(' ');
  const recoveredSession = context?.requestTaskContext?.session;
  const recoveredTask = recoveredSession && String(recoveredSession.id || recoveredSession.taskId || '') === task.work_id
    ? compactSessionSummary(recoveredSession)
    : null;
  const suggestedSkills = selectRelevantSkills(snapshot.skills, taskQuery, { limit: 3 });
  const continuityAuthority = { principalFingerprint: principalFingerprint(context.principal), authorizedWorkspaces: context.authorizedWorkspaces || [] };
  const relatedTasks = readRelevantTaskEpisodes(config, workspace.alias, taskQuery, { ...continuityAuthority, excludeTaskId: task.work_id, limit: 3 });
  const continuity = buildTaskContinuity(config, {
    ...continuityAuthority,
    workspace: workspace.alias,
    query: taskQuery,
    excludeTaskId: task.work_id,
    conversationId: context?.conversationId
  });
  const supplemental = rankBootstrapGroups(taskQuery, {
    suggestedSkills,
    relatedTasks,
    ...continuity
  }, knowledgeSettings(config).maxBootstrapBytes);
  const baseBootstrap = taskBootstrapFromSnapshot(snapshot, bootstrapMode);
  let cachedIntelligence = null;
  const callerSignal = combineAbortSignals(context.signal, getCurrentTaskAbortSignal());
  const cachedOptions = { signal: callerSignal, optional: true, cachedLookupBudgetMs: 250 };
  try {
    cachedIntelligence = bootstrapMode === 'full'
      ? await repositoryIntelligence.cachedContext(workspace, config, { ...cachedOptions, maxResults: 10 })
      : await repositoryIntelligence.cachedSummary(workspace, config, cachedOptions);
  } catch (error) {
    if (callerSignal?.aborted) throw callerSignal.reason || error;
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] cached intelligence fallback:', error);
  }
  const bootstrap = {
    ...baseBootstrap,
    ...supplemental,
    ...(recoveredTask ? { recoveredTask } : {}),
    ...(hostContextSummary ? { hostContextSummary } : {}),
    ...(cachedIntelligence ? { repositoryIntelligence: cachedIntelligence } : {})
  };
  const result = { ...taskResult, bootstrap };
  scheduleIntelligenceWarmup(workspace, config);
  return result;
};

export function scheduleInstalledIntelligenceWarmup(config, alias) {
  if (alias && alias !== '@filesystem') scheduleIntelligenceWarmup(resolveWorkspace(config, alias), config);
}

function scheduleIntelligenceWarmup(workspace, config) {
  if (process.env.REL_AI_REDUCED_BACKGROUND_WORK === '1') return;
  const timer = setNodeTimeout(() => {
    void repositoryIntelligence.ensure(workspace, config, { watch: false }).catch(() => {});
  }, 0);
  timer.unref();
}

const taskPlanHandler = async (config, args, context) => {
  const taskId = String(context?.taskId || args.work_id || '').trim();
  const workspace = String(context?.requestTaskContext?.session?.workspace || '').trim();
  const result = await applyTaskProgressPatch(config, taskId, { steps: args.steps }, undefined, context);
  const plan = result?.plan || { revision: 0, steps: [] };
  // Legacy fixed Goal Mode retains its explicit plan-close behavior.
  // Adaptive goals require evidence evaluation; Loop plans finish iterations,
  // never the user's ongoing brief.
  if (plan.steps.length && plan.steps.some(step => step.status === 'completed')
    && plan.steps.every(step => ['completed', 'blocked', 'skipped'].includes(step.status))) {
    let goal = null;
    try { goal = goalControllerSummary(config, { work_id: taskId }, context); } catch {}
    const current = getToolActivity().tasks.find(item => String(item.id || item.taskId) === taskId);
    if (goal?.goalActive && goal.mode !== 'loop' && goal.strategy !== 'adaptive'
      && Number(current?.activeCalls || 0) === 1) {
      const blocked = plan.steps.filter(step => step.status === 'blocked').map(step => step.title);
      const summary = blocked.length
        ? `Completed feasible plan steps; externally blocked: ${blocked.join('; ').slice(0, 650)}`
        : 'Completed all planned work steps.';
      const completion = await completeTask(config, { work_id: taskId, summary }, context);
      if (!completion?.completionKnown) throw new Error('Goal Mode work plan could not be finalized safely. Use relai_work finish after resolving the reported completion blocker.');
    }
  }
  return {
    ok: true,
    ...(workspace ? { workspace } : {}),
    work_id: taskId,
    plan,
    message: result?.changed
      ? `Task plan updated with ${plan.steps.length} step${plan.steps.length === 1 ? '' : 's'}.`
      : 'Task plan is unchanged.'
  };
};

const HANDLERS = Object.freeze({
  composeTools,
  startTask: startTaskHandler,
  goalStatus,
  goalStop: stopGoal,
  goalPause: pauseGoal,
  goalResume: resumeGoal,
  goalUpdate: updateGoal,
  taskContext: taskContextHandler,
  taskPlan: taskPlanHandler,
  repoSnapshot: inWorkspace(async (workspace, config, args, context) => {
    const result = await repoSnapshot(workspace, config, args, context);
    scheduleIntelligenceWarmup(workspace, config);
    return result;
  }),
  read: inWorkspace((workspace, config, args, context) => relaiReadAsync(workspace, config, args, context)),
  search: selectSearchHandler({ inWorkspace, withWorkflowTaskContext, scheduleIntelligenceWarmup }),
  codeInspect: inWorkspace((workspace, config, args, context) => relaiCodeInspect(workspace, config, withWorkflowTaskContext(config, workspace, args, context), context)),
  exec: inWorkspace((workspace, config, args, context) => relaiExec(workspace, config, args, context)),
  processStart: inWorkspace((workspace, config, args, context) => publicProcessResult(startManagedProcess(workspace, config, args, context))),
  processRead: (config, args, context) => publicProcessResult(readManagedProcessAsync(config, args, context)),
  processWrite: (config, args, context) => writeManagedProcess(config, args, context),
  processStop: (config, args, context) => publicProcessResult(stopManagedProcess(config, args, context)),
  processList: (config, args, context) => listManagedProcessesAsync(config, args, context),
  ui: inWorkspace((workspace, config, args, context) => runUiAction(workspace, config, args, context)),
  browser: inWorkspace((workspace, config, args, context) => runLocalBrowserAction(workspace, config, args, context)),
  desktop: inWorkspace((workspace, config, args, context) => runDesktopAction(workspace, config, args, context)),
  computer: inWorkspace((workspace, config, args, context) => runComputerAction(workspace, config, args, context)),
  semanticSearch: inWorkspace((workspace, config, args, context) => relaiSemanticSearch(workspace, config, withWorkflowTaskContext(config, workspace, args, context), context)),
  diagnosticsRun: inWorkspace((workspace, config, args, context) => relaiDiagnosticsRun(workspace, config, args, context)),
  tidyPlan: inWorkspace(async (workspace, config, args, context) => {
    if (isInstalledRustBinding('relai_changes', {action:'tidy_plan'})) {
      const { invokeInstalledTidyPlan } = await import('../mcp/installedRustActions.ts');
      return invokeInstalledTidyPlan(config, workspace, args, context);
    }
    return workspaceTidyPlan(workspace, config, args, context);
  }),
  tidyRun: inWorkspace((workspace, config, args, context) => workspaceTidyRun(workspace, config, args, context)),
  runChecks: inWorkspace((workspace, config, args, context) => relaiVerify(workspace, config, mapCheckArgs(args), context)),
  httpProbe: inWorkspace((workspace, config, args, context) => relaiHttpProbe(workspace, config, args, context)),
  diff: inWorkspace(async (workspace, config, args, context) => {
    const reviewArgs = withTaskOwnedReviewContext(config, workspace, args, context);
    if (isInstalledRustBinding('relai_changes', {action:'diff'})) {
      const { invokeInstalledDiff } = await import('../mcp/installedRustActions.ts');
      return invokeInstalledDiff(config, workspace, reviewArgs, context);
    }
    return legacyPublicDiff(workspace, config, reviewArgs, context);
  }),
  reviewCheckpoint: inWorkspace(async (workspace, config, args, context) => {
    const scope = String(args.scope || '').trim();
    const taskId = String(context.taskId || args.work_id || '').trim();
    if (scope === 'task' && !taskId) throw new Error("relai_changes action 'checkpoint' with scope:'task' requires work_id.");
    const reviewArgs = scope === 'workspace' || !taskId
      ? { ...args, scope: 'workspace' }
      : withTaskOwnedReviewContext(config, workspace, args, context);
    if (isInstalledRustBinding('relai_changes', {action:'checkpoint'})) {
      // Use only the caller's admitted, ownership-bounded arguments. The
      // checkpoint owner can request one Diff, never a different Git scope.
      const { invokeInstalledCheckpoint } = await import('../mcp/installedRustActions.ts');
      return invokeInstalledCheckpoint(config, workspace, args, context,
        signal => relaiDiff(workspace, config, reviewArgs, {...context,signal}));
    }
    const review = await relaiDiff(workspace, config, reviewArgs);
    return createReviewCheckpoint(workspace, config, review);
  }),
  reviewReplay: inWorkspace((workspace, config, args, context) => replayReviewCheckpointAsync(workspace, config, args.checkpointId, context)),
  restorePaths: inWorkspace((workspace, config, args, context) => relaiRestorePaths(workspace, config, args, context)),
  status: relaiStatus,
  operationResult,
  workspaceHistory,
  gitCommit: inWorkspace(async (workspace, config, args, context) => {
    const commitArgs = withTaskOwnedCommitContext(config, workspace, args, context);
    const result = await relaiGitCommit(workspace, config, commitArgs, context);
    if (args?.dryRun !== true && result?.committed === true && commitArgs._taskId && Array.isArray(result.paths) && result.paths.length) {
      try {
        releaseTaskChangedFiles(config, commitArgs._taskId, workspace.alias, result.paths);
      } catch (error) {
        // Git already returned a proven physical result. The wrapper itself
        // has not completed; keep these facts without repeating publication.
        throw Object.assign(error instanceof Error ? error : new Error(String(error)), { handlerResult: result });
      }
    }
    return result;
  }),
  gitPush: inWorkspace((workspace, config, args, context) => relaiGitPush(workspace, config, args, context)),
  gitDraftPr: inWorkspace((workspace, config, args) => relaiGitDraftPr(workspace, config, args)),
  edit: inWorkspace((workspace, config, args, context) => planEdit(workspace, config, args, context)),
  stopTaskOperations,
  cancelTask,
  completeTask
});

function withWorkflowTaskContext(config, workspace, args, context = {}, observedTopology = null) {
  const taskId = String(context.taskId || args.work_id || '').trim();
  if (!taskId) return args;
  const requestState = requestTaskState(context, taskId);
  let owned = Array.isArray(requestState?.integrity?.taskOwnedChangedFiles)
    ? [...requestState.integrity.taskOwnedChangedFiles]
    : [];
  let packagePaths = [];
  let readEvidence = [];
  try {
    if (!requestState?.integrity) owned = taskOwnedChangedFiles(config, taskId, workspace.alias);
    const topology = observedTopology || requestState?.topology || discoverRepositoryTopology(workspace.path);
    if (requestState && !requestState.topology) requestState.topology = topology;
    packagePaths = [...new Set(owned.map(file => packageForPath(topology, file)?.path).filter(value => value && value !== '.'))];
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] workflow context ownership fallback:', error);
  }
  try {
    const evidence = requestState?.workflowContextEvidence || readRecentWorkflowEvidence(config, taskId, 30);
    if (requestState && !requestState.workflowContextEvidence) requestState.workflowContextEvidence = evidence;
    readEvidence = evidence
      .flatMap(receipt => Array.isArray(receipt?.metadata?.reads) ? receipt.metadata.reads : [])
      .slice(-100);
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] workflow evidence fallback:', error);
  }
  return { ...args, _workflowContext: { taskOwnedPaths: owned, packagePaths, readEvidence } };
}


// Only an owner-admitted, currently running Search reaches this helper. It
// never accepts a path, command, workspace or Work ID from a public caller.
// All labels below are from the Rust collection; the reply contains ordinals,
// already-known Work digests and numeric ranking facts, never filenames.
export async function installedSearchHints(config, scope, {labels, packages, graph}, signal) {
  const direct = scope.workspaceAlias === '@filesystem';
  const workspace = direct ? {alias:'@filesystem'} : resolveWorkspace(config, scope.workspaceAlias);
  if (workspace.alias !== scope.workspaceAlias || (graph && direct)) throw new Error('Invalid Search scope.');
  const facts = scope.workId
    ? withWorkflowTaskContext(config, workspace, {work_id:scope.workId}, {},
      {packages:packages.map(path => ({path}))})._workflowContext : {};
  const evidence = workflowPathEvidence(facts);
  const masks = labels.map(path => evidence(path)[0]);
  const positions = new Map(labels.map((path, position) => [path, position]));
  const reads = [];
  for (const read of facts.readEvidence || []) {
    const index = positions.get(String(read?.path || '').replaceAll('\\', '/'));
    if (index === undefined || !/^[a-f0-9]{64}$/.test(String(read?.sha256 || ''))) continue;
    const start = Number(read.startLine || 1), end = Number(read.endLine || Number.MAX_SAFE_INTEGER);
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start < 1 || end < start) continue;
    reads.push([index, String(read.sha256), start, end]);
  }
  const answer = {masks, reads, scores:[]};
  if (!graph) return answer;
  let status;
  try { status = repositoryIntelligence.status(workspace, config); }
  catch { return answer; }
  if (status?.dirty === true || status?.metadata?.freshness !== 'current') return answer;
  const cached = await repositoryIntelligence.searchGraphContext(
    workspace, config, labels.slice(0, 100).map(path => ({path})), {signal});
  signal?.throwIfAborted();
  if (cached?.freshness !== 'current' || !cached?.rankedPaths?.length ||
      !Number.isSafeInteger(cached.generation) || cached.generation <= 0) return answer;
  const scores = [];
  for (const [index, label] of labels.slice(0, 100).entries()) {
    const score = cached.pathScores?.[label];
    if (Number.isFinite(score) && score > 0 && score <= 500) scores.push([index, score]);
  }
  return scores.length ? {...answer, scores, freshness:'current', generation:cached.generation} : answer;
}

function withTaskOwnedReviewContext(config, workspace, args, context = {}) {
  const taskId = String(context.taskId || args.work_id || '').trim();
  if (!taskId || args.scope === 'workspace') return args;
  const cached = requestTaskState(context, taskId)?.integrity;
  const integrity = cached || readTaskIntegrity(config, taskId, workspace.alias);
  if (!integrity) {
    throw taskError('TASK_INTEGRITY_STATE_MISSING', 'Task-scoped review requires authoritative owned-path evidence. The requested review was not broadened to workspace scope.', { retryable: false });
  }
  const paths = deliverableTaskOwnedFiles(integrity);
  const mixed = new Set([...(integrity.baseline?.changedFiles || []), ...taskCommitOwnership(config, taskId, workspace.alias).conflictingFiles]);
  // Ownership caveats describe only already selected paths; they never widen the diff.
  return { ...args, _taskOwnedPaths: paths, _mixedOwnershipPaths: paths.filter(file => mixed.has(file)),
    // A later status read cannot prove what was dirty when this task began.
    _scopeUncertain: integrity.baseline?.observationComplete !== true };
}

function withTaskOwnedCommitContext(config, workspace, args, context = {}) {
  const taskId = String(context.taskId || args.work_id || '').trim();
  if (!taskId) return args;
  const ownership = taskCommitOwnership(config, taskId, workspace.alias);
  return {
    ...args,
    _taskId: taskId,
    _taskOwnedPaths: ownership.ownedFiles,
    _taskConflictingPaths: ownership.conflictingFiles
  };
}

function requestTaskState(context, taskId) {
  const state = context?.requestTaskContext;
  return state && state.taskId === taskId ? state : null;
}
// Archiving recovery is a dashboard-only control, not a field in any of
// the closed public start, read or stop output schemas.
async function publicProcessResult(result) {
  const { canArchiveRecovery: _dashboardOnly, ...response } = await result;
  return response;
}

/**
 * @param {(workspace: any, config: Record<string, any>, args: Record<string, any>, context: { connector?: boolean, taskId?: string, requestHeaders?: Record<string, string> }) => any} handler
 */
function inWorkspace(handler) {
  /**
   * @param {Record<string, any>} config
   * @param {Record<string, any>} [args]
   * @param {{ connector?: boolean, taskId?: string, requestHeaders?: Record<string, string> }} [context]
   */
  return (config, args = {}, context = {}) => {
    const workspace = context?.workspaceOverride || resolveWorkspace(config, args.workspace);
    return handler(workspace, config, args, context);
  };
}

/**
 * @param {Record<string, any> & { command?: string, check?: string, commands?: string[], checks?: string[], commandsText?: string, checksText?: string }} [args]
 */
function mapCheckArgs(args = {}) {
  return {
    ...args,
    command: args.command || args.check,
    commands: args.commands || args.checks,
    commandsText: args.commandsText || args.checksText
  };
}

/**
 * @param {string} handlerName
 */
export { HANDLERS };

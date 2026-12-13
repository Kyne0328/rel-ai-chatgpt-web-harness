// Host-side capabilities shared by both registered Checks owners. This module
// cannot choose executable units, launch commands, retry validation, or decide
// the result. The existing Work owner supplies the queue, journal and writer.
import * as path from 'node:path';
import { summarizeCommand } from '../process.js';
import { outputSpillOwner } from '../outputSpill.js';
import { selectValidationLevel } from '../validationStrategy.js';
import { resolvePolicy } from '../policyResolver.js';
import { getCurrentTaskAbortSignal, getCurrentToolActivityContext } from '../toolActivity.js';
import { readTaskIntegrity, readWorkspaceIntegrity, taskOwnedChangedFiles } from '../taskIntegrity.ts';
import { retryStateDatabaseBusy } from '../stateDatabase.ts';
import { readRecentWorkflowEvidence, recordWorkflowEvidenceBatch } from '../taskHistoryStore.ts';
import { buildWorkflowEvidenceReceipt, checkEvidenceReusable } from '../workflow/evidence.js';
import { sanitizeDisplayText } from '../taskObservability.js';
import { combineAbortSignals, isTimeoutAbort } from '../abortSignals.js';
import { resolveOneShotTimeoutMs } from '../executionControl.js';
import { isClearlyReadOnlyExec } from '../executionClassification.js';
import { runValidationCommandWithMutationOwnership } from './mutationCheck.js';
import { finalizeValidationResult, normalizeCompletionSummary } from '../tools/completion.js';
import { createValidationFingerprint, createValidationPlan, readValidationPlan } from './validationPlan.js';
import { runSpan } from '../telemetry.js';

import { parallel, runPlan, sequence, step } from '../executionPlan.js';
import { recordExecutionPlanMetrics } from '../executionObservability.js';
import { buildCheckExecutionStages } from '../workflow/checkExecution.js';
import { hasRequestedChecks, discoverVerifyCandidates } from './validationChecks.js';
import { noChecksValidationResult } from './validationNoChecks.js';
import { OPERATION_IDS as OP } from '../tools/operationIds.js';
import {
  boundCheckOutput,
  checkResultStatus,
  publishValidationProgress
} from './validationProgress.js';

export async function verificationInputs(workspace, config, args, context) {
  const currentTaskId = String(getCurrentToolActivityContext()?.taskId || context.taskId || args.work_id || '').trim();
  const logicalWorkspaceAlias = String(workspace.alias || '').trim();
  const signal = combineAbortSignals(
    getCurrentTaskAbortSignal(),
    context.signal
  );
  const suppliedChangedFiles = Array.isArray(args.changedFiles)
    ? [...new Set(args.changedFiles.map(file => String(file || '').trim()).filter(Boolean))]
    : [];
  const requestIntegrity = currentTaskId && context.requestTaskContext?.taskId === currentTaskId
    ? context.requestTaskContext.integrity
    : null;
  const ownedChangedFiles = currentTaskId
    ? Array.isArray(requestIntegrity?.taskOwnedChangedFiles)
      ? [...requestIntegrity.taskOwnedChangedFiles]
      : taskOwnedChangedFiles(config, currentTaskId, logicalWorkspaceAlias)
    : [];
  const validationScope = suppliedChangedFiles.length ? suppliedChangedFiles : ownedChangedFiles;
  let effectiveArgs = args;
  let validationPlan = null;
  let planSelection = '';
  let currentFingerprint = null;
  if (!args.planId && !hasRequestedChecks(args)) {
    validationPlan = await createValidationPlan(workspace, config, {
      release: String(args.level || '').toLowerCase() === 'release',
      changedFiles: validationScope,
      signal
    });
    currentFingerprint = validationPlan.workspaceFingerprint
      ? { fingerprint: validationPlan.workspaceFingerprint }
      : null;
    planSelection = String(args.planLevel || args.level || validationPlan.recommended || 'focused').toLowerCase();
    const plannedChecks = validationPlan.checks?.[planSelection];
    if (!Array.isArray(plannedChecks)) throw new Error(`Validation plan has no '${planSelection}' check set.`);
    effectiveArgs = { ...args, checks: plannedChecks };
  } else if (args.planId) {
    validationPlan = readValidationPlan(config, args.planId, workspace);
    currentFingerprint = await createValidationFingerprint(workspace, config, {
      paths: validationPlan.validationScope || validationPlan.changedFiles || [],
      signal
    });
    if (!validationPlan.workspaceFingerprint || validationPlan.workspaceFingerprint !== currentFingerprint.fingerprint) {
      throw new Error('Validation plan is stale because relevant workspace content changed. Run relai_validate with action "checks" again to generate a current internal plan.');
    }
    planSelection = String(args.planLevel || args.level || validationPlan.recommended || 'focused').toLowerCase();
    const plannedChecks = validationPlan.checks?.[planSelection];
    if (!Array.isArray(plannedChecks)) throw new Error(`Validation plan has no '${planSelection}' check set.`);
    effectiveArgs = { ...args, checks: plannedChecks };
  }

  const fingerprintScope = Array.isArray(validationPlan?.validationScope)
    ? validationPlan.validationScope
    : validationScope;
  const level = String(planSelection === 'focused' ? 'quick' : (args.level || planSelection || 'standard')).toLowerCase();
  const complete = args.complete === true;
  if (complete && !currentTaskId) throw new Error('relai_validate complete:true requires work_id because it closes a durable work session.');
  const completionSummary = complete ? normalizeCompletionSummary(resolveCompletionSummary(args, context)) : '';
  const discovery = discoverVerifyCandidates(effectiveArgs, workspace.path, level);
  const { level: validationLevel, reason: validationLevelReason, changedFiles } = selectValidationLevel(workspace.path, workspace, args.validationLevel, validationScope);
  const retryOptions = { signal, deadlineAtMs: Number(context.deadlineAtMs) };
  const policy = await retryStateDatabaseBusy(() => resolvePolicy(workspace, config), retryOptions);

  return { workspace, config, args, context, signal, currentTaskId, logicalWorkspaceAlias, requestIntegrity,
    validationPlan, planSelection, currentFingerprint, fingerprintScope, level, complete, completionSummary,
    discovery, validationLevel, validationLevelReason, changedFiles, policy, retryOptions };
}

export function noVerificationUnits(state, skippedChecks) {
  const { workspace, config, level, discovery: { aliasNormalizations }, validationLevel, validationLevelReason,
    changedFiles, policy, fingerprintScope, signal } = state;
  return noChecksValidationResult(workspace, config, {
    level, skippedChecks, aliasNormalizations, validationLevel,
    validationLevelReason, changedFiles, policy, validationScope: fingerprintScope, signal
  });
}

export async function runVerificationPlan(state, plan, runUnit) {
  const { workspace, config, args, context, signal, currentTaskId, logicalWorkspaceAlias,
    requestIntegrity, fingerprintScope, retryOptions } = state;
  let { currentFingerprint } = state;
  const { checks, checkUnits, skippedChecks, stopOnFailure, fullOutput, tailChars } = plan;
  const indexedResults = new Array(checks.length);
  if (!currentFingerprint) currentFingerprint = await createValidationFingerprint(workspace, config, { paths: fingerprintScope, signal });
  const recentEvidence = currentTaskId ? readRecentWorkflowEvidence(config, currentTaskId, 100) : [];
  const evidenceAuthority = currentTaskId ? (requestIntegrity || readTaskIntegrity(config, currentTaskId, logicalWorkspaceAlias)) : null;
  const readEvidenceWorkspace = () => retryStateDatabaseBusy(
    () => readWorkspaceIntegrity(config, logicalWorkspaceAlias, { timeoutMs: 0 }), retryOptions);
  const evidenceWorkspace = currentTaskId ? await readEvidenceWorkspace() : null;
  const evidenceReceipts = new Array(checks.length);
  const reusedCheckIds = new Array(checks.length);
  let executedUnits = 0;
  let reusedUnits = 0;
  const effectiveUnits = checks.map((command, index) => checkUnits[index] || {
    id: `explicit:${index}`,
    command,
    cwd: '.',
    kind: 'other',
    scopeKey: 'repository'
  });
  const executionStages = buildCheckExecutionStages(effectiveUnits);
  const visibleResults = () => indexedResults.filter(Boolean);
  const activeChecks = new Map();
  const activeCheckNames = () => [...activeChecks.values()];

  publishValidationProgress({ checks, skippedChecks, results: [], currentIndex: 0, resultStatus: 'pending', activeChecks: [] });

  const planStages = executionStages.map(stage => {
    const nodes = stage.items.map(({ unit, index, policy: executionPolicy }) => step(
      `validation ${index + 1}`,
      async () => {
        const command = unit.command;
        const commandId = unit.id || `explicit:${index}`;
        let evidenceFingerprint = currentFingerprint;
        let reusable = null;
        if (currentTaskId && !String(commandId).startsWith('explicit:')) {
          evidenceFingerprint = await createValidationFingerprint(workspace, config, {
            paths: fingerprintScope,
            repositoryWide: true,
            signal
          });
          if (recentEvidence.length) {
            const reuseAuthority = readTaskIntegrity(config, currentTaskId, logicalWorkspaceAlias);
            const reuseWorkspace = await readEvidenceWorkspace();
            reusable = recentEvidence.find(receipt => checkEvidenceReusable(receipt, {
              commandId,
              command,
              cwd: unit.cwd || '.',
              repositoryFingerprint: evidenceFingerprint.fingerprint,
              mutationGeneration: reuseAuthority?.mutationGeneration ?? 0,
              workspaceGeneration: reuseWorkspace?.generation ?? 0
            }));
          }
        }
        if (reusable) {
          const reusedSummary = { command, cwd: unit.cwd || '.', ok: true, reused: true };
          indexedResults[index] = reusedSummary;
          reusedUnits += 1;
          reusedCheckIds[index] = unit.id || command;
          publishValidationProgress({
            checks,
            skippedChecks,
            results: visibleResults(),
            currentCheck: sanitizeDisplayText(command, 300),
            currentIndex: index + 1,
            resultStatus: 'passed',
            activeChecks: activeCheckNames()
          });
          return reusedSummary;
        }

        const displayCommand = sanitizeDisplayText(command, 300) || `Check ${index + 1}`;
        activeChecks.set(index, displayCommand);
        publishValidationProgress({
          checks,
          skippedChecks,
          results: visibleResults(),
          currentCheck: displayCommand,
          currentIndex: index + 1,
          resultStatus: 'running',
          activeChecks: activeCheckNames()
        });
        let result;
        try {
          result = await runSpan(config, 'relai.validation.step', {
          'relai.workspace': workspace.alias,
          'relai.validation.command': command,
          'relai.validation.index': index + 1,
          'relai.validation.total': checks.length,
          'relai.validation.plan_id': String(args.planId || ''),
          'relai.validation.parallel_safe': executionPolicy.parallelSafe === true,
          'relai.validation.kind': executionPolicy.kind
        }, () => runValidationCommandWithMutationOwnership(workspace, config, command, () => runUnit(unit, index, {
          cwd: path.resolve(workspace.path, unit.cwd || '.'),
          timeout: resolveOneShotTimeoutMs(args, context, { minMs: 1000, maxMs: 24 * 60 * 60 * 1000, fallbackMs: 120000 }),
          signal,
          resourceClass: isClearlyReadOnlyExec({ command }) ? undefined : 'heavy',
          resourceOwner: workspace.alias,
          outputSpillTaskId: outputSpillOwner({ taskId: currentTaskId, workspace: logicalWorkspaceAlias, principal: context.principal }),
          ...(fullOutput ? { maxOutputBytes: 16 * 1024 * 1024 } : {})
        })));
        } finally {
          activeChecks.delete(index);
        }
        const summary = boundCheckOutput({ command, cwd: unit.cwd || '.', ...summarizeCommand(result) }, tailChars);
        if (result.executed === true) executedUnits += 1;
        indexedResults[index] = summary;
        if (summary.ok && currentTaskId) {
          const receipt = buildWorkflowEvidenceReceipt({
            tool: OP.VALIDATE_CHECKS,
            args: { command, cwd: unit.cwd || '.' },
            result: { ...summary, validationStatus: 'passed' },
            auditEntry: {
              ts: new Date().toISOString(),
              taskMutationGeneration: evidenceAuthority?.mutationGeneration || 0,
              taskWorkspaceGeneration: evidenceWorkspace?.generation || 0
            },
            repositoryFingerprint: evidenceFingerprint?.fingerprint || currentFingerprint.fingerprint,
            commandId
          });
          if (receipt) evidenceReceipts[index] = receipt;
        }
        publishValidationProgress({
          checks,
          skippedChecks,
          results: visibleResults(),
          currentCheck: displayCommand,
          currentIndex: index + 1,
          resultStatus: checkResultStatus(summary),
          activeChecks: activeCheckNames()
        });
        return summary;
      },
      {
        isSuccess: value => value?.ok === true,
        metadata: {
          index,
          kind: executionPolicy.kind,
          parallelSafe: executionPolicy.parallelSafe,
          resourceKey: executionPolicy.resourceKey,
          displayName: sanitizeDisplayText(unit.command, 120)
        }
      }
    ));
    return stage.parallel
      ? parallel(nodes, { maxConcurrency: nodes.length, stopOnFailure })
      : sequence(nodes, { stopOnFailure });
  });
  const execution = await runPlan(sequence(planStages, { stopOnFailure }), { signal });
  recordExecutionPlanMetrics('validation', execution.metrics);
  const results = visibleResults();
  const reusedChecks = reusedCheckIds.filter(Boolean);

  const interrupted = signal?.aborted === true;
  const contextFacts = {
    total:checks.length, executed:executedUnits, reused:reusedUnits,
    interrupted, deadlineExpired:isTimeoutAbort(signal), durable:Boolean(currentTaskId)
  };
  // No observation after a cancelled unit. Otherwise preserve the stock
  // fingerprint comparison including on failures and admission denials.
  const stopped = interrupted || results.some(row => row.cancelled === true);
  const finalFingerprint = stopped
    ? currentFingerprint
    : await createValidationFingerprint(workspace, config, { paths: fingerprintScope, signal });
  const scopeChanged = !stopped && finalFingerprint.fingerprint !== currentFingerprint.fingerprint;
  return { results, execution, reusedChecks, executedUnits, reusedUnits, evidenceReceipts,
    finalFingerprint, contextFacts: { ...contextFacts, scopeChanged } };
}

export async function finishVerification(state, plan, outcome, observations, verdict) {
  const { workspace, config, context, signal, currentTaskId, validationPlan, planSelection, fingerprintScope,
    level, completionSummary, discovery: { aliasNormalizations }, validationLevel, validationLevelReason,
    changedFiles, policy } = state;
  const { checks, skippedChecks, fullOutput } = plan;
  const { results, execution, reusedChecks, executedUnits, reusedUnits, evidenceReceipts, finalFingerprint } = outcome;
  const { ok, timedOut, queueTimedOut, cancelled, validationStatus } = verdict;
  const { admissionFailure, completedUnits } = observations;
  if (verdict.shouldRecord) {
    recordWorkflowEvidenceBatch(config, currentTaskId, evidenceReceipts.filter(Boolean), { defer: true });
  }
  const failedCheck = observations.failedCheck?.command || '';
  publishValidationProgress({
    checks,
    skippedChecks,
    results,
    observations,
    currentCheck: failedCheck ? sanitizeDisplayText(failedCheck, 300) : checks.at(-1),
    currentIndex: Math.min(results.length, checks.length),
    resultStatus: validationStatus,
    final: true,
    activeChecks: []
  });

  const nextAction = validationNextAction(verdict.recovery, admissionFailure?.resourceReason || '');
  const validationFingerprint = finalFingerprint.fingerprint;
  const validationResult = {
    ok,
    workspace: workspace.alias,
    level,
    checks,
    commands: checks,
    results,
    skippedChecks,
    aliasNormalizations,
    validationLevel,
    validationLevelReason,
    changedFiles,
    policy,
    validated: verdict.validated,
    ...(admissionFailure ? {
      admissionBlocked: true, errorCode: admissionFailure.errorCode,
      blockedResource: admissionFailure.blockedResource, resourceReason: admissionFailure.resourceReason,
      retryable: true
    } : {}),
    ...(queueTimedOut ? { queueTimedOut: true } : {}),
    validationStatus,
    ...(timedOut ? { timedOut: true } : {}),
    validationFingerprint,
    validationScope: finalFingerprint.scopePaths || fingerprintScope,
    cancelled,
    completedUnits,
    executedUnits,
    reusedUnits,
    reusedChecks,
    totalUnits: checks.length,
    execution: execution.metrics,
    ...(failedCheck ? { failedCheck } : {}),
    nextAction,
    ...(validationPlan ? { planId: validationPlan.planId, planSelection, planCreatedAt: validationPlan.createdAt } : {}),
    ...(fullOutput ? { fullOutput: true } : {})
  };
  if (!ok || !state.complete || !verdict.finalize) return validationResult;
  return finalizeValidationResult(config, workspace, validationResult, completionSummary, { ...context, signal });
}

// Render the Rust-selected recovery code without forwarding resource details
// or the original check text through the projection.
const VALIDATION_NEXT_ACTION = Object.freeze({
  passed: 'Validation passed for the current repository state.',
  passed_durable: 'Validation passed for the current repository state and was recorded for this durable work session.',
  cancelled: 'Validation was cancelled; partial results are preserved as evidence.',
  unconfirmed: 'Validation is inconclusive because process-tree termination could not be confirmed. Recover the owned process before rerunning checks.',
  stale: 'Validation became stale because relevant repository content changed while checks were running.',
  failed: 'One or more requested validation checks failed; review the failing validation results, correct the checks or code, then rerun validation.'
});
function validationNextAction(code, resourceReason) {
  if (code === 'blocked' || code === 'partially_blocked') {
    const title = code === 'blocked' ? 'Validation checks' : 'Some validation checks';
    return title + ' did not start because host resource admission was blocked. ' + resourceReason
      + ' Wait for an execution slot to become available, then retry validation.';
  }
  return VALIDATION_NEXT_ACTION[code];
}

function resolveCompletionSummary(args = {}, context = {}) {
  const supplied = String(args.summary || '').trim();
  if (supplied) return supplied;
  const session = context?.requestTaskContext?.session || {};
  const title = String(session.title || '').trim();
  const objective = String(session.objective || '').trim();
  if (title) return `Completed ${title}.`;
  if (objective) return `Completed task: ${objective}`;
  return 'Validation passed and the task completed.';
}

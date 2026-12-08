import { snapshotFilePage } from '../bridge/snapshotProjection.js';
import { isDeepStrictEqual } from 'node:util';

import { fallbackOperationReceipt } from '../mcp/fallbackExecutions.js';
import { slimCompactPublicResult } from './compactResult.js';
import { executionOutcome } from '../executionOutcome.js';
import { utf8Head } from './responseBudget.js';
import { OPERATION_IDS as OP } from './operationIds.js';
import { withTaskIdentity } from './task.js';
import {
  compactCommandResult,
  compactProcessMetadata,
  compactRepositoryState,
  policySentence,
  pruneEmpty
} from './connectorHelpers.js';

const ENV_ARRAY_FIELDS = new Set(['keys', 'missingKeys', 'extraKeys', 'malformedLines', 'templateMalformedLines']);

const RESULT_IDENTITY_FIELDS = new Set(['workspace', 'action', 'sessionId', 'tabId', 'processId', 'observationId', 'semanticObservationId', 'targetId']);

function serializeConnectorResult({ publicName, action, operationName, value, args = {}, workId = '' }) {
  const compacted = compactForConnector(operationName, value, args);
  const operationResult = value?.timeline && compacted && typeof compacted === 'object' ? { ...compacted, timeline: value.timeline } : compacted;
  const publicResult = slimCompactPublicResult(publicName, action, operationResult);
  const identified = withTaskIdentity(publicResult, workId);
  let result = identified;
  if (!shouldReturnTaskIdentity(publicName, value, args) && identified && typeof identified === 'object' && !Array.isArray(identified)) {
    const { work_id: _workId, ...withoutTaskEcho } = identified;
    result = withoutTaskEcho;
  }
  return shouldPruneArgumentEchoes(publicName, value)
    ? pruneArgumentEchoes(result, args)
    : result;
}

function shouldReturnTaskIdentity(publicName, value, args) {
  if (!String(args?.work_id || '').trim()) return true;
  if (publicName === 'relai_work' || value?.ok === false) return true;
  if (String(value?.status || '') === 'running' || value?.operationId) return true;
  return Array.isArray(value?.completedOperations) && value.completedOperations.length > 0;
}

function shouldPruneArgumentEchoes(publicName, value) {
  if (publicName === 'relai_work' || value?.ok === false) return false;
  if (String(value?.status || '') === 'running' || value?.operationId) return false;
  return !(Array.isArray(value?.completedOperations) && value.completedOperations.length > 0);
}

function pruneArgumentEchoes(value, args) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return value;
  const result = { ...value };
  for (const [key, argument] of Object.entries(args || {})) {
    if (key === 'work_id' || RESULT_IDENTITY_FIELDS.has(key) || !Object.hasOwn(result, key)) continue;
    if (isDeepStrictEqual(result[key], argument)) delete result[key];
  }
  return result;
}


function compactForConnector(name, value, args = {}) {
  if (!value || typeof value !== 'object') return value;
  switch (name) {
    case OP.READ: {
      if (!Array.isArray(value.items)) return value;
      const items = value.items.map(item => {
        if (!item || typeof item !== 'object') return item;
        const guidance = item.writeGuidance;
        const next = { ...item };
        delete next.cacheHit;
        if (String(args.guidanceMode || '').toLowerCase() !== 'full') {
          delete next.writeGuidance;
          if (guidance?.recommendedMode === 'exact-replace') {
            next.writeHint = 'Large or interpolation-heavy file - prefer relai_edit with oldText/newText over a full rewrite.';
          }
        }
        return next;
      });
      return { ...value, items };
    }
    case OP.WORK_STATUS:
    case OP.WORK_RESULT: {
      const full = String(args.detail || '').toLowerCase() === 'full';
      const workspace = value.workspace && typeof value.workspace === 'object'
        ? pruneEmpty(full ? {
            alias: value.workspace.alias,
            discoveredCommandKeys: value.workspace.discoveredCommandKeys,
            repository: compactRepositoryState(value.workspace.repository, { includeWorkspace: false }),
            error: value.workspace.error
          } : {
            alias: value.workspace.alias,
            error: value.workspace.error
          })
        : value.workspace;
      const targeted = Boolean(args.workspace || args.work_id || args.operationId);
      if (!full && targeted) {
        const compatibility = value.runtimeCompatibility
          ? pruneEmpty({
              status: value.runtimeCompatibility.status,
              sourceParity: value.runtimeCompatibility.sourceParity,
              compatible: value.runtimeCompatibility.compatible,
              restartRequired: value.runtimeCompatibility.restartRequired,
              activeTasksPreventRestart: value.runtimeCompatibility.activeTasksPreventRestart,
              message: value.runtimeCompatibility.message
            })
          : undefined;
        return pruneEmpty({
          ok: value.ok,
          workspace,
          work_id: value.work_id,
          task: value.task,
          activeRelatedWork: value.activeRelatedWork,
          backgroundOperation: args.operationId && args.includeResult !== false ? value.backgroundOperation : fallbackOperationReceipt(value.backgroundOperation),
          backgroundOperations: value.backgroundOperations,
          operationCursor: value.operationCursor,
          operationsHasMore: value.operationsHasMore,
          truncated: value.truncated,
          originalBytes: value.originalBytes,
          nextAction: value.nextAction,
          error: value.error,
          errorCode: value.errorCode,
          operationId: value.operationId,
          runtime: value.runtime?.buildIdentity ? { buildIdentity: value.runtime.buildIdentity } : undefined,
          runtimeCompatibility: compatibility
        });
      }
      return pruneEmpty({
        ok: value.ok,
        version: value.version,
        runtime: value.runtime,
        repositoryRuntime: value.repositoryRuntime,
        runtimeCompatibility: value.runtimeCompatibility,
        toolSurface: value.toolSurface ? {
          schemaVersion: value.toolSurface.schemaVersion,
          toolSurfaceVersion: value.toolSurface.toolSurfaceVersion,
          toolCount: value.toolSurface.toolCount,
          deprecations: value.toolSurface.deprecations
        } : undefined,
        workspace,
        work_id: value.work_id,
        task: value.task,
        activeRelatedWork: value.activeRelatedWork,
        backgroundOperation: value.backgroundOperation,
        backgroundOperations: value.backgroundOperations,
        operationCursor: value.operationCursor,
        operationsHasMore: value.operationsHasMore,
        truncated: value.truncated,
        originalBytes: value.originalBytes,
        nextAction: value.nextAction,
        error: value.error,
        errorCode: value.errorCode,
        operationId: value.operationId,
        state: workspace && value.workspace ? policySentence(value.workspace.policy) : null,
        workspaceCount: value.workspaceCount,
        workspaceAliases: value.workspaceAliases
      });
    }
    case OP.CHANGES_DIFF:
      return compactReviewResult(value);
    case OP.CHANGES_CHECKPOINT:
    case OP.CHANGES_REPLAY:
      return pruneEmpty({ ...compactReviewResult(value), checkpointId: value.checkpointId, payloadSha256: value.payloadSha256, createdAt: value.createdAt, replayed: value.replayed });
    case OP.VALIDATE_CHECKS:
      return pruneEmpty({
        ok: value.ok,
        workspace: value.workspace || args.workspace,
        level: value.level,
        checks: value.checks,
        results: Array.isArray(value.results)
          ? value.results.map(result => compactCommandResult(result, { fullOutput: args.fullOutput === true || value.fullOutput === true }))
          : value.results,
        skippedChecks: value.skippedChecks,
        completedUnits: value.completedUnits,
        executedUnits: value.executedUnits,
        reusedUnits: value.reusedUnits,
        reusedChecks: value.reusedChecks,
        totalUnits: value.totalUnits,
        failedCheck: value.failedCheck,
        admissionBlocked: value.admissionBlocked,
        queueTimedOut: value.queueTimedOut,
        errorCode: value.errorCode,
        blockedResource: value.blockedResource,
        resourceReason: value.resourceReason,
        retryable: value.retryable,
        resourcePressure: value.resourcePressure,
        timedOut: value.timedOut,
        cancelled: value.cancelled,
        validated: value.validated,
        validationStatus: value.validationStatus,
        completionKnown: value.completionKnown,
        state: value.state,
        completionPending: value.completionPending,
        iterationCompleted: value.iterationCompleted,
        iterationCount: value.iterationCount,
        mode: value.mode,
        endReason: value.endReason,
        completionSource: value.completionSource,
        summary: value.summary,
        validationAt: value.validationAt,
        planId: value.planId,
        planSelection: value.planSelection,
        planCreatedAt: value.planCreatedAt,
        changedFiles: value.completionKnown === true ? value.changedFiles : undefined,
        residualChangedFiles: value.completionKnown === true ? value.residualChangedFiles : undefined,
        residualState: value.completionKnown === true ? value.residualState : undefined,
        message: value.message,
        nextAction: value.nextAction,
        fullOutput: value.fullOutput
      });
    case OP.EDIT:
      return pruneEmpty({
        ok: value.ok,
        workspace: value.workspace,
        operation: value.operation,
        path: value.path,
        changed: value.changed,
        ...(String(value.operation || '').startsWith('env-') ? {
          dryRun: value.dryRun,
          keys: value.keys,
          keyCount: value.keyCount,
          malformedLines: value.malformedLines,
          sha256: value.sha256,
          valuesReturned: value.valuesReturned,
          templatePath: value.templatePath,
          missingKeys: value.missingKeys,
          extraKeys: value.extraKeys,
          templateMalformedLines: value.templateMalformedLines,
          key: value.key,
          presentBefore: value.presentBefore,
          presentAfter: value.presentAfter
        } : {}),
        changedFiles: value.changedFiles,
        mutationEffect: value.mutationEffect,
        possibleChangedFiles: value.possibleChangedFiles,
        plannedChangedFiles: value.plannedChangedFiles,
        editCount: value.editCount,
        appliedCount: value.appliedCount,
        verified: value.verified,
        bytes: value.bytes,
        plannerPath: value.plannerPath,
        plannerReason: value.plannerReason,
        resultDetailsCompacted: value.resultDetailsCompacted,
        transaction: value.transaction,
        cleanupPending: value.cleanupPending,
        preflightAtomic: value.preflightAtomic,
        rollbackAtomic: value.rollbackAtomic,
        rollback: value.rollback,
        checks: value.checks?.ok === false ? compactForConnector(OP.VALIDATE_CHECKS, value.checks) : undefined,
        verify: value.verify?.ok === false ? compactForConnector(OP.VALIDATE_CHECKS, value.verify) : undefined,
        validationStatus: value.validationStatus,
        summary: value.summary,
        error: value.error,
        next: value.next,
        ...(args.returnDiff === true ? { diff: value.diff } : {})
      }, ENV_ARRAY_FIELDS);
    case OP.EXEC:
      return pruneEmpty({
        ok: value.ok,
        ...executionOutcome(value),
        workspace: value.workspace || args.workspace,
        command: value.command,
        shell: value.shell || undefined,
        cwd: value.cwd && value.cwd !== '.' ? value.cwd : undefined,
        stdout: value.stdout || undefined,
        stderr: value.stderr || undefined,
        environmentKeys: value.environmentKeys?.length ? value.environmentKeys : undefined,
        changedFiles: value.changedFiles?.length ? value.changedFiles : undefined,
        ephemeralChangedFiles: value.ephemeralChangedFiles?.length ? value.ephemeralChangedFiles : undefined,
        changedFilesTruncated: value.changedFilesTruncated === true ? true : undefined,
        mutationTracking: value.mutationTracking || undefined,
        mutationTrackingDetails: value.mutationTrackingDetails || undefined
      });
    case OP.PROCESS_LIST:
      return {
        ok: value.ok,
        processes: Array.isArray(value.processes) ? value.processes.map(compactProcessMetadata) : value.processes,
        count: value.count
      };
    case OP.PROCESS_READ:
      return pruneEmpty({ ...compactProcessMetadata(value), stdout: value.stdout, stderr: value.stderr });
    case OP.SNAPSHOT: {
      const files = snapshotFilePage(value.files, value.truncated);
      return pruneEmpty({
        ok: value.ok,
        workspace: value.workspace,
        manifests: value.manifests,
        discoveredCommands: value.discoveredCommands,
        projectInstructions: value.projectInstructions,
        skills: value.skills,
        skillDiscovery: value.skillDiscovery,
        fileCount: value.fileCount,
        files: files.values,
        returnedFileCount: files.count,
        omittedFiles: files.omitted,
        skippedCount: Array.isArray(value.skipped) ? value.skipped.length : undefined,
        truncated: files.truncated,
        next: files.omitted > 0 ? 'Use relai_search or targeted relai_read calls for omitted repository paths.' : undefined,
        hints: value.hints,
        git: value.git,
        recommendedFlow: value.recommendedFlow
      });
    }
    default:
      return value;
  }
}

function compactReviewResult(value) {
  const sensitiveUnavailable = value.errorCode === 'SENSITIVE_REVIEW_UNAVAILABLE';
  const mixed = new Set(Array.isArray(value.mixedOwnershipPaths) ? value.mixedOwnershipPaths : []);
  const mixedReview = Array.isArray(value.reviewedFiles) && value.reviewedFiles.some(file => mixed.has(file));
  return pruneEmpty({
    ...compactRepositoryState(value),
    staged: value.staged,
    path: value.path,
    reviewScope: value.reviewScope || value.reviewedScope,
    reviewedScope: value.reviewedScope,
    scopeGranularity: value.scopeGranularity === 'path' ? 'path' : undefined,
    // Keep the warning, not extra paths or internal evidence from a saved review.
    mixedOwnershipWarning: mixedReview ? 'A reviewed file contains both task and unrelated edits. Check individual hunks.' : undefined,
    scopeUncertain: value.scopeUncertain === true ? true : undefined,
    scopeWarning: value.scopeUncertain === true ? 'Change tracking is incomplete. Other files may have changed.' : undefined,
    reviewHash: value.reviewHash,
    reviewedFiles: value.reviewedFiles,
    excludedWorkspaceFiles: value.excludedWorkspaceFiles,
    excludedWorkspaceFilesComplete: value.excludedWorkspaceFilesComplete,
    diff: value.diff,
    // Older saved reviews do not prove whether their diff was byte-limited.
    diffTruncated: typeof value.diffTruncated === 'boolean' ? value.diffTruncated : undefined,
    untrackedReadOmitted: typeof value.untrackedReadOmitted === 'boolean' ? value.untrackedReadOmitted : undefined,
    warning: [
      value.diffTruncated === true && 'This review contains a partial diff. Replay returns the same partial content; narrow the path or increase maxBytes on a new review.',
      value.untrackedReadOmitted === true && 'Some untracked content could not be read. Run a new review when the file is available.'
    ].filter(Boolean).join(' ') || undefined,
    // These producers expose only redacted key/status/availability metadata.
    // A missing marker, including an older replay, is not proof of redaction.
    sensitiveReview: value.sensitiveValuesReturned === false ? value.sensitiveReview : undefined,
    sensitiveValuesReturned: value.sensitiveValuesReturned,
    errorCode: sensitiveUnavailable ? value.errorCode : undefined,
    error: sensitiveUnavailable
      ? typeof value.error === 'string' ? utf8Head(value.error, 512) : 'Sensitive review evidence is unavailable or incomplete.'
      : undefined
  });
}

export { compactForConnector, policySentence, serializeConnectorResult };

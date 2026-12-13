// Unselected platforms only. Removed from installed Linux Work Status packages.
import { validateRelativePath } from '../safety.js';
import { fallbackExecutionStatus, fallbackOperationReceipt } from '../mcp/fallbackExecutions.js';
import { statusAliases, operationScope, presentControlStatus } from './status.js';
import { sanitizeDisplayText } from '../taskObservability.js';
import { redactCommandSecrets } from '../commandDisplay.js';
import { nativeWorkSummaryAvailable, projectNativeWorkSummary } from '../nativeOrdinaryRead.js';

// Only the reconciled task's public summary inputs cross the helper pipe. No
// task record, command, output, opaque metadata, or principal goes on the wire.
const MAX_WORK_SUMMARY_BYTES = 64 * 1024;
const UNSUPPORTED_SNAPSHOT = Symbol('unsupported work summary snapshot');

function workSummaryBytes(session) {
  let budget = MAX_WORK_SUMMARY_BYTES;
  const unsupported = () => { throw UNSUPPORTED_SNAPSHOT; };
  const text = value => {
    if (value == null) return undefined;
    if (typeof value !== 'string' || value.length > budget || !value.isWellFormed()) return unsupported();
    budget -= Buffer.byteLength(value) + 1;
    if (budget < 0 || sanitizeDisplayText(value, MAX_WORK_SUMMARY_BYTES) !== value.trim()
      || redactCommandSecrets(value) !== value) return unsupported();
    return value;
  };
  const fields = (row, keys) => {
    if (!row || typeof row !== 'object' || Array.isArray(row)) return unsupported();
    return Object.fromEntries(keys.map(key => [key, text(row[key])]));
  };
  const list = (values, capture) => {
    if (values == null) return undefined;
    if (!Array.isArray(values) || values.length > 256) return unsupported();
    return values.map(capture);
  };
  const label = value => {
    const raw = text(value);
    if (raw?.trim()) {
      // Validation is lexical only. Do not resolve, open, or transfer a path.
      try { validateRelativePath(raw); } catch { return unsupported(); }
    }
    return raw;
  };
  const paths = values => list(values, value => label(value) ?? '');
  try {
    const dto = fields(session, ['objective', 'title', 'resultSummary', 'summary', 'validationStatus',
      'validation', 'contextSummary', 'currentStage', 'currentActivity', 'operation', 'lastTool', 'lastOutcome', 'status']);
    dto.changedFiles = paths(session.changedFiles);
    if (session.plan != null) {
      const { revision, steps } = session.plan;
      if (!Array.isArray(steps) || (revision != null && !Number.isSafeInteger(revision))) return null;
      dto.plan = { revision: revision ?? undefined, steps: list(steps, step => fields(step, ['id', 'title', 'status', 'detail'])) };
    }
    dto.events = list(session.events, item => ({
      ...fields(item, ['status', 'summary', 'message', 'category']),
      tool: text(item.tool?.name || item.tool),
      internalOperation: text(item.metadata?.internalOperation),
      workspaceRelativePath: label(item.target?.workspaceRelativePath),
      changedFiles: paths(item.metadata?.changedFiles)
    }));
    dto.workflowEvidence = list(session.workflowEvidence, item => ({
      ...fields(item, ['kind', 'outcome', 'sourceTool', 'commandId']), paths: paths(item.paths)
    }));
    const bytes = Buffer.from(JSON.stringify(dto));
    return bytes.length <= MAX_WORK_SUMMARY_BYTES ? bytes : null;
  } catch (error) {
    if (error === UNSUPPORTED_SNAPSHOT) return null;
    throw error;
  }
}

function admittedWorkSummaryBytes(config, args, context, session, owner) {
  const { work_id: id, workspace } = args;
  if (!id || !workspace || !nativeWorkSummaryAvailable(config, context)
    || (args.detail !== undefined && args.detail !== 'compact')
    // Response budgeting is handled by the existing envelope, never by the helper.
    || (args.maxResponseBytes !== undefined && (!Number.isInteger(args.maxResponseBytes)
      || args.maxResponseBytes < 2048 || args.maxResponseBytes > 524288))
    || Object.keys(args).some(key => !['work_id', 'workspace', 'detail', 'maxResponseBytes'].includes(key))
    || !Object.hasOwn(config.workspaces || {}, workspace)
    || !context.authorizedWorkspaces?.includes(workspace)) return null;
  const admission = context.requestTaskContext;
  if (!admission || admission.taskId !== id || context.taskId !== id) return null;
  const matches = record => record?.id === id && (record.taskId == null || record.taskId === id)
    && record.workspace === workspace && record.principalFingerprint === owner;
  // The second read is the existing reconciled snapshot. Never project a
  // replaced/missing record, even with a matching work_id on the request.
  if (!matches(admission.session) || !matches(session)) throw Error('Work summary unavailable.');
  return workSummaryBytes(session);
}

async function nativeWorkTask(bytes, config, context, continuity) {
  const task = await projectNativeWorkSummary(bytes, config, context);
  if (!Object.keys(continuity).length) return task;
  // Keep the existing JSON presentation order (continuity precedes status).
  const { status, ...rest } = task;
  return { ...rest, continuity, ...(status === undefined ? {} : { status }) };
}

export function observeStatusOperation(config, args, context) {
  const workspaceAliases = statusAliases(config, context);
  const backgroundReference = String(args.operationId || args.work_id || '').trim();
  const operationOptions = operationScope(config, args, context);
  const foundOperation = backgroundReference ? fallbackExecutionStatus(backgroundReference, operationOptions) : null;
  const detailedOperation = context.connector && foundOperation && !workspaceAliases.includes(foundOperation.workspace) ? null : foundOperation;
  return { detailedOperation, operationOptions };
}

export async function relaiStatus(config, args = {}, context = {}) {
  const { detailedOperation } = observeStatusOperation(config, args, context);
  const backgroundOperation = args.operationId && args.includeResult !== false ? { ...fallbackOperationReceipt(detailedOperation), ...detailedOperation } : fallbackOperationReceipt(detailedOperation);
  return presentControlStatus(config, args, context, detailedOperation ? backgroundOperation : null, null,
    (session,continuity,owner) => {
      const bytes = args.work_id ? admittedWorkSummaryBytes(config,args,context,session,owner) : null;
      return bytes ? nativeWorkTask(bytes,config,context,continuity) : null;
    });
}

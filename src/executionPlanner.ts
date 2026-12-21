import { executeEdit } from './bridge/editOwner.js';
import { prepareInstalledEditPatch } from './bridge/patch.js';
import type { installedEditPatchPhases } from './mcp/installedEditPatch.js';
import { beginStructuredPatchTransaction, prepareStructuredPatchEntry, completeStructuredPatchTransaction, recoverStructuredPatchTransaction } from './structuredPatchTransaction.js';
import * as fs from "node:fs";
import * as path from "node:path";

import { workspaceReplace, workspaceWrite, relaiApplyPatch, relaiVerify, relaiDiff, createStagedPayload, appendStagedPayload, readStagedPayload, readStagedContent, clearStagedPayload, resolveStagedWriteId, STAGED_WRITE_BYTE_THRESHOLD, STAGED_WRITE_LINE_THRESHOLD } from "./localRepoBridge.js";
import { makeOperationId, appendOperation } from "./journal.js";
import { resolveSafePath } from "./safety.js";
import { runEnvOperation } from "./envOperations.js";
import { MAX_BATCH_EDITS, MAX_BATCH_REPLACEMENTS, MAX_BATCH_INPUT_BYTES, MAX_BATCH_SNAPSHOT_BYTES, BATCH_RESULT_COMPACT_THRESHOLD } from "./editLimits.js";
import { appendEditBudget, projectBatchEditShape } from './bridge/exactReplaceProjection.js';
import { classifyWorkflowRisk } from "./workflow/risk.js";
import { repositoryIntelligence } from './repository/intelligence/service.js';
import { resolveSymbolEdit } from './semanticEdit.js';
import { discoverRepositoryTopology, packageForPath } from "./workflow/topology.js";
import { importNativeArtifact } from './artifactIntake.js';
import { readGitStatusMap, changedStatusFiles } from './bridge/exec.js';
import { readTaskIntegrity, taskCommitOwnership, taskOwnedChangedFiles } from './taskIntegrity.ts';

type PlannerRecord = Record<string, any>;
type PlannerConfig = PlannerRecord;
type PlannerArgs = PlannerRecord;
type PlannerResult = PlannerRecord;
type PlannerEdit = PlannerRecord & { path: string };
type InstalledPatch = ReturnType<typeof prepareInstalledEditPatch>;
type WorktreeAdmission = () => void;
type NativePatchPhases = ReturnType<typeof installedEditPatchPhases>;

interface PlannerWorkspace extends PlannerRecord {
  alias: string;
  path: string;
}

interface PlannerContext extends PlannerRecord {
  signal?: AbortSignal;
}

interface ApplyEditOptions {
  suppressJournal?: boolean;
  work_id?: string;
}

interface BatchFailureOptions {
  phase: string;
  unchanged: boolean;
}

interface EditSnapshot extends PlannerRecord {
  path: string;
  absolutePath: string;
  exists: boolean;
  content: Buffer | null;
  mode: number | null;
}

const STAGED_CHUNK_BYTES = 12000;

async function runStagedWrite(workspace: PlannerWorkspace, config: PlannerConfig, path: string, content: string, dryRun: boolean, suppressJournal = false, expectedSha256 = '', work_id?: string): Promise<PlannerResult> {
  const chunks: string[] = [];
  let offset = 0;
  while (offset < content.length) {
    let end = Math.min(offset + STAGED_CHUNK_BYTES, content.length);
    // Each chunk is encoded separately. Keep a surrogate pair in one chunk.
    if (end < content.length && /[\uD800-\uDBFF]/.test(content.charAt(end - 1)) && /[\uDC00-\uDFFF]/.test(content.charAt(end))) end -= 1;
    chunks.push(content.slice(offset, end));
    offset = end;
  }
  const startResult = workspaceWrite(workspace, config, { stage: 'start', path, work_id, content: chunks[0], dryRun, suppressJournal, expectedSha256 });
  const { writeId } = startResult;
  for (let i = 1; i < chunks.length; i++) {
    workspaceWrite(workspace, config, { stage: 'append', writeId, work_id, content: chunks[i], suppressJournal });
  }
  return workspaceWrite(workspace, config, { stage: 'commit', writeId, work_id, dryRun, suppressJournal });
}

// Apply one logical edit: exact replacement when oldText is given, otherwise a
// full-file write (large content auto-routes to the staged chunked write).
async function applyOneEdit(workspace: PlannerWorkspace, config: PlannerConfig, edit: PlannerEdit, recipe:string, dryRun: boolean, options: ApplyEditOptions = {}): Promise<PlannerResult> {
  const path = edit.path;
  const hasOldText = typeof edit.oldText === 'string' && edit.oldText.length > 0;
  const hasReplacements = Array.isArray(edit.replacements) && edit.replacements.length > 0;
  const hasReplacement = hasOldText || hasReplacements;
  const hasContent = typeof edit.content === 'string';

  if (hasOldText && hasReplacements) {
    throw new TypeError(`edit for ${path}: provide oldText+newText OR replacements:[...], not both`);
  }
  if (hasReplacement && hasContent) {
    throw new TypeError(`edit for ${path}: provide exact replacement input OR content, not both`);
  }
  if (!hasReplacement && !hasContent) {
    throw new TypeError(`edit for ${path}: must provide oldText+newText, replacements:[...], or content`);
  }

  if (recipe === 'replace') {
    if (!hasReplacement) throw new Error('Invalid exact edit recipe.');
    if (hasOldText && typeof edit.newText !== 'string') {
      throw new TypeError(`edit for ${path}: newText is required (and must be a string) alongside oldText`);
    }
    const result = workspaceReplace(workspace, config, {
      path,
      work_id: options.work_id,
      oldText: edit.oldText,
      newText: edit.newText,
      occurrence: edit.occurrence,
      replacements: edit.replacements,
      expectedSha256: edit.expectedSha256,
      dryRun,
      suppressJournal: options.suppressJournal === true
    });
    return { ...result, path, plannerPath: 'replace' };
  }

  if (!hasContent || !['write','write:staged'].includes(recipe)) throw new Error('Invalid content edit recipe.');
  if (recipe === 'write:staged') {
    if (dryRun) {
      const result = workspaceWrite(workspace, config, { path, content: edit.content, expectedSha256: edit.expectedSha256, dryRun: true, suppressJournal: true });
      return { ...result, path, plannerPath: 'write:staged' };
    }
    const result = await runStagedWrite(workspace, config, path, edit.content, false, options.suppressJournal === true, edit.expectedSha256, options.work_id);
    return { ...result, path, plannerPath: 'write:staged' };
  }
  const result = workspaceWrite(workspace, config, { path, work_id: options.work_id, content: edit.content, expectedSha256: edit.expectedSha256, dryRun, suppressJournal: options.suppressJournal === true });
  return { ...result, path, plannerPath: 'write' };
}

function validateBatchEdits(workspace: PlannerWorkspace, edits: PlannerEdit[]): PlannerRecord {
  const shape = projectBatchEditShape(Array.isArray(edits) ? edits.length : 0,
    MAX_BATCH_EDITS, BATCH_RESULT_COMPACT_THRESHOLD);
  if (shape === 'empty') {
    throw new TypeError('relai_edit edits must contain at least one structured edit.');
  }
  if (shape === 'too-many') {
    throw new Error(`relai_edit accepts at most ${MAX_BATCH_EDITS} structured batch edits. Keep a larger repository-wide change together as one updateText patch when it fits the request limit; otherwise split it at a coherent file or feature boundary.`);
  }

  let serialized;
  try {
    serialized = JSON.stringify(edits);
  } catch (error) {
    throw new TypeError(
      `relai_edit could not serialize the structured batch: ${error instanceof Error ? error.message : String(error)}`,
      { cause: error }
    );
  }
  const input = appendEditBudget(0, Buffer.byteLength(serialized, 'utf8'), MAX_BATCH_INPUT_BYTES);
  const inputBytes = input.total;
  if (input.exceeded) {
    throw new Error(`relai_edit structured batch input is ${inputBytes} bytes; max is ${MAX_BATCH_INPUT_BYTES}. Keep a repository-wide change together as updateText when it fits the request limit; otherwise split it at a coherent file or feature boundary.`);
  }

  let replacementCount = 0;
  for (const edit of edits) {
    const observed = Array.isArray(edit?.replacements) ? edit.replacements.length
      : Number(Boolean(edit && (Object.hasOwn(edit, 'oldText') || Object.hasOwn(edit, 'newText'))));
    const next = appendEditBudget(replacementCount, observed, MAX_BATCH_REPLACEMENTS);
    replacementCount = next.total;
    if (next.exceeded) {
      throw new Error(`relai_edit structured batches accept at most ${MAX_BATCH_REPLACEMENTS} total replacement operations.`);
    }
  }

  const snapshotBytes = estimateBatchSnapshotBytes(workspace, edits);
  return { inputBytes, replacementCount, snapshotBytes, compactResults:shape === 'compact' };
}

function estimateBatchSnapshotBytes(workspace: PlannerWorkspace, edits: PlannerEdit[]): number {
  const seen = new Set();
  let bytes = 0;
  for (const edit of edits) {
    if (!edit || typeof edit !== 'object' || !edit.path) continue;
    let safe;
    try {
      safe = resolveSafePath(workspace.path, edit.path);
    } catch {
      continue;
    }
    if (seen.has(safe.relativePath)) continue;
    seen.add(safe.relativePath);
    let stat;
    try {
      stat = fs.statSync(safe.absolutePath);
    } catch {
      continue;
    }
    if (!stat.isFile()) continue;
    const next = appendEditBudget(bytes, stat.size, MAX_BATCH_SNAPSHOT_BYTES);
    bytes = next.total;
    if (next.exceeded) {
      throw new Error(`relai_edit rollback snapshots would require ${bytes} bytes; max is ${MAX_BATCH_SNAPSHOT_BYTES}. Split the batch or use updateText.`);
    }
  }
  return bytes;
}

async function preflightBatchEdits(workspace: PlannerWorkspace, config: PlannerConfig, edits: PlannerEdit[], recipes:string[], dryRun: boolean): Promise<PlannerRecord> {
  const results: PlannerResult[] = [];
  let allOk = true;

  for (const edit of edits) {
    if (!edit || typeof edit !== 'object' || !edit.path) {
      results.push({ ok: false, error: 'each edit requires a path', preflight: true });
      allOk = false;
      continue;
    }
    try {
      const result = await applyOneEdit(workspace, config, edit, recipes[results.length]!, true, { suppressJournal: true });
      results.push({ ...result, preflight: true });
      if (result.ok === false) allOk = false;
    } catch (error) {
      results.push({ ok: false, path: edit.path, error: error instanceof Error ? error.message : String(error), preflight: true });
      allOk = false;
    }
  }

  return { ok: allOk, results, dryRun };
}

function postActionRecommendation(workspace: PlannerWorkspace, changedFiles: readonly unknown[] = []): PlannerRecord {
  const files = [...new Set((changedFiles || []).map(value => String(value || '').trim().replaceAll('\\', '/')).filter(Boolean))];
  if (!files.length) return { runChecks: false, returnDiff: false, reason: 'No changed files were reported.' };
  let packageIds: unknown[] = [];
  try {
    const topology = discoverRepositoryTopology(workspace.path);
    packageIds = [...new Set(files.map(file => packageForPath(topology, file)?.id).filter(Boolean))];
  } catch {}
  const { boundary, risk } = classifyWorkflowRisk({ changedFiles: files, packageIds });
  const runChecks = risk.level !== 'low';
  return {
    runChecks,
    returnDiff: true,
    reason: runChecks
      ? `${boundary.level} boundary with ${risk.level} risk; validate at a meaningful implementation boundary.`
      : `${boundary.level} boundary with ${risk.level} risk; review the diff without routine validation unless repository policy requires it.`
  };
}
// Optional post-actions: validate and/or return a diff in the SAME call, so a
// change-verify-review loop costs one approval instead of three. When both are
// requested, validation always finishes before diff capture so the returned diff
// describes the final workspace even if a check creates or rewrites files.
async function runPostActions(workspace: PlannerWorkspace, config: PlannerConfig, args: PlannerArgs, changedFiles: readonly unknown[] = [], context: PlannerContext, editResult: PlannerRecord = {}): Promise<PlannerRecord> {
  const { signal } = context;
  const post: PlannerRecord = {};
  const wantsChecks = args.runChecks === true && !args.dryRun;
  const wantsDiff = args.returnDiff === true && !args.dryRun;
  const currentEditPaths = [...new Set((changedFiles || []).map(value => String(value || '').trim()).filter(Boolean))];
  const possibleEditPaths = Array.isArray(editResult.possibleChangedFiles) ? editResult.possibleChangedFiles : [];
  const taskId = String(args.work_id || '').trim();
  let ownedPaths: string[] = [];
  let mixedOwnershipPaths: string[] = [];
  let ownershipUncertain = false;
  if (wantsDiff && taskId) {
    try {
      const integrity = readTaskIntegrity(config, taskId, workspace.alias);
      if (!integrity) throw new Error('Task ownership evidence is missing.');
      ownedPaths = taskOwnedChangedFiles(config, taskId, workspace.alias);
      const conflicts = taskCommitOwnership(config, taskId, workspace.alias).conflictingFiles;
      mixedOwnershipPaths = [...new Set([...conflicts, ...(integrity.baseline?.changedFiles || [])])];
    } catch {
      ownershipUncertain = true;
    }
  }
  let generatedPaths: string[] = [];
  let validationMutationUnknown = false;
  let validationObservation: PlannerRecord | null = null;
  const validationArgs = {
    level: args.level,
    complete: false,
    ...(args.work_id ? { work_id: args.work_id } : {}),

    ...(Array.isArray(changedFiles) && changedFiles.length ? { changedFiles } : {})
  };
  const runChecks = async (extra: PlannerRecord = {}): Promise<PlannerResult> => {
    try {
      return await relaiVerify(workspace, config, { ...validationArgs, ...extra }, {
        // Keep this post-action inside Edit's existing lease; never adopt a
        // principal, alias list or task id supplied by the payload.
        signal, principal:context.principal, authorizedWorkspaces:context.authorizedWorkspaces,
        taskId:context.taskId, deadlineAtMs:context.deadlineAtMs, isolatedExecution:context.isolatedExecution
      });
    } catch (error) {
      if (signal?.aborted) {
        return {
          ok: false,
          cancelled: true,
          validationStatus: 'cancelled',
          executedUnits: 0,
          error: error instanceof Error ? error.message : String(error)
        };
      }
      return { ok: false, error: error instanceof Error ? error.message : String(error) };
    }
  };
  const runDiff = async (): Promise<PlannerResult> => {
    const paths = [...new Set([...currentEditPaths, ...possibleEditPaths, ...ownedPaths, ...generatedPaths])];
    try {
      if (ownershipUncertain) {
        return { ok: false, reviewScope: 'task', scopeUncertain: true,
          error: 'Task ownership evidence is unavailable. Review was not widened to unrelated workspace files.' };
      }
      const review = await relaiDiff(workspace, config, { maxBytes: args.maxBytes,
        _taskOwnedPaths: paths, _operationScoped: !taskId,
        _mixedOwnershipPaths: mixedOwnershipPaths.filter(file => paths.includes(file)),
        _scopeUncertain: validationMutationUnknown || editResult.mutationEffect === 'unknown',
        ...(validationObservation ? { _validationObservation: validationObservation } : {})
      }, { signal });
      return review;
    } catch (error) {
      return { ok: false, error: error instanceof Error ? error.message : String(error) };
    }
  };

  if (wantsChecks && wantsDiff) {
    let before: PlannerRecord | null = null;
    try { before = await readGitStatusMap(workspace, config, signal); }
    catch { validationMutationUnknown = true; }
    post.checks = await runChecks();
    let after: PlannerRecord | null = null;
    try { after = await readGitStatusMap(workspace, config); }
    catch { validationMutationUnknown = true; }
    if (before?.state === 'ok' && after?.state === 'ok' && before.snapshot && after.snapshot) {
      const changed = changedStatusFiles(before.snapshot, after.snapshot);
      generatedPaths = changed.files;
      validationMutationUnknown ||= changed.truncated;
    } else validationMutationUnknown = true;
    validationMutationUnknown ||= post.checks?.cancelled === true || post.checks?.timedOut === true
      || post.checks?.results?.some((result: PlannerRecord) => result.terminationConfirmed === false) === true;
    validationObservation = { before: before?.state || 'unavailable', after: after?.state || 'unavailable',
      generatedFiles: generatedPaths, complete: !validationMutationUnknown };
    post.diff = await runDiff();
    post.execution = {
      mode: 'serial',
      maxConcurrentSteps: 1,
      stepCount: 2,
      reason: 'Diff capture waits for validation so it always reflects validation side effects and the final workspace state.'
    };
    return post;
  }

  if (wantsChecks) post.checks = await runChecks();
  if (wantsDiff) post.diff = await runDiff();
  return post;
}


function attachPost(result: PlannerResult, post: PlannerRecord): PlannerResult {
  if (post.checks) {
    result.checks = post.checks;
    result.validationStatus = post.checks.validationStatus
      || (post.checks.cancelled ? 'cancelled' : post.checks.ok === true ? 'passed' : 'failed');
  }
  if (post.diff) result.diff = post.diff;
  if (post.execution) result.execution = post.execution;
  // A failed post-check makes the whole call not-ok so callers do not treat a
  // broken build as a clean edit.
  if (post.checks?.ok === false) {
    result.ok = false;
    result.error ||= post.checks.error || `Post-edit validation ${result.validationStatus}${post.checks.failedCheck ? `: ${post.checks.failedCheck}` : '.'}`;
    result.next ||= post.checks.nextAction || 'Review the recorded edit effects and validation diagnostics before retrying.';
  }
  return result;
}

// ---- Staged edit payloads ----------------------------------------------------
// Stream either a large patch (updateText) or a full-file replacement (content)
// through the same bounded payload store without exposing separate write tools.

async function handleStagedEdit(workspace: PlannerWorkspace, config: PlannerConfig, args: PlannerArgs, context: PlannerContext,
  stage:string, patchPayload:boolean, preparedId?:string, installedPatch?:InstalledPatch,
  authorizeWorktree?:WorktreeAdmission, nativePatch?:NativePatchPhases): Promise<PlannerResult> {
  const hasPatchChunk = typeof args.updateText === 'string';
  const hasContentChunk = typeof args.content === 'string';
  if (args.dryRun && ['start', 'append', 'abort'].includes(stage)) {
    throw new Error('Staged payload start, append, and abort do not support dryRun. No payload was changed.');
  }

  if (stage === 'start') {
    if (hasPatchChunk === hasContentChunk) {
      throw new Error("relai_edit stage='start' requires exactly one of updateText or content.");
    }
    if (!patchPayload) {
      const result = workspaceWrite(workspace, config, args);
      return { ...result, plannerPath: 'write:staged', plannerReason: 'content chunk provided — starting a staged full-file write' };
    }
    const writeId = makeOperationId();
    createStagedPayload(config, workspace, writeId, {
      id: writeId, kind: 'patch', workspace: workspace.alias, root: workspace.path, workId: String(args.work_id || ''),
      bytes: Buffer.byteLength(args.updateText, 'utf8'), chunkCount: 1, createdAt: new Date().toISOString()
    }, args.updateText);
    return { ok: true, workspace: workspace.alias, operation: 'stagedPatch:start', writeId, chunks: 1,
      next: "Call relai_edit { work_id, stage:'append', writeId, updateText } for more chunks, then { work_id, stage:'commit', writeId }." };
  }

  if (stage === 'append') {
    if (hasPatchChunk === hasContentChunk) {
      throw new Error("relai_edit stage='append' requires exactly one of updateText or content.");
    }
    const writeId = resolveStagedWriteId(config, workspace, args.writeId, args.path, args.work_id);
    const payload = readStagedPayload(config, workspace, writeId, args.work_id);
    if (writeId !== preparedId || patchPayload !== (payload.kind === 'patch')) throw new Error('Staged payload changed.');
    if (!patchPayload) {
      if (payload.kind === 'patch') throw new Error('Staged payload is a patch, not a full-file write. Append updateText instead.');
      const result = workspaceWrite(workspace, config, { ...args, writeId });
      return { ...result, plannerPath: 'write:staged', plannerReason: 'content chunk provided — appending to a staged full-file write' };
    }
    if (payload.kind !== 'patch') throw new Error('Staged payload is a full-file write, not a patch. Append content instead.');
    const appended = appendStagedPayload(config, workspace, writeId, args.updateText, args.work_id);
    return { ok: true, workspace: workspace.alias, operation: 'stagedPatch:append', writeId, chunks: appended.chunkCount };
  }

  if (stage === 'commit' || stage === 'abort') {
    const writeId = resolveStagedWriteId(config, workspace, args.writeId, args.path, args.work_id);
    const payload = readStagedPayload(config, workspace, writeId, args.work_id);
    if (writeId !== preparedId || patchPayload !== (payload.kind === 'patch')) throw new Error('Staged payload changed.');
    if (!patchPayload) {
      const result = workspaceWrite(workspace, config, { ...args, writeId });
      const out = { ...result, plannerPath: 'write:staged', plannerReason: `staged full-file write ${stage}` };
      return out;
    }
    if (stage === 'abort') {
      const existed = clearStagedPayload(config, workspace, writeId, args.work_id);
      return { ok: true, workspace: workspace.alias, operation: 'stagedPatch:abort', writeId, cleared: existed };
    }
    const patch = readStagedContent(config, workspace, writeId, args.work_id);
    if (Buffer.byteLength(patch, 'utf8') !== payload.bytes) {
      throw new Error(`Staged patch payload size mismatch for writeId ${writeId}. Abort it and start again.`);
    }
    const result = await relaiApplyPatch(workspace, config, { ...args, patch, returnDiff: false },
      { signal:context.signal }, installedPatch, authorizeWorktree, nativePatch);
    const out = { ...result, operation: 'stagedPatch:commit', writeId, plannerPath: 'apply-update:staged' };
    if (!args.dryRun) {
      try { clearStagedPayload(config, workspace, writeId, args.work_id); }
      catch (error) {
        throw Object.assign(error instanceof Error ? error : new Error(String(error)), { handlerResult: { ...out, ok: false, error: 'Patch processing returned, but the staged payload could not be retired. Reconcile the recorded effects before retrying.' } });
      }
    }
    return out;
  }

  throw new Error("relai_edit stage must be one of: start, append, commit, abort.");
}

async function applyBatch(workspace: PlannerWorkspace, config: PlannerConfig, args: PlannerArgs, context: PlannerContext, recipes:string[]): Promise<PlannerResult> {
  const { signal } = context;
  const metrics = validateBatchEdits(workspace, args.edits);
  const { compactResults } = metrics;
  const preflight = await preflightBatchEdits(workspace, config, args.edits, recipes, Boolean(args.dryRun));
  if (!preflight.ok || args.dryRun) {
    const failure = preflight.ok ? null : batchFailureDetails(preflight.results, {
      phase: 'preflight',
      unchanged: true
    });
    const out: PlannerResult = {
      ok: preflight.ok,
      workspace: workspace.alias,
      plannerPath: 'batch',
      plannerReason: preflightPlannerReason(preflight),
      editCount: preflight.results.length,
      appliedCount: 0,
      changedFiles: [],
      mutationEffect: 'none',
      preflightAtomic: true,
      rollbackAtomic: true,
      batchInputBytes: metrics.inputBytes,
      replacementCount: metrics.replacementCount,
      snapshotBytes: metrics.snapshotBytes,
      ...(compactResults ? { resultDetailsCompacted: true } : {}),
      ...(failure || {}),
      results: formatBatchResults(preflight.results, compactResults)
    };
    return out;
  }

  const snapshotCapture = captureEditSnapshots(workspace, args.edits);
  const snapshots = snapshotCapture.snapshots;
  const results: PlannerResult[] = [];
  let allOk = true;
  let rollback: PlannerRecord | null = null;
  let transaction: PlannerRecord | null = null;
  beginStructuredPatchTransaction(config, workspace, snapshots, snapshots.map(snapshot => ({
    path: snapshot.path, exists: snapshot.exists, content: snapshot.content
  })));
  try {
    for (const edit of args.edits) {
      signal?.throwIfAborted?.();
      const preview = await applyOneEdit(workspace, config, edit, recipes[results.length]!, true, { suppressJournal: true });
      signal?.throwIfAborted?.();
      if (preview.ok === false) throw new Error(preview.error || 'Edit preflight failed.');
      prepareStructuredPatchEntry(config, workspace, edit.path, preview.newSha256 || preview.result?.newSha256);
      const r = await applyOneEdit(workspace, config, edit, recipes[results.length]!, false, { suppressJournal: true, work_id: args.work_id });
      results.push(r);
      if (r.ok === false) throw new Error(r.error || 'Edit application failed.');
    }
    signal?.throwIfAborted?.();
    transaction = completeStructuredPatchTransaction(config, workspace);
  } catch (error) {
    results.push({ ok: false, path: args.edits[Math.min(results.length, args.edits.length - 1)]?.path, error: error instanceof Error ? error.message : String(error) });
    allOk = false;
    try {
      const recovered = recoverStructuredPatchTransaction(config, workspace);
      rollback = { ok: !recovered.committed, ...recovered };
    } catch (recoveryError) {
      rollback = { ok: false, recoveryPending: true, error: recoveryError instanceof Error ? recoveryError.message : String(recoveryError) };
    }
  }
  const changedFiles = allOk
    ? [...new Set(results.flatMap(item => Array.isArray(item.changedFiles) ? item.changedFiles : []))]
    : [];
  const mutationEffect = allOk ? (changedFiles.length ? 'applied' : 'none') : rollback?.ok === true ? 'none' : 'unknown';
  const possibleChangedFiles = mutationEffect === 'unknown' ? snapshots.map(snapshot => snapshot.path) : [];
  try { appendOperation(config, workspace, {
    id: makeOperationId(),
    type: 'batch_edit',
    ok: allOk,
    paths: changedFiles,
    results: results.map(item => ({ path: item.path, ok: item.ok !== false, changedFiles: item.changedFiles || [] })),
    ...(rollback ? { rollback } : {})
  }); } catch (error) {
    throw Object.assign(error instanceof Error ? error : new Error(String(error)), { handlerResult: { ok: false, workspace: workspace.alias, mutationEffect, changedFiles, ...(possibleChangedFiles.length ? { possibleChangedFiles } : {}), error: 'Batch effects settled, but the journal could not be saved.' } });
  }
  const out: PlannerResult = {
    ok: allOk,
    workspace: workspace.alias,
    plannerPath: 'batch',
    plannerReason: `preflight passed; applied ${results.filter((item) => item.ok !== false).length} edit(s)`,
    editCount: args.edits.length,
    appliedCount: allOk || mutationEffect === 'unknown' ? results.filter((item) => item.ok !== false).length : 0,
    preflightAtomic: true,
    rollbackAtomic: rollback ? rollback.ok : true,
    batchInputBytes: metrics.inputBytes,
    replacementCount: metrics.replacementCount,
    snapshotBytes: snapshotCapture.bytes,
    changedFiles,
    mutationEffect,
    ...(possibleChangedFiles.length ? { possibleChangedFiles } : {}),
    ...(transaction ? { transaction } : {}),
    ...(compactResults ? { resultDetailsCompacted: true } : {}),
    ...(rollback ? { rollback } : {}),
    ...(!allOk ? batchFailureDetails(results, {
      phase: 'application',
      unchanged: rollback?.ok === true
    }) : {}),
    preflight: formatBatchResults(preflight.results, compactResults),
    results: formatBatchResults(results, compactResults)
  };
  return out;
}

function batchFailureDetails(results: PlannerResult[], { phase, unchanged }: BatchFailureOptions): PlannerRecord {
  const failed = results.find(item => item?.ok === false) || {};
  const failedPath = String(failed.path || '').trim();
  const reason = String(failed.error || failed.message || 'one or more edits were rejected').trim();
  const location = failedPath ? ` for ${failedPath}` : '';
  const mutationState = unchanged
    ? 'No files were changed by this atomic batch.'
    : 'Rollback was incomplete; inspect the rollback details before retrying.';
  return {
    error: `Atomic batch ${phase} failed${location}: ${reason} ${mutationState} The Rel.AI connector remains available.`,
    next: failedPath
      ? `Re-read ${failedPath}, rebuild the failed edit from its current contents, and retry. Do not treat this edit failure as a connector disconnect.`
      : 'Correct the failed edit input and retry. Do not treat this edit failure as a connector disconnect.'
  };
}

function captureEditSnapshots(workspace: PlannerWorkspace, edits: PlannerEdit[]): { snapshots: EditSnapshot[]; bytes: number } {
  const snapshots = new Map<string, EditSnapshot>();
  let bytes = 0;
  for (const edit of edits) {
    const safe = resolveSafePath(workspace.path, edit.path);
    if (snapshots.has(safe.relativePath)) continue;
    const exists = fs.existsSync(safe.absolutePath);
    const stat = exists ? fs.statSync(safe.absolutePath) : null;
    if (stat?.isFile() && bytes + stat.size > MAX_BATCH_SNAPSHOT_BYTES) {
      throw new Error(`relai_edit rollback snapshots would exceed ${MAX_BATCH_SNAPSHOT_BYTES} bytes. Split the batch or use updateText.`);
    }
    const content = exists ? fs.readFileSync(safe.absolutePath) : null;
    bytes += content?.length || 0;
    if (bytes > MAX_BATCH_SNAPSHOT_BYTES) {
      throw new Error(`relai_edit rollback snapshots exceeded ${MAX_BATCH_SNAPSHOT_BYTES} bytes while files were changing. Retry with a smaller batch.`);
    }
    snapshots.set(safe.relativePath, {
      path: safe.relativePath,
      absolutePath: safe.absolutePath,
      exists,
      content,
      mode: stat?.mode ?? null
    });
  }
  return { snapshots: [...snapshots.values()], bytes };
}

function formatBatchResults(results: PlannerResult[], compact: boolean): PlannerResult[] {
  if (!compact) return results;
  return results.map((item) => {
    const summary = {
      ok: item?.ok !== false,
      path: item?.path,
      operation: item?.operation,
      plannerPath: item?.plannerPath,
      changed: item?.changed,
      changedFiles: item?.changedFiles,
      error: item?.error,
      preflight: item?.preflight === true ? true : undefined
    };
    return Object.fromEntries(Object.entries(summary).filter(([, value]) => value !== undefined));
  });
}

function preflightPlannerReason(preflight: PlannerRecord): string {
  if (preflight.ok) return `preflight passed for ${preflight.results.length} edit(s); dryRun requested so 0 edits were applied`;
  return `preflight failed; applied 0 of ${preflight.results.length} edit(s)`;
}

function singlePlannerReason(hasReplacement: boolean, plannerPath: unknown): string {
  if (hasReplacement) return 'exact replacement input provided without content — routing to deterministic text replacement';
  if (plannerPath === 'write:staged') return 'content provided — routing to staged chunked write';
  return 'content provided — routing to direct full-file write';
}

async function _handleUpdateTextEdit(workspace: PlannerWorkspace, config: PlannerConfig, args: PlannerArgs, context: PlannerContext,
  installedPatch?:InstalledPatch, authorizeWorktree?:WorktreeAdmission, nativePatch?:NativePatchPhases): Promise<PlannerResult> {
  const result = await relaiApplyPatch(workspace, config, { ...args, patch: args.updateText, returnDiff: false },
    { signal:context.signal }, installedPatch, authorizeWorktree, nativePatch);
  const out = { ...result, plannerPath: 'apply-update', plannerReason: 'updateText provided — routing to patch-shaped apply-update' };
  return out;
}

async function _handleSymbolEdit(workspace: PlannerWorkspace, config: PlannerConfig, args: PlannerArgs): Promise<PlannerResult> {
  const semantic = await resolveSymbolEdit(workspace, config, args.symbolEdit, { expectedSha256: args.expectedSha256 });
  const result = workspaceReplace(workspace, config, {
    path: semantic.path,
    work_id: args.work_id,
    oldText: semantic.oldText,
    newText: semantic.newText,
    occurrence: semantic.occurrence,
    expectedSha256: semantic.sourceSha256,
    dryRun: args.dryRun
  });
  const out = {
    ...result,
    path: semantic.path,
    plannerPath: 'symbol',
    plannerReason: `${semantic.target.action} resolved structurally to ${semantic.target.qualifiedName || semantic.target.name} in ${semantic.path}`,
    semanticTarget: semantic.target
  };
  return out;
}

async function _handleSingleEdit(workspace: PlannerWorkspace, config: PlannerConfig, args: PlannerArgs, recipe:string): Promise<PlannerResult> {
  const hasOldText = typeof args.oldText === 'string' && args.oldText.length > 0;
  const hasReplacements = Array.isArray(args.replacements) && args.replacements.length > 0;
  const hasReplacement = hasOldText || hasReplacements;
  const hasContent = typeof args.content === 'string';
  if (hasOldText && hasReplacements) {
    throw new Error('relai_edit: ambiguous — provide oldText+newText OR replacements:[...], not both');
  }
  if (hasReplacement && hasContent) {
    throw new Error('relai_edit: ambiguous — provide exact replacement input OR content for full-file write, not both');
  }
  if (!hasReplacement && !hasContent) {
    throw new Error('relai_edit: must provide one of: (1) oldText+newText or replacements:[...] for exact replacement, (2) content for full-file write, (3) updateText for patch-shaped update, (4) edits:[...] for a batch');
  }
  const single = await applyOneEdit(workspace, config, {
    path: args.path,
    oldText: args.oldText,
    newText: args.newText,
    occurrence: args.occurrence,
    replacements: args.replacements,
    content: args.content,
    expectedSha256: args.expectedSha256
  }, recipe, args.dryRun, { work_id: args.work_id });
  single.plannerReason = singlePlannerReason(hasReplacement, single.plannerPath);
  return single;
}

function decorateRename(result:PlannerResult, proposal:PlannerRecord):PlannerResult {
    return {
      ...result,
      plannerPath: 'semantic:rename',
      plannerReason: `${proposal.provider} produced a semantic WorkspaceEdit; Rel.AI validated and applied it through the atomic batch editor`,
      semantic: {
        operation: proposal.operation,
        provider: proposal.provider,
        authority: proposal.authority,
        path: proposal.path,
        line: proposal.line,
        column: proposal.column,
        newName: proposal.newName,
        fileCount: proposal.edits.length
      }
    };
}

// All payload bytes and recovery handles stay in the existing workspace
// authority. The registered owner receives facts, not their values. This API
// executes one fully specified recipe and cannot pick a different public form.
const EDIT_FIELDS = ['envAction','stage','semantic','symbolEdit','edits','updateText','content',
  'file','writeId','oldText','newText','replacements','occurrence'];

function entryFacts(entry: PlannerArgs | undefined) {
  const text = typeof entry?.content === 'string';
  const replacements = Array.isArray(entry?.replacements) ? entry.replacements.length : null;
  return {
    bytes: text ? Buffer.byteLength(entry!.content, 'utf8') : null,
    lines: text ? entry!.content.split(/\r?\n/).length : 0,
    old: typeof entry?.oldText === 'string' && entry.oldText.length > 0,
    scalar: Boolean(entry && (Object.hasOwn(entry,'oldText') || Object.hasOwn(entry,'newText'))),
    replacements
  };
}

async function planEdit(workspace: PlannerWorkspace, config: PlannerConfig, args: PlannerArgs, context: PlannerContext = {}): Promise<PlannerResult> {
  let form = '', phase = '', consumed = false, proposal: PlannerRecord | undefined, payload: PlannerRecord | undefined;
  let result: PlannerResult | undefined;
  let installed = false, installedPatch: InstalledPatch | undefined;
  let rows: ReturnType<typeof entryFacts>[] = [];
  const stage = typeof args.stage === 'string' ? args.stage.trim().toLowerCase() : '';
  const fields = EDIT_FIELDS.filter(field => Object.hasOwn(args,field));
  const facts = {
    fields, stage:stage ? (['start','append','commit','abort'].includes(stage) ? stage : 'invalid') : null,
    env:typeof args.envAction === 'string' && Boolean(args.envAction.trim()),
    rename:args.semantic?.action === 'rename' && !Array.isArray(args.semantic),
    symbol:Boolean(args.symbolEdit && typeof args.symbolEdit === 'object' && !Array.isArray(args.symbolEdit)),
    path:Boolean(String(args.path || '').trim()), old:typeof args.oldText === 'string' && Boolean(args.oldText.length),
    dryRun:Boolean(args.dryRun),runChecks:args.runChecks === true,returnDiff:args.returnDiff === true
  };
  function requirePlan(value: unknown): asserts value {
    if (!value) throw Object.assign(new Error('Edit owner unavailable.'), {code:'EDIT_OWNER_UNAVAILABLE',retryable:false});
  }
  async function prepare(mode:string, step:string | null, selectedInstalled = false) {
    requirePlan(!form && mode && step === facts.stage);
    installed = selectedInstalled === true;
    form = mode;
    phase = step || '';
    if (form === 'semantic') {
      requirePlan(facts.rename);
      proposal = await repositoryIntelligence.semanticRename(workspace, args.semantic, { signal: context.signal });
    }
    if (form === 'stage' && phase !== 'start') {
      const id = resolveStagedWriteId(config, workspace, args.writeId, args.path, args.work_id);
      const metadata = readStagedPayload(config, workspace, id, args.work_id);
      payload = {id, patch:metadata.kind === 'patch'};
      if (installed && phase === 'commit' && payload.patch) {
        const raw = readStagedContent(config, workspace, id, args.work_id);
        if (Buffer.byteLength(raw,'utf8') !== metadata.bytes)
          throw new Error(`Staged patch payload size mismatch for writeId ${id}. Abort it and start again.`);
        installedPatch = prepareInstalledEditPatch(workspace,config,args,raw);
      }
    } else if (installed && form === 'patch') {
      if (typeof args.updateText !== 'string' || !args.updateText.length) {
        throw new Error('relai_edit: must provide one of: (1) oldText+newText or replacements:[...] for exact replacement, (2) content for full-file write, (3) updateText for patch-shaped update, (4) edits:[...] for a batch');
      }
      installedPatch = prepareInstalledEditPatch(workspace,config,args,args.updateText);
    }
    const entries = proposal?.edits ?? args.edits;
    let inputBytes = 0;
    if (form === 'semantic' || form === 'batch') {
      if (Array.isArray(entries)) {
        if (entries.length > MAX_BATCH_EDITS) throw new Error('relai_edit accepts at most ' + MAX_BATCH_EDITS + ' structured batch edits. Keep a larger repository-wide change together as one updateText patch when it fits the request limit; otherwise split it at a coherent file or feature boundary.');
        inputBytes = Buffer.byteLength(JSON.stringify(entries), 'utf8');
        rows = entries.map(entryFacts);
      }
    } else if (form === 'content' || form === 'exact') rows = [entryFacts(args)];
    return {rows,inputBytes,payloadPatch:payload?.patch ?? null,
      ...(installed && {patchFormat:installedPatch?.format ?? null})};
  }
  async function perform(plan:PlannerRecord, authorizeWorktree?:WorktreeAdmission, nativePatch?:NativePatchPhases):Promise<PlannerRecord> {
    requirePlan(!consumed && form === plan.form && plan.stage === facts.stage && typeof plan.patch === 'boolean'
      && plan.dryRun === facts.dryRun && Array.isArray(plan.recipes) && plan.recipes.length === rows.length
      && Object.keys(plan).length === 5);
    consumed = true;
    for (const [i,row] of rows.entries()) {
      const staged = (row.bytes ?? 0) > STAGED_WRITE_BYTE_THRESHOLD || row.lines > STAGED_WRITE_LINE_THRESHOLD;
      const exact = row.old || Boolean(row.replacements);
      requirePlan((exact && plan.recipes[i] === 'replace')
        || (!exact && staged && plan.recipes[i] === 'write:staged')
        || (!exact && !staged && plan.recipes[i] === 'write'));
    }
    switch (form) {
      case 'artifact':
        requirePlan(args.file && typeof args.file === 'object' && !Array.isArray(args.file));
        result = await importNativeArtifact(workspace, config, args, { signal: context.signal }); break;
      case 'environment':
        requirePlan(facts.env);
        result = runEnvOperation(workspace, config, args); break;
      case 'stage':
        requirePlan(phase && (payload ? payload.patch === plan.patch : fields.includes('updateText') === plan.patch));
        if (installed && phase === 'commit' && plan.patch) requirePlan(installedPatch);
        result = await handleStagedEdit(workspace,config,args,context,phase,plan.patch,payload?.id,installedPatch,authorizeWorktree,nativePatch); break;
      case 'semantic':
        requirePlan(proposal);
        result = await applyBatch(workspace,config,{...args,semantic:undefined,edits:proposal.edits},context,plan.recipes); break;
      case 'batch':
        requirePlan(Array.isArray(args.edits));
        result = await applyBatch(workspace,config,args,context,plan.recipes); break;
      case 'symbol':
        requirePlan(facts.symbol);
        result = await _handleSymbolEdit(workspace,config,args); break;
      case 'patch':
        if (typeof args.updateText !== 'string' || !args.updateText.length) {
          throw new Error('relai_edit: must provide one of: (1) oldText+newText or replacements:[...] for exact replacement, (2) content for full-file write, (3) updateText for patch-shaped update, (4) edits:[...] for a batch');
        }
        if (installed) requirePlan(installedPatch);
        result = await _handleUpdateTextEdit(workspace,config,args,context,installedPatch,authorizeWorktree,nativePatch); break;
      case 'exact': case 'content':
        requirePlan((form === 'content' && fields.includes('content')) || (form === 'exact' && !fields.includes('content')));
        result = await _handleSingleEdit(workspace,config,args,plan.recipes[0]); break;
      default: throw new Error('Unsupported Edit recipe.');
    }
    requirePlan(result);
    return {ok:result.ok !== false,mutationEffect:result.mutationEffect || null,changed:Boolean(result.changedFiles?.length)};
  }
  async function complete(ack:PlannerRecord):Promise<PlannerResult> {
    requirePlan(result && ack.form === form && ack.ok === (result.ok !== false)
      && ['none','unknown','applied'].includes(ack.mutationEffect) && (!result.mutationEffect || ack.mutationEffect === result.mutationEffect)
      && typeof ack.post === 'boolean' && typeof ack.runChecks === 'boolean' && typeof ack.returnDiff === 'boolean'
      && (!ack.runChecks || (facts.runChecks && !facts.dryRun)) && (!ack.returnDiff || (facts.returnDiff && !facts.dryRun && !facts.env))
      && Object.keys(ack).length === 6);
    const options = {...args,runChecks:ack.runChecks,returnDiff:ack.returnDiff,
      ...(proposal && {semantic:undefined,edits:proposal.edits})};
    if (ack.post) attachPost(result, await runPostActions(workspace,config,options,result.changedFiles,context,form === 'environment' ? {} : result));
    if (proposal) result = decorateRename(result,proposal);
    return {...result,mutationEffect:ack.mutationEffect};
  }
  return executeEdit(workspace,config,args,context,{facts,prepare,perform,complete,effect:() => result});
}

export { planEdit, postActionRecommendation };

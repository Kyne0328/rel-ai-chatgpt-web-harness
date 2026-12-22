import { captureNativeMutationPaths } from '../taskIntegrity.ts';
import * as fs from "node:fs";
import * as path from "node:path";
import { summarizeCommand } from "../process.js";
import { resolveSafePath, writeTextFileSafe, fileSha256 } from "../safety.js";
import { appendOperation, makeOperationId } from "../journal.js";
import { assertPatchUpdateSafe, inspectPatchResult, gitOperationOptions } from "../repo/gitOps.js";
import { authorizeStockUnifiedPatch, inspectStockUnifiedPatch, applyStockUnifiedPatch } from "./unifiedPatchOwner.js";
import { clampNumber } from "./limits.js";
import { relaiVerify, hasRequestedChecks } from "./validation.js";
import { relaiDiff } from "./review.js";
import { INTERNAL_STATUS_MAX_BYTES } from "../repo/gitStatus.js";
import { requireSettledEditPatchCheck } from "../mcp/installedEditPatch.js";
import { beginStructuredPatchTransaction, completeStructuredPatchTransaction, recoverStructuredPatchTransaction } from '../structuredPatchTransaction.js';

const DEFAULT_MAX_DIFF_BYTES = 1024 * 1024;

// Only the installed Edit recipe uses this private handle. It owns the exact
// checked text and normalized Git input, not a caller-supplied admission bit.
const installedPatchInputs = new WeakMap();

function capturePatchInput(workspace,config,args,rawPatch) {
  assertPatchUpdateSafe(workspace,config,args,rawPatch);
  return /^\*\*\* Begin Patch\b/m.test(rawPatch)
    ? {format:'openai-patch',rawPatch}
    : {format:'unified-diff',rawPatch,patch:normalizeUnifiedDiffText(rawPatch)};
}

function prepareInstalledEditPatch(workspace,config,args,rawPatch) {
  const input = capturePatchInput(workspace,config,args,rawPatch);
  const handle = Object.freeze({format:input.format});
  installedPatchInputs.set(handle,{workspace,input});
  return handle;
}

async function relaiApplyPatch(workspace, config, args = {}, context = {}, installedPatch = undefined, authorizeWorktree = undefined, nativePatch = undefined) {
  const mutationFacts = { mutationEffect: 'none', changedFiles: [] };
  try { return await applyPatchResult(workspace, config, args, { ...context, mutationFacts }, installedPatch, authorizeWorktree, nativePatch); }
  catch (error) {
    if (mutationFacts.mutationEffect !== 'none') {
      throw Object.assign(error instanceof Error ? error : new Error(String(error)), { handlerResult: { ok: false, workspace: workspace.alias, ...mutationFacts, error: 'Patch processing failed after mutation began. Reconcile the recorded effects before retrying.' } });
    }
    throw error;
  }
}

async function applyPatchResult(workspace, config, args, context, installedPatch, authorizeWorktree, nativePatch) {
  const rawPatch = String(args.patch || args.diff || args.updateText || "");
  let input;
  if (installedPatch !== undefined) {
    const captured = installedPatchInputs.get(installedPatch);
    installedPatchInputs.delete(installedPatch);
    if (!captured || captured.workspace !== workspace || captured.input.rawPatch !== rawPatch)
      throw new Error('The prepared Edit patch changed before application.');
    input = captured.input;
  } else {
    input = capturePatchInput(workspace,config,args,rawPatch);
  }
  if (input.format === 'openai-patch') {
    return applyStructuredOpenAIPatch(workspace, config, args, input.rawPatch, context);
  }
  const {patch} = input;
  const patchBytes = Buffer.byteLength(patch, "utf8");
  if (installedPatch !== undefined) {
    if (typeof authorizeWorktree !== 'function' || !nativePatch)
      throw new Error('Installed Edit worktree admission unavailable.');
    authorizeWorktree();
  } else {
    await authorizeStockUnifiedPatch(workspace, config, context);
  }
  const timeoutMs = clampNumber(args.timeoutMs, 1000, 86400000, 120000);
  const inspection = installedPatch !== undefined
    ? inspectPatchResult(workspace, patch, requireSettledEditPatchCheck(
      await nativePatch.check(patch, timeoutMs, INTERNAL_STATUS_MAX_BYTES)))
    : await inspectStockUnifiedPatch(workspace, config, patch, timeoutMs, context);
  const touchedPaths = inspection.touchedPaths;
  const check = inspection.check;
  const operationId = makeOperationId();
  if (check.exitCode !== 0) {
    return {
      ok: false,
      workspace: workspace.alias,
      operationId,
      operation: "applyPatch:check",
      touchedPaths,
      check: summarizeCommand(check),
      diagnostics: diagnosePatchFailure(check.stderr || check.stdout || "", patch, touchedPaths)
    };
  }
  if (args.dryRun) {
    return {
      ok: true,
      dryRun: true,
      workspace: workspace.alias,
      operationId,
      operation: "applyPatch:dryRun",
      changedFiles: [],
      touchedPaths,
      patchBytes,
      check: summarizeCommand(check),
      sourceFormat: "unified-diff"
    };
  }
  // Capture content hashes before apply so changedFiles reflects ACTUAL changes,
  // not every path the patch touches — a semantic no-op patch applies cleanly but
  // must report changedFiles:[].
  const hashOf = (rel) => (fs.existsSync(path.join(workspace.path, rel)) ? fileSha256(workspace.path, rel) : null);
  const nativeTargets = nativePatch?.prepare(touchedPaths);
  const beforeHashes = new Map(touchedPaths.map((rel) => [rel, hashOf(rel)]));
  // A supplied hook owns capture; standalone callers use the same helper directly.
  if (context.beforeNativeMutation) await context.beforeNativeMutation(touchedPaths);
  else if (args.work_id) captureNativeMutationPaths(config, String(args.work_id), workspace.alias, touchedPaths);
  const applyOptions = gitOperationOptions(context, timeoutMs);
  Object.assign(context.mutationFacts, { mutationEffect: 'unknown', possibleChangedFiles: touchedPaths });
  const apply = await (installedPatch !== undefined
    ? nativePatch.apply(nativeTargets, timeoutMs)
    : applyStockUnifiedPatch(workspace, config, patch, applyOptions)).catch(error => {
    if (error?.executed === false) {
      Object.assign(context.mutationFacts, { mutationEffect: 'none', changedFiles: [], possibleChangedFiles: [] });
      Object.assign(error, { handlerResult: { ok: false, workspace: workspace.alias, mutationEffect: 'none', changedFiles: [], error: 'Patch execution was not started.' } });
    }
    throw error;
  });
  const changedFiles = [];
  const possibleChangedFiles = [];
  if (apply.executed !== false) {
    for (const rel of touchedPaths) {
      if (apply.terminationConfirmed === false || apply.receiptMissing) { possibleChangedFiles.push(rel); continue; }
      try { if (hashOf(rel) !== beforeHashes.get(rel)) changedFiles.push(rel); }
      catch { possibleChangedFiles.push(rel); }
    }
  }
  const mutationEffect = possibleChangedFiles.length ? 'unknown' : changedFiles.length ? 'applied' : 'none';
  Object.assign(context.mutationFacts, { mutationEffect, changedFiles, possibleChangedFiles });
  if (apply.terminationConfirmed === false || apply.receiptMissing || apply.cancelled || apply.timedOut) {
    return { ok: false, workspace: workspace.alias, operationId, operation: 'applyPatch', ...context.mutationFacts, touchedPaths, apply: summarizeCommand(apply), error: 'Patch execution did not settle successfully. Follow-on checks were not started.' };
  }
  const verify = hasRequestedChecks(args) ? await relaiVerify(workspace, config, args, context) : null;
  const diff = args.returnDiff === false ? null : await relaiDiff(workspace, config, { maxBytes: args.maxDiffBytes || DEFAULT_MAX_DIFF_BYTES }, context);
  const ok = apply.exitCode === 0 && (!verify || verify.ok);
  appendOperation(config, workspace, { id: operationId, type: "apply_patch", ok, paths: changedFiles, results: [{ operation: "applyPatch", bytes: patchBytes, touchedPaths, changedFiles, verified: verify ? verify.ok : null }] });
  return { ok, workspace: workspace.alias, operationId, operation: "applyPatch", changedFiles, mutationEffect, ...(possibleChangedFiles.length ? { possibleChangedFiles } : {}), touchedPaths, patchBytes, apply: summarizeCommand(apply), sourceFormat: "unified-diff", ...(verify ? { verify } : {}), ...(diff ? { diff } : {}) };
}

function normalizeOpenAIPatchFormat(input) {
  const text = String(input || "");
  if (!/^\*\*\* Begin Patch\b/m.test(text)) {
    return { patch: text, converted: false, sourceFormat: "unified-diff" };
  }
  const lines = text.split(/\r?\n/);
  const out = [];
  let i = 0;
  while (i < lines.length && !/^\*\*\* Begin Patch\b/.test(lines[i])) i += 1;
  i += 1;
  while (i < lines.length) {
    const line = lines[i];
    if (/^\*\*\* End Patch\b/.test(line)) break;
    i = handleOpenAIPatchSection(lines, i, out);
  }
  requirePatchTerminator(lines[i]);
  return { patch: `${out.join("\n")}\n`, converted: true, sourceFormat: "openai-patch" };
}

function handleOpenAIPatchSection(lines, i, out) {
  const line = lines[i];
  const updateMatch = /^\*\*\* Update File:\s*([^\n]+)/.exec(line);
  const addMatch = /^\*\*\* Add File:\s*([^\n]+)/.exec(line);
  const delMatch = /^\*\*\* Delete File:\s*([^\n]+)/.exec(line);
  if (updateMatch) {
    const filePath = updateMatch[1].trim();
    out.push(`--- a/${filePath}`, `+++ b/${filePath}`);
    i += 1;
      while (i < lines.length && !lines[i].startsWith("*** ")) {
        out.push(lines[i]);
      i += 1;
    }
    return i;
  }
  if (addMatch) {
    const filePath = addMatch[1].trim();
    const body = [];
    i += 1;
      while (i < lines.length && !lines[i].startsWith("*** ")) {
        body.push(lines[i]);
      i += 1;
    }
    const contentLines = body.map((l) => (l.startsWith("+") ? l.slice(1) : l));
    out.push(`--- /dev/null`, `+++ b/${filePath}`, `@@ -0,0 +1,${contentLines.length} @@`);
    for (const cl of contentLines) out.push(`+${cl}`);
    return i;
  }
  if (delMatch) {
    throw new Error(`Delete File cannot be converted to a unified diff for ${delMatch[1].trim()}. Pass the structured OpenAI patch directly to relai_edit updateText.`);
  }
  return i + 1;
}

async function applyStructuredOpenAIPatch(workspace, config, args, rawPatch, context = {}) {
  const document = parseOpenAIPatchDocument(rawPatch);
  const plan = planStructuredPatch(workspace, document);
  const touchedPaths = plan.touchedPaths;
  const operationId = makeOperationId();
  if (args.dryRun) {
    return {
      ok: true,
      dryRun: true,
      workspace: workspace.alias,
      operationId,
      operation: "applyPatch:dryRun",
      sourceFormat: "openai-patch",
      converted: false,
      patchBytes: Buffer.byteLength(rawPatch, "utf8"),
      changedFiles: [],
      plannedChangedFiles: plan.changedFiles,
      mutationEffect: 'none',
      touchedPaths
    };
  }
  const changedSnapshots = plan.snapshots.filter(snapshot => plan.changedFiles.includes(snapshot.path));
  const changedStates = plan.states.filter(state => plan.changedFiles.includes(state.path));
  for (const state of changedStates) {
    const options = state.exists ? { operation: 'write', proposedContent: state.text } : { operation: 'delete' };
    if (context.beforeNativeMutation) await context.beforeNativeMutation([state.path], options);
    else if (args.work_id) captureNativeMutationPaths(config, String(args.work_id), workspace.alias, [state.path], options);
  }
  beginStructuredPatchTransaction(config, workspace, changedSnapshots, changedStates);
  Object.assign(context.mutationFacts, { mutationEffect: 'unknown', possibleChangedFiles: plan.changedFiles });
  const applied = applyStructuredPlan(workspace, config, plan, context.signal);
  Object.assign(context.mutationFacts, {
    mutationEffect: applied.ok ? (plan.changedFiles.length ? 'applied' : 'none') : applied.rollback?.ok === true ? 'none' : 'unknown',
    changedFiles: applied.ok ? plan.changedFiles : [],
    possibleChangedFiles: !applied.ok && applied.rollback?.ok !== true ? plan.changedFiles : []
  });
  if (!applied.ok) {
    appendOperation(config, workspace, { id: operationId, type: "apply_patch", ok: false, paths: [], results: [{ operation: "applyPatch", rollback: applied.rollback, error: applied.error }] });
    return {
      ok: false,
      workspace: workspace.alias,
      operationId,
      operation: "applyPatch",
      sourceFormat: "openai-patch",
      changedFiles: [],
      mutationEffect: applied.rollback?.ok === true ? 'none' : 'unknown',
      ...(applied.rollback?.ok === true ? {} : { possibleChangedFiles: plan.changedFiles }),
      touchedPaths,
      rollback: applied.rollback,
      error: applied.error
    };
  }
  const transaction = applied.transaction;
  const changedFiles = plan.changedFiles;
  const verify = hasRequestedChecks(args) ? await relaiVerify(workspace, config, args, context) : null;
  const diff = args.returnDiff === false ? null : await relaiDiff(workspace, config, { maxBytes: args.maxDiffBytes || DEFAULT_MAX_DIFF_BYTES }, context);
  const ok = !verify || verify.ok;
  appendOperation(config, workspace, { id: operationId, type: "apply_patch", ok, paths: changedFiles, results: [{ operation: "applyPatch", bytes: Buffer.byteLength(rawPatch, "utf8"), touchedPaths: changedFiles, verified: verify ? verify.ok : null }] });
  return {
    ok,
    workspace: workspace.alias,
    operationId,
    operation: "applyPatch",
    sourceFormat: "openai-patch",
    converted: false,
    transaction,
    patchBytes: Buffer.byteLength(rawPatch, "utf8"),
    changedFiles,
    mutationEffect: changedFiles.length ? 'applied' : 'none',
    touchedPaths,
    ...(verify ? { verify } : {}),
    ...(diff ? { diff } : {})
  };
}

function planStructuredPatch(workspace, document) {
  const states = new Map();
  const snapshots = new Map();
  const touchedPaths = [];
  for (const operation of document.operations) {
    const safe = resolveSafePath(workspace.path, operation.path);
    if (!states.has(safe.relativePath)) {
      const exists = fs.existsSync(safe.absolutePath);
      const snapshot = {
        path: safe.relativePath,
        absolutePath: safe.absolutePath,
        exists,
        content: exists ? fs.readFileSync(safe.absolutePath) : null,
        mode: exists ? fs.statSync(safe.absolutePath).mode : null
      };
      snapshots.set(safe.relativePath, snapshot);
      states.set(safe.relativePath, {
        ...snapshot,
        lineEnding: exists && /\r\n/.test(snapshot.content.toString('utf8')) && !/(?<!\r)\n/.test(snapshot.content.toString('utf8')) ? '\r\n' : '\n',
        text: exists ? snapshot.content.toString('utf8').replaceAll("\r\n", "\n") : ''
      });
      touchedPaths.push(safe.relativePath);
    }
    const state = states.get(safe.relativePath);
    if (operation.type === 'update') {
      if (!state.exists) throw new Error(`OpenAI patch Update File target does not exist: ${safe.relativePath}`);
      state.text = applyOpenAIPatchUpdate(state.text, operation, safe.relativePath);
      continue;
    }
    if (operation.type === 'add') {
      if (state.exists) throw new Error(`OpenAI patch Add File target already exists: ${safe.relativePath}`);
      for (const line of operation.lines) {
        if (line && !line.startsWith('+')) throw new Error(`OpenAI patch Add File for ${safe.relativePath} contains a non-addition line.`);
      }
      state.exists = true;
      state.text = joinPatchLines(operation.lines.map(line => line.startsWith('+') ? line.slice(1) : line), true);
      continue;
    }
    if (!state.exists) throw new Error(`OpenAI patch Delete File target does not exist: ${safe.relativePath}`);
    state.exists = false;
    state.text = '';
  }
  for (const state of states.values()) {
    if (state.lineEnding === '\r\n') state.text = state.text.replaceAll('\n', '\r\n');
  }
  const changedFiles = [...states.values()]
    .filter(state => state.exists !== snapshots.get(state.path).exists || (state.exists && state.text !== snapshots.get(state.path).content.toString('utf8')))
    .map(state => state.path);
  return { states: [...states.values()], snapshots: [...snapshots.values()], touchedPaths, changedFiles };
}

function applyStructuredPlan(workspace, config, plan, signal) {
  try {
    for (const state of plan.states) {
      signal?.throwIfAborted?.();
      if (!plan.changedFiles.includes(state.path)) continue;
      const snapshot = plan.snapshots.find(item => item.path === state.path);
      const exists = fs.existsSync(state.absolutePath);
      if (exists !== snapshot.exists || (exists && !fs.readFileSync(state.absolutePath).equals(snapshot.content))) {
        throw new Error(`Structured patch target changed before application: ${state.path}`);
      }
      if (!state.exists) fs.rmSync(state.absolutePath, { force: true });
      else writeTextFileSafe(workspace.path, state.path, state.text);
    }
    signal?.throwIfAborted?.();
    const transaction = completeStructuredPatchTransaction(config, workspace);
    return { ok: true, transaction };
  } catch (error) {
    let rollback;
    try {
      const recovery = recoverStructuredPatchTransaction(config, workspace);
      rollback = { ok: !recovery.committed, ...recovery };
    } catch (recoveryError) {
      rollback = { ok: false, recoveryPending: true, error: recoveryError instanceof Error ? recoveryError.message : String(recoveryError) };
    }
    return { ok: false, error: error instanceof Error ? error.message : String(error), rollback };
  }
}

function requirePatchTerminator(line) {
  if (!/^\*\*\* End Patch[ \t]*$/.test(line || '')) {
    throw new Error("Incomplete OpenAI patch: expected a closing '*** End Patch' line.");
  }
}

function parseOpenAIPatchDocument(input) {
  const lines = String(input || "").replaceAll("\r\n", "\n").split("\n");
  const operations = [];
  let index = lines.findIndex((line) => /^\*\*\* Begin Patch\b/.test(line));
  if (index === -1) throw new Error("OpenAI patch is missing '*** Begin Patch'.");
  index += 1;
  while (index < lines.length) {
    const line = lines[index];
    if (/^\*\*\* End Patch\b/.test(line)) break;
    const updateMatch = /^\*\*\* Update File:\s*([^\n]+)/.exec(line);
    const addMatch = /^\*\*\* Add File:\s*([^\n]+)/.exec(line);
    const deleteMatch = /^\*\*\* Delete File:\s*([^\n]+)/.exec(line);
    if (!updateMatch && !addMatch && !deleteMatch) {
      index += 1;
      continue;
    }
    let type;
    if (updateMatch) type = "update";
    else if (addMatch) type = "add";
    else type = "delete";
    const pathText = (updateMatch || addMatch || deleteMatch)[1].trim();
    const body = [];
    index += 1;
    while (index < lines.length && !/^\*\*\* (?:Update File|Add File|Delete File|End Patch)\b/.test(lines[index])) {
      body.push(lines[index]);
      index += 1;
    }
    operations.push({ type, path: pathText, lines: body });
  }
  requirePatchTerminator(lines[index]);
  if (operations.length === 0) {
    throw new Error("OpenAI patch did not contain any file operations.");
  }
  return { operations };
}

function applyOpenAIPatchUpdate(oldText, operation, relativePath) {
  const oldEndsWithNewline = oldText.endsWith("\n");
  const oldLines = splitPatchText(oldText);
  const hunks = parsePatchHunks(operation.lines, relativePath);
  return joinPatchLines(applyHunksToLines(oldLines, hunks, relativePath), oldEndsWithNewline);
}

function parsePatchHunks(lines, relativePath) {
  const hunks = [];
  const emptyHunk = () => ({ anchors: [], lines: [], endOfFile: false });
  let current = emptyHunk();
  for (const line of lines) {
    if (line === "*** End of File") {
      if (!current.lines.length || current.endOfFile) throw new Error(`OpenAI patch has a misplaced end-of-file marker for ${relativePath}.`);
      current.endOfFile = true;
      continue;
    }
    if (line.startsWith("@@")) {
      if (current.lines.length > 0) {
        hunks.push(current);
        current = emptyHunk();
      }
      if (line !== '@@' && !line.startsWith('@@ ')) throw new Error(`OpenAI patch has an unsupported anchor for ${relativePath}: ${line}`);
      const anchor = line.slice(2).trim();
      if (/^-\d+(?:,\d+)? \+\d+/.test(anchor)) throw new Error(`OpenAI patch requires named anchors, not unified-diff line numbers, for ${relativePath}.`);
      if (anchor) current.anchors.push(anchor);
      continue;
    }
    if (current.endOfFile) {
      if (line.trim() === '') continue;
      throw new Error(`OpenAI patch contains content after its end-of-file marker for ${relativePath}.`);
    }
    if (/^[ +-]/.test(line)) {
      current.lines.push(line);
      continue;
    }
    if (line.trim() === "") {
      current.lines.push(" ");
      continue;
    }
    throw new Error(`OpenAI patch update for ${relativePath} contains an unsupported line: ${line}`);
  }
  if (current.lines.length > 0) hunks.push(current);
  else if (current.anchors.length) throw new Error(`OpenAI patch has an anchor without a hunk for ${relativePath}.`);
  if (hunks.length === 0) throw new Error(`OpenAI patch update for ${relativePath} did not contain any hunks.`);
  return hunks;
}

function applyHunksToLines(oldLines, hunks, relativePath) {
  let cursor = 0;
  const output = [];
  for (const hunk of hunks) {
    cursor = applyHunkToLines(oldLines, hunk, relativePath, cursor, output);
  }
  output.push(...oldLines.slice(cursor));
  return output;
}

function applyHunkToLines(oldLines, hunk, relativePath, cursor, output) {
  let searchFrom = cursor;
  for (const anchor of hunk.anchors) {
    const matches = [];
    for (let index = searchFrom; index < oldLines.length; index += 1) {
      if (oldLines[index].trim() === anchor) matches.push(index);
    }
    if (matches.length !== 1) throw new Error(`OpenAI patch anchor ${matches.length ? 'is ambiguous' : 'does not match'} for ${relativePath}: ${anchor}`);
    searchFrom = matches[0] + 1;
  }
  const matchLines = hunk.lines.filter((line) => !line.startsWith("+")).map((line) => line.slice(1));
  if (!matchLines.length && !hunk.endOfFile && !hunk.anchors.length && oldLines.length) {
    throw new Error(`OpenAI patch addition-only hunk is ambiguous for ${relativePath}. Supply an anchor, context, or an end-of-file marker.`);
  }
  const start = findHunkStart(oldLines, matchLines, searchFrom, hunk.endOfFile, relativePath);
  if (start === -1) {
    throw new Error(`OpenAI patch context mismatch for ${relativePath}. Re-read the file and regenerate the patch with current text.`);
  }
  output.push(...oldLines.slice(cursor, start));
  let lineIndex = start;
  for (const line of hunk.lines) {
    const prefix = line[0];
    const content = line.slice(1);
    if (prefix === " ") {
      if (oldLines[lineIndex] !== content) throw new Error(`OpenAI patch context mismatch for ${relativePath} at '${content}'.`);
      output.push(content);
      lineIndex += 1;
    } else if (prefix === "-") {
      if (oldLines[lineIndex] !== content) throw new Error(`OpenAI patch delete mismatch for ${relativePath} at '${content}'.`);
      lineIndex += 1;
    } else if (prefix === "+") {
      output.push(content);
    }
  }
  return lineIndex;
}

function splitPatchText(text) {
  const normalized = String(text || "").replaceAll("\r\n", "\n");
  if (!normalized) return [];
  const lines = normalized.split("\n");
  if (normalized.endsWith("\n")) lines.pop();
  return lines;
}

function joinPatchLines(lines, endsWithNewline) {
  const body = lines.join("\n");
  return endsWithNewline ? `${body}\n` : body;
}

function findHunkStart(lines, matchLines, fromIndex, endOfFile, relativePath) {
  const last = lines.length - matchLines.length;
  const first = endOfFile ? last : fromIndex;
  if (first < fromIndex) return -1;
  if (matchLines.length === 0) return first;
  let found = -1;
  for (let index = first; index <= last; index += 1) {
    if (matchLines.every((line, offset) => lines[index + offset] === line)) {
      if (found !== -1) throw new Error(`OpenAI patch context is ambiguous for ${relativePath}. Supply a named anchor or more context.`);
      found = index;
    }
    if (endOfFile) break;
  }
  return found;
}

function normalizeUnifiedDiffText(input) {
  return String(input || "").replaceAll("\r\n", "\n");
}

function diagnosePatchFailure(stderrText, patch, touchedPaths) {
  const text = String(stderrText || "");
  const diagnostics = [];
  if (/corrupt patch/i.test(text)) diagnostics.push("Patch hunks are malformed or incomplete.");
  if (/patch does not apply/i.test(text)) diagnostics.push("Patch context does not match the current file contents.");
  if (/No such file or directory/i.test(text)) diagnostics.push("One or more patch paths do not exist in the workspace.");
  if (/unrecognized input/i.test(text)) diagnostics.push("Patch format was not recognized by git apply.");
  if (/\r/.test(patch)) diagnostics.push("Patch contained CRLF line endings; convert to LF before applying.");
  if (!/^--- a\//m.test(patch) || !/^\+\+\+ b\//m.test(patch)) diagnostics.push("Unified diff headers must include --- a/path and +++ b/path lines.");
  if (diagnostics.length === 0) diagnostics.push("Re-read the target files and regenerate the patch with current context.");
  return { touchedPaths, diagnostics, raw: text.trim() };
}

export { relaiApplyPatch, prepareInstalledEditPatch, normalizeOpenAIPatchFormat };

import { taskOwnedChangedFiles, taskCommitOwnership, readTaskIntegrity } from '../taskIntegrity.ts';
import { readGitObservation } from '../repo/gitObservation.js';
import { legacyTidyPlan } from './legacyTidyPlan.js';
import * as fs from "node:fs";
import * as path from "node:path";
import { resolveSafePath, fileSha256 } from "../safety.js";
import { getStateDir } from '../statePaths.js';
import { appendOperation, makeOperationId } from "../journal.js";
import { classifyStatusOwnership, gitOperationOptions } from "../repo/gitOps.js";

const TIDY_PLAN_ID_PATTERN = /^tidy_[a-z0-9]+_[a-f0-9]{12}$/;

function clearTidyFiles(workspace, config, candidates, context = {}) {
  const operationId = makeOperationId();
  const cleared = [];
  let attemptedPath = '';
  try {
    for (const candidate of candidates) {
      context.signal?.throwIfAborted?.();
      const safe = resolveSafePath(workspace.path, candidate.path, { operation: "delete" });
      if (!fs.existsSync(safe.absolutePath)) throw new Error(`Tidy target does not exist: ${safe.relativePath}`);
      if (!fs.statSync(safe.absolutePath).isFile()) throw new Error(`Tidy refuses non-file path: ${safe.relativePath}`);
      if (fileSha256(workspace.path, safe.relativePath) !== candidate.sha256) throw new Error(`Tidy target changed: ${safe.relativePath}`);
      gitOperationOptions(context, 1500);
      attemptedPath = safe.relativePath;
      fs.rmSync(safe.absolutePath);
      cleared.push(safe.relativePath);
      attemptedPath = '';
    }
    appendOperation(config, workspace, { id: operationId, type: "workspace_tidy_clear", ok: true, paths: cleared, results: [] });
    return { ok: true, changedFiles: cleared, mutationEffect: cleared.length ? 'applied' : 'none' };
  } catch (error) {
    return {
      ok: false, changedFiles: cleared,
      mutationEffect: attemptedPath ? 'unknown' : cleared.length ? 'applied' : 'none',
      ...(attemptedPath ? { possibleChangedFiles: [attemptedPath] } : {}),
      error: error instanceof Error ? error.message : String(error)
    };
  }
}

function tidyPlanDir(config, workspace) {
  const safeAlias = String(workspace.alias || "workspace").replace(/[^A-Za-z0-9_.-]/g, "_");
  return path.join(getStateDir(config), "workspace-tidy", safeAlias);
}

function validateTidyPlanId(planId) {
  const text = String(planId || "").trim();
  if (!TIDY_PLAN_ID_PATTERN.test(text)) throw new Error("Invalid or missing workspace tidy planId.");
  return text;
}

function tidyPlanPath(config, workspace, planId) {
  return path.join(tidyPlanDir(config, workspace), `${validateTidyPlanId(planId)}.json`);
}

// The existing authenticated Git and task-integrity observations. No
// candidate selection, filesystem reads, plan or journal publication here.
export async function readTidyFacts(workspace, config, taskId = '', context = {}) {
  const budget = gitOperationOptions(context, 1500);
  const status = await readGitObservation(workspace.path, config, { signal: budget.signal, timeoutMs: budget.timeout });
  if (status.exitCode !== 0 || status.stdoutTruncated) {
    throw new Error(`git status failed for ${workspace.alias}: ${status.stderr || (status.stdoutTruncated ? "output exceeded internal limit" : status.exitCode)}`);
  }
  const known = taskId ? taskOwnedChangedFiles(config, taskId, workspace.alias) : [];
  let output = status.stdout || '';
  for (let offset = 0; offset < known.length; offset += 100) {
    const exactBudget = gitOperationOptions(context, 1500);
    const exact = await readGitObservation(workspace.path, config, { paths: known.slice(offset, offset + 100), signal: exactBudget.signal, timeoutMs: exactBudget.timeout });
    if (exact.exitCode !== 0 || exact.stdoutTruncated) throw new Error('Could not verify exact tidy file ownership.');
    output += exact.stdout;
  }
  const ownership = classifyStatusOwnership(workspace, config, output, taskId);
  const integrity = taskId ? readTaskIntegrity(config, taskId, workspace.alias) : null;
  const claims = integrity ? taskCommitOwnership(config, taskId, workspace.alias) : { ownedFiles: [], conflictingFiles: [] };
  return {ownership,claims,hasTaskIntegrity:Boolean(integrity)};
}

async function readTidyOwnership(workspace, config, taskId = '', context = {}) {
  const {ownership,claims,hasTaskIntegrity} = await readTidyFacts(workspace, config, taskId, context);
  const exclusive = new Set(claims.ownedFiles.filter(file => !claims.conflictingFiles.includes(file)));
  return {
    ...ownership,
    hasTaskIntegrity,
    untrackedSession: ownership.untrackedSession.filter(file => exclusive.has(file))
  };
}

async function workspaceTidyPlan(workspace, config, args = {}, context = {}) {
  return legacyTidyPlan(workspace, config, args, context, readTidyOwnership, tidyPlanPath);
}

function readTidyPlan(config, workspace, planId) {
  const id = validateTidyPlanId(planId);
  const file = tidyPlanPath(config, workspace, id);
  if (!fs.existsSync(file)) throw new Error(`Workspace tidy plan not found or already used: ${id}`);
  const plan = JSON.parse(fs.readFileSync(file, "utf8"));
  if (plan?.id !== id) throw new Error(`Workspace tidy plan file is invalid: ${id}`);
  if (plan.workspace !== workspace.alias || plan.root !== workspace.path) throw new Error(`Workspace tidy plan ${id} belongs to a different workspace.`);
  const expires = Date.parse(plan.expiresAt || "");
  if (!Number.isFinite(expires) || Date.now() > expires) throw new Error(`Workspace tidy plan ${id} expired. Create a new plan first.`);
  return { file, plan };
}

async function relaiWorkspaceTidyRun(workspace, config, args = {}, context = {}) {
  const planId = validateTidyPlanId(args.planId);
  const taskId = String(args.work_id || '').trim();
  const { file, plan } = readTidyPlan(config, workspace, planId);
  if (!taskId || taskId !== String(plan.taskId || '').trim()) {
    throw new Error(`Workspace tidy plan ${planId} belongs to a different work session.`);
  }
  const ownership = await readTidyOwnership(workspace, config, taskId, context);
  const currentUntracked = new Set(ownership.untrackedSession || []);
  const candidates = Array.isArray(plan.candidates) ? plan.candidates : [];
  const { preflight, refused } = preflightTidyCandidates(candidates, workspace, currentUntracked);
  if (refused.length > 0) {
    return {
      ok: false,
      workspace: workspace.alias,
      operation: "workspaceTidyApply:preflight",
      planId,
      changed: false,
      changedFiles: [],
      applied: [],
      refused,
      message: "Workspace tidy plan was not applied because one or more candidates changed since planning. Create a fresh plan."
    };
  }
  const clearResult = preflight.length > 0
    ? clearTidyFiles(workspace, config, preflight, context)
    : { ok: true, changedFiles: [], mutationEffect: 'none' };
  if (clearResult.ok) {
    try { fs.rmSync(file, { force: true }); } catch { if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] tidy plan cleanup'); }
  }
  const applied = preflight.filter(item => clearResult.changedFiles.includes(item.path)).map((item) => ({ path: item.path, action: "tidied_untracked_file", sha256: item.sha256, sizeBytes: item.sizeBytes }));
  try { appendOperation(config, workspace, {
    id: planId,
    type: "workspace_tidy_apply",
    ok: clearResult.ok === true,
    paths: clearResult.changedFiles || [],
    results: [{ operation: "workspaceTidyApply", appliedCount: applied.length }]
  }); } catch (error) {
    Object.assign(error, { handlerResult: { ...clearResult, ok: false, workspace: workspace.alias, error: 'Tidy effects occurred, but the journal could not be saved.' } });
    throw error;
  }
  return {
    ok: clearResult.ok === true,
    workspace: workspace.alias,
    operation: "workspaceTidyApply",
    planId,
    changed: applied.length > 0,
    changedFiles: clearResult.changedFiles || [],
    mutationEffect: clearResult.mutationEffect,
    ...(clearResult.possibleChangedFiles ? { possibleChangedFiles: clearResult.possibleChangedFiles } : {}),
    ...(clearResult.error ? { error: clearResult.error } : {}),
    appliedCount: applied.length,
    applied,
    message: applied.length ? `Applied workspace tidy plan to ${applied.length} file(s).` : "Workspace tidy plan had no candidates."
  };
}

function preflightTidyCandidates(candidates, workspace, currentUntracked) {
  const preflight = [];
  const refused = [];
  const included = new Set();
  for (const candidate of candidates) {
    const safe = resolveSafePath(workspace.path, candidate.path);
    if (!currentUntracked.has(safe.relativePath)) { refused.push({ path: safe.relativePath, reason: "path is no longer session-owned and untracked" }); continue; }
    if (!fs.existsSync(safe.absolutePath)) { refused.push({ path: safe.relativePath, reason: "path is missing" }); continue; }
    const stat = fs.statSync(safe.absolutePath);
    if (!stat.isFile()) { refused.push({ path: safe.relativePath, reason: "path is not a file" }); continue; }
    const currentSha256 = fileSha256(workspace.path, safe.relativePath);
    if (currentSha256 !== candidate.sha256) { refused.push({ path: safe.relativePath, reason: "sha256 mismatch", expectedSha256: candidate.sha256, currentSha256 }); continue; }
    // Older plans can contain the same path from full and exact Git observations.
    // Validate every occurrence first; apply each canonical path only once.
    if (included.has(safe.relativePath)) continue;
    included.add(safe.relativePath);
    preflight.push({ path: safe.relativePath, sha256: currentSha256, sizeBytes: stat.size });
  }
  return { preflight, refused };
}

export { workspaceTidyPlan, relaiWorkspaceTidyRun as workspaceTidyRun };

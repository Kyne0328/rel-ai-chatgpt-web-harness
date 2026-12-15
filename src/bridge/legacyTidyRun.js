import * as fs from "node:fs";
import { resolveSafePath, fileSha256 } from "../safety.js";
import { appendOperation, makeOperationId } from "../journal.js";
import { gitOperationOptions } from "../repo/gitOps.js";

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

function readTidyPlan(config, workspace, planId, validateTidyPlanId, tidyPlanPath) {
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

export async function legacyTidyRun(workspace, config, args, context, readTidyOwnership, validateTidyPlanId, tidyPlanPath) {
  const planId = validateTidyPlanId(args.planId);
  const taskId = String(args.work_id || '').trim();
  const { file, plan } = readTidyPlan(config, workspace, planId, validateTidyPlanId, tidyPlanPath);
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

import { taskOwnedChangedFiles, taskCommitOwnership, readTaskIntegrity } from '../taskIntegrity.ts';
import { readGitObservation } from '../repo/gitObservation.js';
import { legacyTidyPlan } from './legacyTidyPlan.js';
import { legacyTidyRun } from './legacyTidyRun.js';
import * as path from "node:path";
import { getStateDir } from '../statePaths.js';
import { classifyStatusOwnership, gitOperationOptions } from "../repo/gitOps.js";

const TIDY_PLAN_ID_PATTERN = /^tidy_[a-z0-9]+_[a-f0-9]{12}$/;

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

async function workspaceTidyRun(workspace, config, args = {}, context = {}) {
  return legacyTidyRun(workspace, config, args, context, readTidyOwnership, validateTidyPlanId, tidyPlanPath);
}

export { workspaceTidyPlan, workspaceTidyRun };

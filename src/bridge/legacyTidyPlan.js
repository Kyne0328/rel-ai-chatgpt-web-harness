// Unselected distributions only. The installed Linux owner replaces this
// entire module with a non-importing refusal before packaging.
import { randomBytes } from 'node:crypto';
import * as fs from "node:fs";
import { writeJsonAtomic } from "../durableState.ts";
import { resolveSafePath, fileSha256 } from "../safety.js";
import { appendOperation } from "../journal.js";
import { clampNumber } from "./limits.js";

const TIDY_PLAN_TTL_MS = 15 * 60 * 1000;
const TIDY_MODES = new Set(["session_untracked"]);

function makeTidyPlanId() {
  return `tidy_${Date.now().toString(36)}_${randomBytes(6).toString("hex")}`;
}

function normalizeTidyMode(raw) {
  const mode = String(raw || "session_untracked").trim().toLowerCase();
  if (!TIDY_MODES.has(mode)) throw new Error(`Unsupported tidy mode '${mode}'. Supported modes: ${[...TIDY_MODES].join(", ")}.`);
  return mode;
}

function scanUntrackedSessionFiles(workspace, ownership, maxCandidates) {
  const included = new Set();
  const candidates = [];
  const skipped = [];
  for (const file of [...new Set(ownership.untrackedSession)].slice(0, maxCandidates)) {
    try {
      const safe = resolveSafePath(workspace.path, file);
      if (!fs.existsSync(safe.absolutePath)) { skipped.push({ path: safe.relativePath, reason: "missing" }); continue; }
      const stat = fs.statSync(safe.absolutePath);
      if (!stat.isFile()) { skipped.push({ path: safe.relativePath, reason: "not a file" }); continue; }
      if (included.has(safe.relativePath)) continue;
      included.add(safe.relativePath);
      candidates.push({
        path: safe.relativePath, action: "tidy_untracked_file",
        status: "untracked", owner: "session",
        reason: "untracked file owned by the current workspace session",
        sha256: fileSha256(workspace.path, safe.relativePath),
        sizeBytes: stat.size, modifiedAt: stat.mtime.toISOString()
      });
    } catch (error) {
      skipped.push({ path: String(file), reason: error instanceof Error ? error.message : String(error) });
    }
  }
  return { candidates, skipped };
}

export async function legacyTidyPlan(workspace, config, args, context, readTidyOwnership, tidyPlanPath) {
  const mode = normalizeTidyMode(args.mode);
  const maxCandidates = clampNumber(args.maxCandidates, 1, 100, 50);
  const taskId = String(args.work_id || '').trim();
  const ownership = await readTidyOwnership(workspace, config, taskId, context);
  // Only affirmative exclusive task claims authorize tidy candidates.
  if (mode === "session_untracked" && !ownership.hasTaskIntegrity) {
    return {
      ok: false,
      workspace: workspace.alias,
      operation: "workspaceTidyPlan",
      mode,
      candidateCount: 0,
      candidates: [],
      skipped: [],
      reason: "no_session_baseline",
      message: "Task integrity is unavailable, so exclusive ownership of untracked files could not be verified."
    };
  }
  const { candidates, skipped } = scanUntrackedSessionFiles(workspace, ownership, maxCandidates);
  const now = Date.now();
  const planId = makeTidyPlanId();
  const plan = {
    id: planId,
    workspace: workspace.alias,
    root: workspace.path,
    taskId,
    mode,
    createdAt: new Date(now).toISOString(),
    expiresAt: new Date(now + TIDY_PLAN_TTL_MS).toISOString(),
    candidates,
    skipped
  };
  writeJsonAtomic(tidyPlanPath(config, workspace, planId), plan, { mode: 0o600, spacing: 2 });
  appendOperation(config, workspace, {
    id: planId,
    type: "workspace_tidy_plan",
    ok: true,
    paths: [],
    results: [{ operation: "workspaceTidyPlan", mode, candidateCount: candidates.length }]
  });
  return {
    ok: true,
    workspace: workspace.alias,
    operation: "workspaceTidyPlan",
    mode,
    planId,
    expiresAt: plan.expiresAt,
    ttlSeconds: Math.floor(TIDY_PLAN_TTL_MS / 1000),
    candidateCount: candidates.length,
    skippedCount: skipped.length,
    candidates,
    skipped,
    next: candidates.length ? 'Call relai_changes with action "tidy_run" and this planId to apply this bounded tidy plan.' : 'No session-owned untracked files were found.'
  };
}

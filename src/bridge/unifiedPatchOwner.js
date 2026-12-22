// Only stock callers without an installed Edit recipe take this owner.
import { runProcess, runReadOnlyProcess } from "../process.js";
import { gitOperationOptions, inspectPatchResult } from "../repo/gitOps.js";
import { INTERNAL_STATUS_MAX_BYTES } from "../repo/gitStatus.js";

export { ensureGitRepo as authorizeStockUnifiedPatch } from "../repo/gitOps.js";

export async function inspectStockUnifiedPatch(workspace, config, patch, timeoutMs, context) {
  const check = await runReadOnlyProcess("git", ["apply", "--check", "--numstat", "-z", "--summary", "--recount", "-"], {
    cwd: workspace.path,
    input: patch,
    ...gitOperationOptions(context, timeoutMs),
    maxOutputBytes: INTERNAL_STATUS_MAX_BYTES
  }, config);
  return inspectPatchResult(workspace, patch, check);
}

export function applyStockUnifiedPatch(workspace, config, patch, options) {
  return runProcess("git", ["apply", "-"], { cwd: workspace.path, input: patch, ...options }, config);
}

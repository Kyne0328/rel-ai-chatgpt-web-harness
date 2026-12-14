// Local draft policy for installations without canonical Rust ownership.
// In selected packages this entire module is replaced at assembly time.
import { runReadOnlyProcess, summarizeCommand } from '../process.js';

async function gitRefExists(workspace, config, ref) {
  const result = await runReadOnlyProcess("git", ["rev-parse", "--verify", "--quiet", ref], { cwd: workspace.path, timeout: 30000 }, config);
  return result.exitCode === 0;
}

async function detectDefaultBaseBranch(workspace, config, {currentGitBranch,configuredRemoteNames,completeGitCommand}) {
  const remotes = await runReadOnlyProcess("git", ["remote"], { cwd: workspace.path, timeout: 30000 }, config);
  if (remotes.exitCode === 0) {
    const names = configuredRemoteNames(remotes.stdout).filter((name) => /^[A-Za-z0-9._/-]{1,200}$/.test(name) && !name.startsWith("-") && !name.includes(".."));
    names.sort((left, right) => Number(right === "origin") - Number(left === "origin") || left.localeCompare(right));
    for (const remote of names) {
      const symbolic = await runReadOnlyProcess("git", ["symbolic-ref", "--quiet", `refs/remotes/${remote}/HEAD`], { cwd: workspace.path, timeout: 30000 }, config);
      const value = String(symbolic.stdout || "").trim();
      const prefix = `refs/remotes/${remote}/`;
      if (completeGitCommand(symbolic) && !symbolic.stdoutTruncated && !symbolic.stdoutSpillTruncated && value.startsWith(prefix) && value.length > prefix.length) {
        return { label: value.slice(prefix.length), revision: value, tracking: true };
      }
    }
  }
  for (const candidate of ["main", "master"]) {
    const revision = `refs/heads/${candidate}`;
    if (await gitRefExists(workspace, config, revision)) return { label: candidate, revision, tracking: false };
  }
  const branch = await currentGitBranch(workspace, config);
  return { label: branch, revision: branch, tracking: false };
}

function buildPrBodyFromFiles(changedFiles) {
  const unique = [...new Set(changedFiles)];
  return [
    "## Summary",
    "",
    `- Changes prepared from \`${unique.length}\` file(s)`,
    "",
    "## Files",
    "",
    ...unique.slice(0, 50).map((item) => `- \`${item}\``)
  ].join("\n");
}

export async function draftPr(workspace, config, args, _context, ops) {
  const {ensureGitRepo,currentGitBranch,completeGitCommand} = ops;
  await ensureGitRepo(workspace, config);
  const head = String(args.head || await currentGitBranch(workspace, config)).trim();
  const autoBase = args.base ? null : await detectDefaultBaseBranch(workspace, config, ops);
  const base = String(args.base || autoBase?.label || '').trim();
  const baseRevision = autoBase?.revision || base;
  const baseWarning = autoBase && !autoBase.tracking
    ? 'No cached remote default branch was identified; using the local base only. No remote was contacted.' : '';
  const title = String(args.title || "").trim();
  const body = String(args.body || "").trim();
  const revisions = await runReadOnlyProcess("git", ["rev-parse", "--revs-only", "--end-of-options", `${baseRevision}^{commit}`, `${head}^{commit}`], {
    cwd: workspace.path, timeout: 30000, maxOutputBytes: 4096
  }, config);
  const commits = String(revisions.stdout || "").trim().split(/\r?\n/);
  if (!completeGitCommand(revisions) || revisions.stdoutTruncated || revisions.stdoutSpillTruncated
    || commits.length !== 2 || commits.some(commit => !/^[a-f0-9]{40,64}$/i.test(commit))) {
    return {
      ok: false, workspace: workspace.alias, base, head,
      title: title || `Merge ${head} into ${base}`, body,
      changedFiles: [], changedFileCount: 0, emptyDiff: false, draftOnly: true, remoteChanged: false,
      error: autoBase?.tracking && !await gitRefExists(workspace, config, `${baseRevision}^{commit}`)
        ? `No cached commit for the remote default branch ${baseRevision}. No remote was contacted; refresh tracking refs or specify a base.`
        : 'Could not resolve both pull request references to commits.',
      ...(baseWarning ? { warning: baseWarning } : {}),
      revisions: summarizeCommand(revisions)
    };
  }
  const [baseCommit, headCommit] = commits;
  // Keep the patch and file list on the same snapshot even if either ref moves.
  const revisionRange = `${baseCommit}...${headCommit}`;
  const diff = await runReadOnlyProcess("git", ["diff", revisionRange], { cwd: workspace.path, timeout: 60000, maxOutputBytes: 2 * 1024 * 1024 }, config);
  const fileList = await runReadOnlyProcess("git", ["diff", "--name-only", "-z", revisionRange], {
    cwd: workspace.path, timeout: 60000, maxOutputBytes: 2 * 1024 * 1024, preserveOutputWhitespace: true
  }, config);
  const diffText = diff.stdout || "";
  const filesComplete = completeGitCommand(fileList) && !fileList.stdoutTruncated;
  const changedFiles = filesComplete ? [...new Set(String(fileList.stdout || "").split("\0").filter(Boolean))] : [];
  const emptyDiff = completeGitCommand(diff) && filesComplete && changedFiles.length === 0 && !diffText.trim();
  return {
    ok: completeGitCommand(diff) && filesComplete && !emptyDiff,
    workspace: workspace.alias,
    base,
    head,
    title: title || `Merge ${head} into ${base}`,
    body: body || buildPrBodyFromFiles(changedFiles),
    changedFiles,
    changedFileCount: changedFiles.length,
    emptyDiff,
    draftOnly: true,
    remoteChanged: false,
    ...(emptyDiff || baseWarning ? { warning: [baseWarning, emptyDiff ? `No diff between ${base} and ${head}; refusing to draft an empty pull request.` : ''].filter(Boolean).join(' ') } : {}),
    diff: summarizeCommand(diff),
    ...(!filesComplete ? { error: 'Could not read the complete changed-file list.', fileList: summarizeCommand(fileList) } : {})
  };
}

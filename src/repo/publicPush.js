// Stock-only action. Canonical Linux packages replace this file, not the shared Git runner.
import { runReadOnlyProcess, runProcess, summarizeCommand } from '../process.js';

function safeRemoteName(value) {
  const name = String(value || "").trim();
  if (!/^[A-Za-z0-9._/-]{1,200}$/.test(name) || name.startsWith("-") || name.includes("..")) {
    throw new Error(`Git remote name is not safe to use: ${name || "(empty)"}.`);
  }
  return name;
}

function hasControlCharacters(value) {
  return Array.from(String(value || "")).some(character => {
    const code = character.charCodeAt(0);
    return code < 0x20 || code === 0x7f;
  });
}

function assertSafeRemoteUrl(remote, url) {
  const value = String(url || "").trim();
  if (!value || value.startsWith("-") || hasControlCharacters(value)) {
    throw new Error(`Git remote '${remote}' has an invalid push URL.`);
  }
  if (/^[A-Za-z][A-Za-z0-9+.-]*::/.test(value)) {
    throw new Error(`Git remote '${remote}' uses an unsafe Git remote-helper transport. Configure a standard Git URL before publishing.`);
  }
}

async function resolvePublishRemote(workspace, config, requestedRemote, context, ops) {
  const {gitOperationOptions, configuredRemoteNames, completeGitCommand} = ops;
  const remote = safeRemoteName(requestedRemote || "origin");
  const listed = await runReadOnlyProcess("git", ["remote"], { cwd: workspace.path, ...gitOperationOptions(context, 30000) }, config);
  if (!completeGitCommand(listed) || listed.stdoutTruncated || listed.stdoutSpillTruncated) throw new Error(`Could not read configured Git remotes: ${listed.stderr || listed.stdout || listed.exitCode}`);
  const configured = configuredRemoteNames(listed.stdout);
  if (!configured.includes(remote)) {
    throw new Error(`Git remote '${remote}' is not configured in this repository. Available remotes: ${configured.join(", ") || "none"}.`);
  }
  const urls = await runReadOnlyProcess("git", ["remote", "get-url", "--push", "--all", remote], { cwd: workspace.path, ...gitOperationOptions(context, 30000) }, config);
  if (!completeGitCommand(urls) || urls.stdoutTruncated || urls.stdoutSpillTruncated) throw new Error(`Could not read push URL for Git remote '${remote}': ${urls.stderr || urls.stdout || urls.exitCode}`);
  const pushUrls = configuredRemoteNames(urls.stdout);
  if (!pushUrls.length) throw new Error(`Git remote '${remote}' has no push URL configured.`);
  for (const url of pushUrls) assertSafeRemoteUrl(remote, url);
  return remote;
}

// A branch name, not a refspec. Rejects deletes (":main"), force pushes
// ("+HEAD:main"), option-looking values, and git's own invalid-ref forms.
function assertPlainBranchName(branch) {
  if (branch.includes(":")) {
    throw new Error(`relai_publish action "push" expects a branch name, not a refspec: ${branch}`);
  }
  if (branch.startsWith("+") || branch.startsWith("-")) {
    throw new Error(`relai_publish action "push" branch must not start with '+' or '-': ${branch}`);
  }
  if (/[\s~^?*[\\]/.test(branch) || branch.includes("..") || branch.includes("@{") || branch.endsWith(".lock") || branch.endsWith("/")) {
    throw new Error(`relai_publish action "push" branch name is not a valid ref: ${branch}`);
  }
}

async function resolveGitPushTarget(workspace, config, args, context, ops) {
  const {ensureGitRepo, currentGitBranch, resolveCommitHead} = ops;
  await ensureGitRepo(workspace, config, context);
  const remote = await resolvePublishRemote(workspace, config, args.remote || "origin", context, ops);
  const branch = String(args.branch || await currentGitBranch(workspace, config, context)).trim();
  if (!branch) throw new Error('relai_publish action "push" could not determine the branch to push.');
  // git push treats this argument as a refspec: ":main" deletes the remote branch and
  // "+HEAD:main" force-pushes over it. Accept a plain branch name only.
  assertPlainBranchName(branch);
  const head = await resolveCommitHead(workspace, config, context);
  if (!head) throw new Error('relai_publish action "push" could not resolve the current HEAD commit.');
  return {
    workspace: workspace.alias,
    remote,
    branch,
    head,
    setUpstream: Boolean(args.setUpstream)
  };
}

export async function pushBranch(workspace, config, args, context, ops) {
  const {gitOperationOptions, clampNumber, completeGitCommand} = ops;
  const target = await resolveGitPushTarget(workspace, config, args, context, ops);
  const { remote, branch, setUpstream } = target;
  const dryRun = Boolean(args.dryRun);
  const pushArgs = ["push", ...(dryRun ? ["--dry-run"] : []), ...(setUpstream ? ["--set-upstream"] : []), remote, branch];
  const push = await runProcess("git", pushArgs, {
    cwd: workspace.path,
    ...gitOperationOptions(context, clampNumber(args.timeoutMs, 1000, 240000, 120000)),
    inheritCredentials: true
  }, config);
  return { ok: completeGitCommand(push), workspace: workspace.alias, remote, branch, dryRun, setUpstream, push: summarizeCommand(push) };
}

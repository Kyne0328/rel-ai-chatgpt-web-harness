import { spawnSync } from 'node:child_process';
import * as fs from "node:fs";
import * as path from "node:path";
import { publicConfigSummary, resolveWorkspace } from "./config.js";
import { runProcess, summarizeCommand } from "./process.js";
import { discoverCommands } from "./commandDiscovery.js";
import { projectCheckHintKeys } from "./bridge/snapshotProjection.js";
import { packageMetadata as pkg, packageRoot } from './packageMetadata.js';
import { getVersion } from "./version.js";
import { resolveGitExecutable } from "./gitExecutable.js";

function releaseReadiness(config, args = {}) {
  const findings = [];
  const summary = publicConfigSummary(config);
  const workspaces = Object.keys(config.workspaces || {});

  checkFile(findings, "package.json", path.join(projectRoot(), "package.json"), "error");
  checkFile(findings, "README.md", path.join(projectRoot(), "README.md"), "warning");
  checkFile(findings, ".gitattributes", path.join(projectRoot(), ".gitattributes"), "warning");
  checkFile(findings, ".editorconfig", path.join(projectRoot(), ".editorconfig"), "warning");
  checkDir(findings, "stateDir", config.stateDir, "error");

  if (workspaces.length === 0) {
    findings.push(finding("warning", "no_workspaces", "No workspaces are configured yet."));
  }
  if (!process.env.REL_AI_MCP_TOKEN && args.requireHttpToken !== false) {
    findings.push(finding("warning", "missing_http_token_env", "REL_AI_MCP_TOKEN is not set in the current environment. Set it before exposing bearer-auth endpoints."));
  }
  const commandChecks = checkCommandAvailability(["git", "node"], findings);
  const score = scoreFindings(findings);
  const minimumReadinessScore = config.release && Number.isFinite(Number(config.release.minimumReadinessScore))
    ? Number(config.release.minimumReadinessScore)
    : 80;
  return {
    ok: !findings.some((item) => item.severity === "error"),
    score,
    minimumReadinessScore,
    meetsMinimum: score >= minimumReadinessScore,
    rating: readinessRating(score),
    generatedAt: new Date().toISOString(),
    package: { name: pkg.name, version: getVersion(), node: process.version },
    config: summary,
    commandChecks,
    workspaces: workspaces.map((alias) => workspaceBrief(config, alias)),
    findings,
    nextActions: nextActions(findings)
  };
}

async function workspacePreflight(config, args = {}) {
  const workspace = resolveWorkspace(config, args.workspace);
  const findings = [];
  const checks = [];
  const root = workspace.path;

  checks.push(
    checkWorkspaceFile(findings, root, ".gitattributes", "warning", "Add .gitattributes to stop LF/CRLF churn."),
    checkWorkspaceFile(findings, root, ".editorconfig", "info", "Add .editorconfig to keep editor defaults consistent."),
    checkWorkspaceFile(findings, root, "package.json", "info", "No package.json found; this may be fine for non-Node repos.")
  );

  const gitDir = await runProcess("git", ["rev-parse", "--git-dir"], { cwd: root, shell: false }, config);
  checks.push({ name: "git_repository", ok: gitDir.exitCode === 0, command: "git rev-parse --git-dir", result: summarizeCommand(gitDir) });
  if (gitDir.exitCode === 0) {
    const branch = await runProcess("git", ["branch", "--show-current"], { cwd: root, shell: false }, config);
    const branchName = (branch.stdout || "").trim();
    checks.push({ name: "current_branch", ok: branch.exitCode === 0, branch: branchName, result: summarizeCommand(branch) });

    const statusResult = await runProcess("git", ["status", "--short"], { cwd: root, shell: false }, config);
    const status = summarizeCommand(statusResult);
    checks.push({ name: "git_status", ok: statusResult.exitCode === 0, dirty: Boolean(statusResult.stdout?.trim()), status });
    if (statusResult.stdout?.trim() && args.requireClean !== false) {
      findings.push(finding("warning", "dirty_worktree", "Workspace has uncommitted changes. Review relai_changes with action 'diff' before editing."));
    }
  }

  const discoveredCommands = discoverCommands(workspace.path);

  return {
    ok: !findings.some((item) => item.severity === "error"),
    score: scoreFindings(findings),
    workspace: workspace.alias,
    path: workspace.path,
    generatedAt: new Date().toISOString(),
    discoveredCommandKeys: Object.keys(discoveredCommands).sort((a, b) => a.localeCompare(b)),
    discoveredTestCommandKeys: projectCheckHintKeys(discoveredCommands),
    checks,
    findings,
    nextActions: nextActions(findings)
  };
}

function projectRoot() {
  return packageRoot;
}

function checkDir(findings, label, dir, severity) {
  if (!dir) {
    findings.push(finding(severity, `${label}_missing`, `${label} is not configured.`));
    return false;
  }
  try {
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    return true;
  } catch (error) {
    findings.push(finding(severity, `${label}_unavailable`, `${label} is unavailable: ${error.message}`));
    return false;
  }
}

function checkFile(findings, label, file, severity) {
  if (!fs.existsSync(file)) {
    findings.push(finding(severity, `${label.replace(/[^a-z0-9]/gi, "_").toLowerCase()}_missing`, `${label} is missing at ${file}.`));
    return false;
  }
  return true;
}

function checkWorkspaceFile(findings, root, relative, severity, message) {
  const file = path.join(root, relative);
  const ok = fs.existsSync(file);
  if (!ok) findings.push(finding(severity, `${relative.replace(/[^a-z0-9]/gi, "_").toLowerCase()}_missing`, message));
  return { name: relative, ok, path: file };
}

function checkCommandAvailability(commands, findings) {
  return commands.map((command) => {
    const result = commandExists(command);
    if (!result.ok) findings.push(finding(command === "git" || command === "node" ? "error" : "warning", `${command}_missing`, `${command} was not found on PATH.`));
    return result;
  });
}

// PATH lookups don't change over a process's life, but releaseReadiness runs on
// every dashboard poll. Memoize so we spawn `where git`/`where node` once, not
// several times a second per connected tab.
const _commandExistsCache = new Map();
function commandExists(command) {
  if (_commandExistsCache.has(command)) return _commandExistsCache.get(command);
  const isWindows = process.platform === "win32";
  if (command === 'git') {
    const executable = resolveGitExecutable();
    const result = { command, ok: Boolean(executable), path: executable };
    _commandExistsCache.set(command, result);
    return result;
  }
  if (command === 'node') {
    const result = { command, ok: Boolean(process.execPath), path: process.execPath };
    _commandExistsCache.set(command, result);
    return result;
  }
  const lookup = isWindows ? "where" : "which";
  let result;
  try {
    const child = spawnSync(lookup, [command], { shell: false, encoding: "utf8" });
    result = { command, ok: child.status === 0, path: (child.stdout || "").trim().split(/\r?\n/)[0] || "" };
  } catch (error) {
    result = { command, ok: false, error: error.message };
  }
  _commandExistsCache.set(command, result);
  return result;
}

function workspaceBrief(config, alias) {
  try {
    const workspace = resolveWorkspace(config, alias);
    return {
      alias,
      ok: true,
      path: workspace.path
    };
  } catch (error) {
    return { alias, ok: false, error: error.message };
  }
}

function scoreFindings(findings) {
  let score = 100;
  for (const item of findings) {
    if (item.severity === "error") score -= 30;
    else if (item.severity === "warning") score -= 10;
    else if (item.severity === "info") score -= 2;
  }
  return Math.max(0, Math.min(100, score));
}

function readinessRating(score) {
  if (score >= 90) return "ready";
  if (score >= 70) return "usable_with_warnings";
  if (score >= 40) return "needs_work";
  return "not_ready";
}

function nextActions(findings) {
  const actions = [];
  for (const item of findings.slice(0, 20)) {
    if (item.code === "missing_http_token_env") actions.push("Set REL_AI_MCP_TOKEN when starting the local HTTP service manually. The desktop app manages this local credential automatically; ChatGPT should connect through the Secure MCP Tunnel with Authentication set to No authentication.");
    else if (item.code === "no_workspaces") actions.push("Run npm run workspace:add -- <alias> <absolute-project-path>.");
    else if (item.code === "dirty_worktree") actions.push("Commit/stash local changes or review relai_changes with action 'diff' before further edits.");
    else if (item.code?.includes("gitattributes")) actions.push("Run relai-mcp-config doctor --fix <workspace-path> to add .gitattributes/.editorconfig.");
  }
  return [...new Set(actions)];
}

function finding(severity, code, message, extra = {}) {
  return { severity, code, message, ...extra };
}

export { releaseReadiness, workspacePreflight };

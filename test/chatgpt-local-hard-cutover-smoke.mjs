import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { getOperationDefinitions } from '../src/tools/actionCatalog.js';
import { OPERATION_ID_VALUES } from '../src/tools/operationIds.js';
import { getToolSurfaceManifest } from '../src/tools/schema.js';
import { startMcpClient, structuredContentOf, MCP_VERSION } from './helpers/mcp-client.mjs';
import { activeMcpToolCount } from './helpers/tool-surface.mjs';

const removedTools = [
  'relai_begin_work', 'relai_repo_snapshot', 'relai_code_inspect',
  'relai_process_start', 'relai_process_read', 'relai_process_write', 'relai_process_stop', 'relai_process_list',
  'relai_semantic_search', 'relai_diagnostics_run', 'relai_run_checks', 'relai_http_probe',
  'relai_diff', 'relai_restore_paths', 'relai_reset_workspace', 'relai_status',
  'relai_git_commit', 'relai_git_push', 'relai_git_draft_pr',
  'relai_tidy_plan', 'relai_tidy_run', 'relai_cancel_work', 'relai_finish_work',
  'relai_worktree_create', 'relai_worktree_list', 'relai_worktree_remove',
  'relai_app_task'
];

const manifest = getToolSurfaceManifest({ workspaces: {} });
assert.equal(Object.hasOwn(manifest, 'compatibilityAliases'), false, 'hard cutover must not expose a compatibility alias map');
assert.equal(Object.hasOwn(manifest, 'migration'), false, 'hard cutover must not expose a migration route');
assert.ok(manifest.tools.flatMap(tool => tool.actions || []).every(action => !Object.hasOwn(action, 'operation')),
  'public discovery must not expose internal operation IDs');
assert.deepEqual(getOperationDefinitions().map(item => item.name).sort(), [...OPERATION_ID_VALUES].sort());
assert.ok(getOperationDefinitions().every(item => !item.name.startsWith('relai_')),
  'internal operation IDs must be distinct from public MCP names');

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-hard-cutover-'));
let client;
try {
  // Use the real server from this checkout, but don't spend the check's
  // operation deadline fingerprinting the checkout and its build outputs.
  const workspace = path.join(temp, 'repo');
  const home = path.join(temp, 'home');
  const gitConfig = path.join(home, 'gitconfig');
  fs.mkdirSync(workspace, { mode: 0o700 });
  fs.mkdirSync(home, { mode: 0o700 });
  fs.writeFileSync(gitConfig, '', { flag: 'wx', mode: 0o600 });
  const env = {
    ...Object.fromEntries(Object.keys(process.env).filter(key => /^GIT_/i.test(key)).map(key => [key, undefined])),
    HOME: home, USERPROFILE: home, XDG_CONFIG_HOME: home,
    GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: gitConfig, GIT_ALLOW_PROTOCOL: '', GIT_TERMINAL_PROMPT: '0'
  };
  const git = (...args) => execFileSync('git', args, {
    cwd: workspace, stdio: 'pipe', timeout: 5_000,
    env: { ...process.env, ...env, GIT_AUTHOR_DATE: '2000-01-01T00:00:00Z', GIT_COMMITTER_DATE: '2000-01-01T00:00:00Z' }
  });
  git('init', '--quiet', '--initial-branch=main', '--template=');
  fs.writeFileSync(path.join(workspace, 'fixture.txt'), 'Hard-cutover Git fixture.\n', { flag: 'wx', mode: 0o600 });
  git('add', '--', 'fixture.txt');
  git('-c', 'user.name=RelAI Test', '-c', 'user.email=relai@example.invalid',
    'commit', '--quiet', '--no-gpg-sign', '-m', 'Seed hard-cutover fixture');

  const configPath = path.join(temp, 'config.json');
  fs.writeFileSync(configPath, JSON.stringify({
    version: 2,
    stateDir: path.join(temp, 'state'),
    workspaces: { repo: { path: workspace } }
  }, null, 2), { mode: 0o600 });
  client = startMcpClient({ root, configPath, env, timeoutMs: 15_000 });
  client.initialize(1);
  const discovery = await client.waitFor(1);
  assert.ok(discovery.result?.supportedVersions?.includes(MCP_VERSION));

  client.send(2, 'tools/list');
  const listed = await client.waitFor(2);
  assert.equal(listed.result?.tools?.length, activeMcpToolCount);
  assert.deepEqual(listed.result.tools.filter(tool => tool.name.startsWith('relai_app_')).map(tool => tool.name), []);
  const listedByName = new Map(listed.result.tools.map(tool => [tool.name, tool]));
  for (const tool of listed.result.tools.filter(tool => getToolSurfaceManifest({ workspaces: {} }).tools.some(item => item.name === tool.name))) {
    assert.equal(tool._meta?.ui, undefined, `${tool.name} must keep the stdio model surface UI-free`);
    assert.equal(tool._meta?.['openai/outputTemplate'], undefined, `${tool.name} must not auto-mount an MCP App`);
  }
  assert.equal(listedByName.has('relai_approval'), false);
  assert.ok(listed.result.tools.every(tool => tool.outputSchema));
  assert.ok(removedTools.every(name => listed.result.tools.every(tool => tool.name !== name)));

  let requestId = 10;
  for (const removed of removedTools) {
    client.call(requestId, removed, { workspace: 'repo' });
    const response = await client.waitFor(requestId);
    assert.equal(response.error?.code, -32602);
    assert.match(response.error?.message || '', /not found/i);
    requestId += 1;
  }

  client.call(requestId, 'relai_work', { action: 'status', workspace: 'repo' });
  const status = structuredContentOf(await client.waitFor(requestId));
  assert.equal(status.ok, true);
  assert.equal(Object.hasOwn(status.toolSurface || {}, 'compatibilityAliases'), false);
  requestId += 1;

  client.call(requestId, 'relai_work', { mode: 'normal', action: 'begin', workspace: 'repo' });
  const task = structuredContentOf(await client.waitFor(requestId));
  requestId += 1;

  client.call(requestId, 'relai_validate', {
    action: 'checks', workspace: 'repo', work_id: task.work_id, check: 'node -e "process.exit(1)"', timeoutMs: 5_000
  });
  const failedCheck = await client.waitFor(requestId);
  assert.equal(failedCheck.result.isError, true);
  assert.equal(failedCheck.result.structuredContent.ok, false);
  const check = failedCheck.result.structuredContent;
  if (!Array.isArray(check.results) || check.results[0] == null) {
    // Report only fixed categories, never the error message, IDs, or command output.
    const category = (value, allowed) => value == null ? 'absent' : allowed.includes(value) ? value : 'other';
    const flag = value => typeof value === 'boolean' ? value : null;
    const timeline = check.timeline ?? check.errorDetails?.timeline;
    assert.fail('Missing failed validation command result: ' + JSON.stringify({
      results: Array.isArray(check.results) ? (check.results.length ? 'missing-first' : 'empty')
        : check.results == null ? 'absent' : 'invalid',
      workIdPresent: typeof task.work_id === 'string' && task.work_id.length > 0,
      code: category(check.errorCode ?? check.errorDetails?.code ?? timeline?.errorCode, [
        'AUTHORIZATION_DENIED', 'INVALID_TOOL_ARGUMENTS', 'INVALID_TASK_STATE', 'TASK_NOT_FOUND',
        'TASK_ID_REQUIRED', 'TASK_HISTORY_UNAVAILABLE', 'TASK_HISTORY_WRITE_CONFLICT', 'TASK_SCOPE_CONFLICT',
        'TASK_OWNERSHIP_MISMATCH', 'TASK_INTEGRITY_STATE_MISSING', 'TASK_INTEGRITY_PERSISTENCE_FAILED',
        'TASK_WORKSPACE_UNAVAILABLE', 'TASK_WORKSPACE_ROOT_CHANGED', 'WORKSPACE_IDENTITY_BUSY',
        'WORKSPACE_MUTATION_BLOCKED', 'WORKSPACE_MUTATION_TIMEOUT', 'WORKSPACE_OPERATION_ABORTED',
        'WORKSPACE_OPERATION_QUEUE_TIMEOUT', 'FALLBACK_PERSISTENCE_FAILED', 'ERR_SQLITE_ERROR', 'SQLITE_BUSY',
        'HOST_RESOURCE_ABORTED', 'HOST_RESOURCE_QUEUE_FULL', 'HOST_RESOURCE_QUEUE_TIMEOUT', 'PROCESS_SETUP_FAILED',
        'TASK_ATTRIBUTION_REQUIRED', 'TASK_HISTORY_HANDOFF_UNAVAILABLE', 'TASK_PLAN_REQUIRED', 'TRANSPORT_INTERRUPTED',
        'TIMEOUT', 'CANCELLED', 'ABORT_ERR', 'ENOENT', 'EAGAIN', 'ENOMEM', 'EMFILE', 'ENFILE', 'ENOSPC'
      ]),
      phase: category(timeline?.phase, ['accepted', 'queued', 'admitted', 'preparing', 'running', 'host-queued',
        'spawned', 'exited', 'draining-output', 'drained', 'reconciling', 'persisting', 'result-ready', 'delivered']),
      deadline: category(check.deadlineKind ?? timeline?.deadlineKind, ['admission', 'operation']),
      executed: flag(check.executed ?? timeline?.executed), retryable: flag(check.retryable),
      timedOut: flag(check.timedOut), cancelled: flag(check.cancelled)
    }));
  }
  assert.equal(failedCheck.result.structuredContent.results[0].exitCode, 1);

  console.log('Hard cutover exposes only the current canonical public tool surface and canonical internal operation IDs.');
} finally {
  await client?.close();
  fs.rmSync(temp, { recursive: true, force: true });
}

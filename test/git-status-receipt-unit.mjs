import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { GIT_EXECUTABLE } from './helpers/git-executable.mjs';
import { startMcpClient, structuredContentOf } from './helpers/mcp-client.mjs';
import { createHttpMcpSession } from './helpers/http-mcp.mjs';
import { startHttpTestServer, stopHttpTestServer } from './helpers/http-test-server.mjs';
import { formatGitStatusReceipt, gitStatusReceiptBudget, makeGitStatusReceipt } from '../src/repo/gitStatusReceipt.js';

function previousReceipt(parts, cap, newline, label) {
  const text = parts.map(part => newline ? part + '\n' : part).join('');
  const bytes = Buffer.from(text, 'utf8');
  return bytes.length <= cap ? text : bytes.subarray(0, cap).toString('utf8').replace(/\uFFFD+$/u, '')
    + `\n[rel-ai-mcp ${label} truncated at ${cap} bytes]`;
}

for (const [parts, cap] of [
  [[], 1000],
  [['## HEAD (no branch)', 'R  old -> café'], 1000],
  [['a'.repeat(999)], 1000],
  [['a'.repeat(1000)], 1000.5],
  [['a'.repeat(999)+'雪'], 1000.75],
  [['a'.repeat(994)+'�😀'], 1000],
  [['a'.repeat(11)+'�'.repeat(3600)+'z'], 10300.25],
  [['## branch', 'first', '雪'.repeat(333), '\ud800'], 1001],
  [['plain \ud800'], 1000]
]) {
  for (const newline of [false, true]) {
    const label = newline ? 'git status' : 'git status stderr';
    assert.equal(formatGitStatusReceipt(parts, cap, newline, label), previousReceipt(parts, cap, newline, label));
  }
}
assert.equal(gitStatusReceiptBudget(undefined), 1024 * 1024);
assert.equal(gitStatusReceiptBudget(Infinity), 1024 * 1024);

const blank = { branchRaw: '', branch: null, aheadBehind: null, unborn: false, entries: [],
  sessionTouched: ['rename-new', 'rename-old'], sessionChanged: ['rename-new', 'another'],
  baselineChanged: ['baseline'], untrackedSession: ['another', 'rename-new'], untrackedBaseline: [] };
const layout = makeGitStatusReceipt({ workspace: { alias: 'fixture' }, parsed: { repositoryHead: '' },
  ownership: blank, maxBytes: 1000, taskScoped: true, statusError: '' });
assert.deepEqual(Object.keys(layout), [
  'ok', 'workspace', 'branch', 'aheadBehind', 'unborn', 'repositoryHead', 'status', 'statusEntries',
  'changedFiles', 'untrackedFiles', 'sessionChangedFiles', 'baselineChangedFiles', 'untrackedSessionFiles', 'untrackedBaselineFiles'
]);
assert.equal(layout.repositoryHead, '');
assert.equal(layout.status, '');
assert.deepEqual(layout.sessionChangedFiles, blank.sessionTouched);
assert.deepEqual(layout.untrackedSessionFiles, ['rename-new']);
const error = makeGitStatusReceipt({ workspace: { alias: 'fixture' }, parsed: {},
  ownership: { ...blank, baselineSource: 'session' }, maxBytes: 1000.5, taskScoped: false, statusError: '雪'.repeat(340) });
assert.equal(error.ok, false);
assert.equal(error.stderr, previousReceipt(['雪'.repeat(340)], 1000.5, false, 'git status stderr'));
assert.equal(error.baselineSource, 'session');
assert.equal(error.repositoryHead, undefined);

const root = path.resolve(import.meta.dirname, '..');
const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-git-status-receipt-'));
const stateDir = path.join(fixture, 'state'), configPath = path.join(fixture, 'config.json');
const project = path.join(fixture, 'project');
const env = { HOME: fixture, USERPROFILE: fixture, XDG_CONFIG_HOME: fixture, REL_AI_MCP_STATE_DIR: stateDir };
let client, server;
try {
  // A disposable unborn fixture. Both real status calls must remain read-only
  // and no commands beyond the existing status path run on the user repo.
  fs.mkdirSync(project);
  execFileSync(GIT_EXECUTABLE, ['init', '-q', '--initial-branch=receipt'], {
    cwd: project, env: { ...process.env, ...env, GIT_CONFIG_NOSYSTEM: '1' }, stdio: 'pipe'
  });
  const names = Array.from({length:17}, (_, i) => String(i).padStart(2, '0') + '-' + '雪'.repeat(32) + '.txt');
  for (const name of names) fs.writeFileSync(path.join(project, name), 'synthetic file');
  const gitState = () => ['HEAD', 'config'].map(name => fs.readFileSync(path.join(project, '.git', name)));
  const before = gitState();
  const lines = ['## No commits yet on receipt', ...names.map(name => '?? ' + name)];
  const hostPrefix = Buffer.byteLength(lines.slice(0, 13).join('\n') + '\n?? 12-', 'utf8');
  const cap = hostPrefix + 1.5;
  const expected = previousReceipt(lines, cap, true, 'git status');
  assert(cap >= 1000 && Buffer.byteLength(lines.join('\n'), 'utf8') > cap);
  fs.writeFileSync(configPath, JSON.stringify({ version: 7, stateDir,
    telemetry: { usageReportingEnabled: false, diagnosticsEnabled: false, endpoint: '' },
    workspaces: { fixture: { path: project } } }));
  const args = { action: 'status', workspace: 'fixture', detail: 'full', maxBytes: cap, maxResponseBytes: 512 * 1024 };
  client = startMcpClient({ root, configPath, env, timeoutMs: 20_000 });
  client.initialize(1); await client.waitFor(1);
  client.call(2, 'relai_work', args);
  const stdout = structuredContentOf(await client.waitFor(2));
  assert(stdout.workspace?.repository, JSON.stringify(stdout.workspace));
  const stdio = stdout.workspace.repository;
  assert.equal(stdio.ok, true);
  assert.equal(stdio.branch, 'receipt');
  assert.equal(stdio.unborn, true);
  assert.equal(stdio.repositoryHead, '');
  assert.equal(stdio.status, expected);
  assert.deepEqual(stdio.changedFiles, names);
  assert.deepEqual(stdio.untrackedFiles, names);
  assert.equal(stdio.statusEntries.length, names.length);

  const token = 'synthetic-git-status-receipt-token';
  server = await startHttpTestServer({ root, configPath, stateDir, token, env });
  const ses = await createHttpMcpSession(server.base, { token });
  const http = await ses.request('tools/call', { name: 'relai_work', arguments: args });
  assert.equal(http.response.status, 200);
  const compact = structuredContentOf(http.body).workspace.repository;
  assert.equal(compact.status, expected);
  assert.equal(compact.unborn, true);
  assert.deepEqual(compact.changedFiles, names);
  assert.equal(compact.statusEntries, undefined);
  assert.deepEqual(gitState(), before);
  assert.equal(fs.existsSync(path.join(project, '.git', 'index')), false);
} finally {
  await stopHttpTestServer(server?.child);
  await client?.closeGracefully();
  fs.rmSync(fixture, { recursive: true, force: true });
}
console.log('Canonical Git status receipt passed ordinary stdio and authenticated HTTP with no Git-state writes.');

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { MCP_AUTH_MODE } from '../src/contracts/mcp.ts';
import { createLocalMcpAuthorization } from '../src/core/mcp-runtime.ts';
import { createHttpPrincipal, principalFingerprint } from '../src/mcp/principal.ts';
import { projectProcessPositions } from '../src/bridge/processListProjection.js';
import { startMcpClient, structuredContentOf } from './helpers/mcp-client.mjs';
import { createHttpMcpSession } from './helpers/http-mcp.mjs';
import { startHttpTestServer, stopHttpTestServer } from './helpers/http-test-server.mjs';

const stamp = n => new Date(1700000000000 + n).toISOString();
const observed = (status, startedAt, endedAt) => ({ status, startedAt, endedAt });
const malformed = [
  observed('running', stamp(100)), observed('orphaned', 'unavailable'),
  observed('running', stamp(400)), observed('stopped', stamp(500), stamp(600)),
  observed('stopping', stamp(200))
];
const selected = [0, 1, 2, 4];
assert.deepEqual(projectProcessPositions(malformed, { limit: 3 }),
  selected.sort((a, b) => Date.parse(malformed[b].startedAt) - Date.parse(malformed[a].startedAt)).slice(0, 3));
assert.deepEqual(projectProcessPositions(malformed, { status: 'stopped' }), [3]);
assert.deepEqual(projectProcessPositions(malformed, { status: 'Orphaned' }), []);
assert.deepEqual(projectProcessPositions(malformed, { status: 'running', limit: 1 }), [2]);
assert.deepEqual(projectProcessPositions([
  observed('exited', stamp(500), stamp(500)), observed('failed', stamp(100), stamp(700)),
  observed('stopped', stamp(550), stamp(700)), observed('orphaned', 'unavailable')
], { terminalOnly: true }), [1, 2, 0]);
const large = Array.from({ length: 5010 }, () => observed('stopping', stamp(100)));
large[5009] = observed('running', stamp(800));
assert.deepEqual(projectProcessPositions(large, { limit: 2.9 }), [5009, 0]);
assert.deepEqual(projectProcessPositions([], {}), []);

const root = path.resolve(import.meta.dirname, '..');
const base = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-stock-process-list-'));
const workspaces = Object.fromEntries(['fixture', 'other', 'empty'].map(alias => {
  const dir = path.join(base, alias);
  fs.mkdirSync(dir);
  return [alias, { path: dir, commands: {}, testCommands: {} }];
}));
const configPath = path.join(base, 'config.json');
fs.writeFileSync(configPath, JSON.stringify({
  version: 7, telemetry: { usageReportingEnabled: false, diagnosticsEnabled: false, endpoint: '' }, workspaces
}));
const token = 'synthetic-local-list-test-token';
const auth = createLocalMcpAuthorization(MCP_AUTH_MODE.STATIC_BEARER, 'secure-tunnel');
const httpOwner = principalFingerprint(createHttpPrincipal(auth.authInfo, auth.authMode));
const id = n => 'proc_' + String(n).padStart(24, '0');
const stdioState = path.join(base, 'stdio');
const httpState = path.join(base, 'http');

function seed(state, principalKey) {
  const time = Date.now();
  const startedAt = n => new Date(time - (3 - n)*1000).toISOString();
  const status = [
    [1, 'fixture', 'orphaned', startedAt(0)],
    [2, 'fixture', 'orphaned', startedAt(0)],
    [3, 'fixture', 'orphaned', startedAt(1)],
    [4, 'fixture', 'stopped', startedAt(0), startedAt(2)],
    [5, 'other', 'orphaned', startedAt(2)],
    [6, 'fixture', 'orphaned', startedAt(2), '', 'synthetic-unrelated-principal'],
    [7, 'fixture', 'orphaned', 'malformed historical timestamp']
  ];
  const processes = path.join(state, 'processes');
  fs.mkdirSync(processes, { recursive: true, mode: 0o700 });
  for (const [n, alias, phase, started, ended, principal = principalKey] of status) {
    const processId = id(n), dir = path.join(processes, processId);
    fs.mkdirSync(dir, { mode: 0o700 });
    fs.writeFileSync(path.join(dir, 'metadata.json'), JSON.stringify({
      schemaVersion: 4, runtimeId: 'disposable-prior-runtime', processId, workspaceId: alias,
      workspacePath: workspaces[alias].path, lifecycle: 'task', principalKey: principal, status: phase,
      startedAt: started, endedAt: ended || '', pid: null, label: 'inert list fixture'
    }), { mode: 0o600 });
  }
  const active = new Set([id(1), id(2), id(3), id(7)]);
  return fs.readdirSync(processes).filter(name => active.has(name)).map(name => ({
    name, time: Date.parse(status.find(([n]) => name === id(n))[3])
  })).sort((a, b) => b.time - a.time).map(item => item.name);
}

function checkList(body, expected) {
  assert.equal(body.result?.isError, false, JSON.stringify(body));
  const result = structuredContentOf(body);
  assert.equal(result.ok, true);
  assert.equal(result.count, expected.length);
  assert.deepEqual((result.processes || []).map(row => row.processId), expected);
  assert((result.processes || []).every(row => row.pid == null));
  assert(!JSON.stringify(body).includes(id(6)));
}

let server, client;
try {
  // No managed child, log, real credential, or control action is involved.
  // An absent packaged selector fails; it does not evaluate a legacy list.
  const adapterRoot = path.join(base, 'adapter');
  const isolated = path.join(adapterRoot, 'src', 'bridge');
  fs.mkdirSync(isolated, { recursive: true });
  fs.writeFileSync(path.join(adapterRoot, 'package.json'), '{"type":"module"}');
  for (const name of ['processListProjection.js', 'packagedProjection.js']) {
    fs.copyFileSync(path.join(root, 'src', 'bridge', name), path.join(isolated, name));
  }
  const isolatedAdapter = await import(pathToFileURL(path.join(isolated, 'processListProjection.js')));
  assert.throws(() => isolatedAdapter.projectProcessPositions([], {}), /Native process list unavailable/);

  const stdioExpected = seed(stdioState, '');
  client = startMcpClient({ root, configPath, timeoutMs: 20_000,
    env: { HOME: base, USERPROFILE: base, REL_AI_MCP_STATE_DIR: stdioState } });
  client.initialize(1); await client.waitFor(1);
  client.call(2, 'relai_process', { workspace: 'fixture', action: 'list' });
  checkList(await client.waitFor(2), stdioExpected);
  client.call(3, 'relai_process', { workspace: 'fixture', action: 'list', status: 'stopped' });
  checkList(await client.waitFor(3), [id(4)]);
  client.call(4, 'relai_process', { workspace: 'empty', action: 'list' });
  checkList(await client.waitFor(4), []);

  const httpExpected = seed(httpState, httpOwner);
  server = await startHttpTestServer({ root, configPath, token, stateDir: httpState,
    env: { HOME: base, USERPROFILE: base } });
  const session = await createHttpMcpSession(server.base, { token });
  const request = args => session.request('tools/call',
    { name: 'relai_process', arguments: { action: 'list', ...args } });
  const response = await request({ workspace: 'fixture', limit: 2 });
  assert.equal(response.response.status, 200);
  checkList(response.body, httpExpected.slice(0, 2));
  checkList((await request({ workspace: 'fixture', status: 'stopped' })).body, [id(4)]);
  checkList((await request({ workspace: 'other' })).body, [id(5)]);
  checkList((await request({ workspace: 'empty' })).body, []);
  const denied = (await request({ workspace: 'no-process-grant' })).body;
  assert(denied.error || denied.result?.isError === true);
  assert(!denied.result?.structuredContent?.processes);
} finally {
  await stopHttpTestServer(server?.child);
  await client?.closeGracefully();
  fs.rmSync(base, { recursive: true, force: true });
}
console.log('Ordinary Process List stdio and authenticated loopback, scoped empty/denied, malformed timestamps and terminal history passed.');

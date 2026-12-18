import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createLocalMcpAuthorization } from '../src/core/mcp-runtime.ts';
import { MCP_AUTH_MODE } from '../src/contracts/mcp.ts';
import { createHttpPrincipal, principalFingerprint } from '../src/mcp/principal.ts';
import { retryStateDatabaseBusy } from '../src/stateDatabase.ts';
import { getTaskHistoryDir, writeSession } from '../src/taskHistoryStorage.ts';
import { createHttpMcpSession, mcpBody, mcpHeaders } from './helpers/http-mcp.mjs';
import { localHttpFetch, startHttpTestServer, stopHttpTestServer } from './helpers/http-test-server.mjs';

const root = path.join(import.meta.dirname, '..');
const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-work-history-http-'));
const stateDir = path.join(fixture, 'state'), configPath = path.join(fixture, 'config.json');
const workspace = path.join(fixture, 'workspace');
const token = randomBytes(32).toString('hex');
let server;
try {
  fs.mkdirSync(workspace, { mode:0o700 });
  fs.writeFileSync(configPath, JSON.stringify({
    version:7, stateDir, workspaces:{ history:{ path:workspace } }
  }), { mode:0o600 });
  // Seed only inert prior Work records under the actual fixture principal.
  // The status calls below must leave these exact durable payloads intact.
  const auth = createLocalMcpAuthorization(MCP_AUTH_MODE.STATIC_BEARER, 'secure-tunnel');
  const principal = principalFingerprint(createHttpPrincipal(auth.authInfo, auth.authMode));
  const now = new Date().toISOString();
  const stored = {
    workspace: 'history', principalFingerprint: principal,
    status: 'completed', completionKnown: true, endReason: 'explicit_completion',
    title: 'Synthetic completed review', startedAt: now, endedAt: now, completedAt: now,
    plan: { revision: 1, steps: [{ id: 'verified', title: 'Inspect the fixture', status: 'completed' }] }
  };
  const first = '00000000-0000-4000-8000-000000000001', second = '00000000-0000-4000-8000-000000000002';
  const directory = getTaskHistoryDir({ stateDir });
  const activityRows = Array.from({ length: 5 }, (_, i) => ({
    timestamp: now, sequence: i + 1, status: 'succeeded', summary: `Observed note ${i}`
  }));
  writeSession(directory, { ...stored, id: first, events: [
    ...activityRows,
    { timestamp: now, sequence: 6, status: 'running', summary: 'Unfinished note' },
    { timestamp: now, sequence: 7, status: 'succeeded', summary: 'Control note',
      metadata: { internalOperation: 'work.status' }, stdout: 'private test-only log' }
  ], workflowEvidence: [{ kind: 'unused workflow' }] });
  writeSession(directory, { ...stored, id: second, events: [
    { timestamp: now, status: 'running', summary: 'Unfinished note' }
  ], workflowEvidence: [{ kind: 'outside window' }, {}, { kind: 'retained workflow', commandId: 'synthetic-check' }, {}] });
  function readFixtureRows() {
    const db = new DatabaseSync(path.join(stateDir, 'durable-state.sqlite'), { readOnly: true });
    try { return db.prepare('SELECT payload FROM task_history WHERE id IN (?, ?) ORDER BY id').all(first, second); }
    finally { db.close(); }
  }
  const before = readFixtureRows();
  assert.equal(before.length, 2);
  // Seed the fixture before the server opens the same SQLite database.
  server = await startHttpTestServer({ root, configPath, stateDir, token, env:{
    HOME:fixture, USERPROFILE:fixture, XDG_CONFIG_HOME:fixture, XDG_STATE_HOME:stateDir,
    REL_AI_MCP_ISOLATED:'1', REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1'
  } });
  const publicSession = await createHttpMcpSession(server.base, { token, clientName:'Work History HTTP fixture' });
  const call = args => publicSession.request('tools/call', { name:'relai_work', arguments:{ workspace:'history', ...args } });
  const firstStatus = await call({ action: 'status', detail: 'compact', work_id: first });
  assert.equal(firstStatus.body.result?.isError, false, JSON.stringify(firstStatus.body));
  const primary = firstStatus.body.result.structuredContent.task;
  assert.deepEqual(primary.recentEvidence.map(item => item.summary), ['Observed note 2', 'Observed note 3', 'Observed note 4']);
  assert.doesNotMatch(JSON.stringify(primary), /Unfinished note|Control note|private test-only log|unused workflow/);
  const secondStatus = await call({ action: 'status', detail: 'compact', work_id: second });
  assert.equal(secondStatus.body.result?.isError, false, JSON.stringify(secondStatus.body));
  assert.deepEqual(secondStatus.body.result.structuredContent.task.recentEvidence,
    [{ kind: 'retained workflow', check: 'synthetic-check' }]);
  // The separate read-only connection may race SQLite WAL recovery.
  const after = await retryStateDatabaseBusy(readFixtureRows, {
    shouldRetry: error => error?.code === 'ERR_SQLITE_ERROR' && error.errcode === 261 // SQLITE_BUSY_RECOVERY
  });
  assert.deepEqual(after, before, 'projection must not write the admitted Work records');

  const title = 'Synthetic history task';
  const begin = await call({ action:'begin', mode:'normal', bootstrap:'none', title, objective:'Observe the fixture history.' });
  assert.equal(begin.body.result?.isError, false);
  const workId = begin.body.result.structuredContent.work_id;
  assert.match(workId, /^[a-f0-9-]{36}$/i);
  const tasks = await call({ action:'history', kind:'tasks', limit:5, maxResponseBytes:4096 });
  assert.equal(tasks.body.result?.isError, false);
  const own = tasks.body.result.structuredContent.tasks.find(row => row.work_id === workId);
  assert.equal(own?.title, title);
  assert.equal(own.workspace, 'history');
  assert(own.cursor);
  const issuerEvent = row => row.work_id === workId && row.workspace === 'history'
    && row.tool === 'work.begin' && row.status === 'succeeded';
  // Begin now returns only after its final lifecycle activity is committed.
  // Its internal operation must survive the tracker/audit merge immediately.
  const activity = await call({ action:'history', kind:'activity', taskId:workId, limit:5, maxResponseBytes:4096 });
  assert.equal(activity.body.result?.isError, false);
  const payload = activity.body.result.structuredContent;
  assert(payload.entries.some(issuerEvent));
  assert(Buffer.byteLength(JSON.stringify(payload)) <= 4096);
  const mismatched = await call({ action:'history', kind:'activity', taskId:workId, cursor:own.cursor });
  assert.equal(mismatched.body.result?.isError, true);
  assert.equal(mismatched.body.result.structuredContent.errorCode, 'INVALID_HISTORY_REQUEST');
  assert.equal(mismatched.body.result.structuredContent.entries, undefined);
  const unauthenticated = await localHttpFetch(server.base + '/mcp', { method:'POST',
    headers:mcpHeaders('tools/call', { name:'relai_work' }),
    body:mcpBody(99, 'tools/call', { name:'relai_work', arguments:{ action:'history', workspace:'history', kind:'tasks' } }) });
  assert.equal(unauthenticated.status, 401);
  console.log('Loopback MCP Work History: owned task and activity, scoped cursor, and missing bearer checked.');
} finally {
  if (server) await stopHttpTestServer(server.child);
  fs.rmSync(fixture, { recursive:true, force:true });
}

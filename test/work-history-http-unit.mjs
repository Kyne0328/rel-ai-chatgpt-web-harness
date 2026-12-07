import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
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
  server = await startHttpTestServer({ root, configPath, stateDir, token, env:{
    HOME:fixture, USERPROFILE:fixture, XDG_CONFIG_HOME:fixture, XDG_STATE_HOME:stateDir,
    REL_AI_MCP_ISOLATED:'1', REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1'
  } });
  const publicSession = await createHttpMcpSession(server.base, { token, clientName:'Work History HTTP fixture' });
  const call = args => publicSession.request('tools/call', { name:'relai_work', arguments:{ workspace:'history', ...args } });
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
  let payload;
  // HTTP fallback completes Begin before its durable activity may be observed.
  for (let i = 0; i < 10; i++) {
    const activity = await call({ action:'history', kind:'activity', taskId:workId, limit:5, maxResponseBytes:4096 });
    assert.equal(activity.body.result?.isError, false);
    payload = activity.body.result.structuredContent;
    if (payload.entries.some(issuerEvent)) break;
    await delay(200);
  }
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

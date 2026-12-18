import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { DatabaseSync } from 'node:sqlite';
import { CLIENT_CAPABILITIES_META_KEY, CLIENT_INFO_META_KEY, PROTOCOL_VERSION_META_KEY } from '@modelcontextprotocol/server';
import { MCP_VERSION } from './helpers/mcp-client.mjs';
import { readInstalledHttpShutdownFailure } from './helpers/http-test-server.mjs';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { setTimeout as delay } from 'node:timers/promises';

// A closed HTTP listener with failed private cleanup must remain distinct
// from the real held-stream timeout exercised below.
const cleanupMarker = 'RELAI_HTTP_SHUTDOWN_FAILURE=http:closed,owner:unconfirmed,ownerSteps:uiSessions|taskHistory\n';
const cleanupFacts = {http:'closed',owner:'unconfirmed',ownerSteps:['uiSessions','taskHistory']};
assert.deepEqual(readInstalledHttpShutdownFailure(cleanupMarker),cleanupFacts);
assert.deepEqual(readInstalledHttpShutdownFailure('x'.repeat(16_384) + '\n' + cleanupMarker),cleanupFacts);
assert.deepEqual(readInstalledHttpShutdownFailure('RELAI_HTTP_SHUTDOWN_FAILURE=http:close-error,owner:missing,ownerSteps:none\n'),
  {http:'close-error',owner:'missing',ownerSteps:[]});
for (const invalid of [cleanupMarker.trimEnd(), cleanupMarker + cleanupMarker, 'quoted ' + cleanupMarker,
  cleanupMarker.replace('unconfirmed','other'), cleanupMarker.replace('unconfirmed','confirmed'),
  cleanupMarker.replace('uiSessions|taskHistory','taskHistory|uiSessions'),
  cleanupMarker.replace('uiSessions|taskHistory','uiSessions|uiSessions'),
  cleanupMarker.replace('uiSessions|taskHistory','secret'), cleanupMarker.replace('uiSessions|taskHistory','none'),
  cleanupMarker.replace('\n',' extra\n'), cleanupMarker + 'x'.repeat(16_384)]) {
  assert.equal(readInstalledHttpShutdownFailure(invalid),null);
}

// Observe the real default stdio launcher on both signal and natural EOF.
if (process.platform !== 'win32') {
  await verifyStdioShutdown('SIGINT', false);
  await verifyStdioShutdown('SIGTERM', true);
}
await verifyStdioShutdown('', false);
await verifyStdioShutdown('', true);

// Windows process termination does not dispatch these POSIX signals in the child.
if (process.platform === 'win32') {
  console.log('Skipped HTTP CLI POSIX signal lifecycle on Windows.');
} else {
  await verifyShutdown('SIGINT', false);
  await verifyShutdown('SIGTERM', true);
  await verifyParentControl();
  console.log('HTTP CLI closes gracefully on POSIX and bounds an open dashboard stream.');
}

async function verifyStdioShutdown(signal, failDrain) {
  const root = path.resolve(import.meta.dirname, '..');
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-stdio-lifecycle-'));
  const home = path.join(fixture, 'home');
  const state = path.join(fixture, 'state');
  const workspace = path.join(fixture, 'workspace');
  const config = path.join(fixture, 'config.json');
  const database = path.join(state, 'durable-state.sqlite');
  const preserved = path.join(state, 'preserved.sqlite');
  for (const directory of [home, state, workspace]) fs.mkdirSync(directory, { mode: 0o700 });
  fs.writeFileSync(config, JSON.stringify({
    version: 7, stateDir: state, auditLogPath: path.join(state, 'audit.jsonl'),
    workspaces: { fixture: { path: workspace } }, telemetry: { enabled: false }
  }), { mode: 0o600 });
  const child = spawn(process.execPath, [path.join(root, 'bin/rel-ai-mcp.js')], {
    cwd: root,
    shell: false,
    stdio: ['pipe', 'pipe', 'pipe'],
    env: {
      PATH: process.env.PATH || '/usr/bin:/bin',
      HOME: home,
      USERPROFILE: home,
      REL_AI_MCP_CONFIG: config,
      REL_AI_MCP_STATE_DIR: state,
      OTEL_SDK_DISABLED: 'true'
    }
  });
  let stderr = '';
  child.stdin.on('error', () => {});
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', chunk => { stderr = (stderr + chunk).slice(-32768); });
  const closed = once(child, 'close');
  const output = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let timer;
  const limit = new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`stdio lifecycle timed out\n${stderr}`)), 12000); });
  const bounded = operation => Promise.race([operation, limit, closed.then(([code]) => {
    throw new Error(`stdio closed before a response (exit ${code})\n${stderr}`);
  })]);
  const rpc = async (id, method, params = {}) => {
    child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params: {
      ...params,
      _meta: {
        [PROTOCOL_VERSION_META_KEY]: MCP_VERSION,
        [CLIENT_INFO_META_KEY]: { name: 'relai-cli-lifecycle-test', version: '1.0.0' },
        [CLIENT_CAPABILITIES_META_KEY]: {}
      }
    } })}\n`);
    const value = await bounded(output.next());
    assert.equal(value.done, false, stderr);
    const reply = JSON.parse(value.value);
    assert.equal(reply.id, id);
    assert.equal(reply.error, undefined, stderr);
    return reply.result;
  };
  try {
    assert.ok((await rpc(1, 'server/discover')).capabilities?.tools);
    const started = await rpc(2, 'tools/call', {
      name: 'relai_work', arguments: { mode: 'normal', action: 'begin', workspace: 'fixture', bootstrap: 'none' }
    });
    assert.equal(started.isError, false, started.structuredContent?.error);
    const workId = started.structuredContent?.work_id;
    assert.match(workId, /^[0-9a-f-]{36}$/i);
    if (failDrain) {
      // Preserve the accepted Work and obstruct only this disposable database.
      if (process.platform === 'win32') {
        // Creating a directory symlink can require privileges on Windows.
        fs.renameSync(database, preserved);
        fs.mkdirSync(database, { mode: 0o700 });
      } else {
        // A background writer can recreate a vacant SQLite slot between
        // rename and mkdir. Keep the original inode and swap in the blocker
        // atomically so a fresh open always sees the database or a directory.
        const blocked = path.join(state, 'blocked');
        const next = path.join(state, 'next');
        fs.mkdirSync(blocked, { mode: 0o700 });
        fs.symlinkSync(blocked, next, 'dir');
        fs.linkSync(database, preserved);
        fs.renameSync(next, database);
        assert.ok(fs.statSync(database).isDirectory());
      }
    }
    if (signal) {
      assert.ok(child.kill(signal));
      if (failDrain) assert.ok(child.kill(signal === 'SIGTERM' ? 'SIGINT' : 'SIGTERM'));
    } else child.stdin.end();
    const [code, deliveredSignal] = await Promise.race([closed, limit]);
    assert.equal(deliveredSignal, null);
    assert.equal(code, failDrain ? 1 : 0, `stdio ${signal || 'EOF'} shutdown must report its actual drain (stderr: ${stderr})`);
    const reports = stderr.split('\n').filter(line => line.trim() === '[rel-ai-mcp] Shutdown cleanup could not be confirmed.');
    assert.equal(reports.length, failDrain ? 1 : 0, stderr);
    assert.doesNotMatch(stderr, /UnhandledPromiseRejection/);
    assert.equal((await output.next()).done, true, 'shutdown must not write a diagnostic to MCP stdout');

    const db = new DatabaseSync(failDrain ? preserved : database, { readOnly: true });
    try {
      const row = db.prepare('SELECT payload FROM task_history WHERE id = ?').get(workId);
      assert.ok(row, 'accepted Work must still be present in the original profile');
      assert.equal(JSON.parse(row.payload).workspace, 'fixture');
    } finally { db.close(); }
  } finally {
    clearTimeout(timer);
    if (child.exitCode == null && child.signalCode == null) child.kill('SIGKILL');
    await closed.catch(() => {});
    fs.rmSync(fixture, { recursive: true, force: true });
  }
}

async function verifyShutdown(signal, openStream) {
  const root = path.resolve(import.meta.dirname, '..');
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-cli-lifecycle-'));
  const home = path.join(fixture, 'home');
  const state = path.join(fixture, 'state');
  const config = path.join(fixture, 'config.json');
  for (const directory of [home, state]) fs.mkdirSync(directory, { mode: 0o700 });
  fs.writeFileSync(config, JSON.stringify({ version: 7, stateDir: state, workspaces: {} }), { mode: 0o600 });
  const token = 'cli-lifecycle-signal-test-token-0123456789';
  const child = spawn(process.execPath, [path.join(root, 'bin/rel-ai-mcp-http.js'), '--host', '127.0.0.1', '--port', '0', '--no-profile-write'], {
    cwd: root,
    shell: false,
    stdio: ['ignore', 'ignore', 'pipe'],
    env: {
      PATH: process.env.PATH || '/usr/bin:/bin',
      HOME: home,
      REL_AI_MCP_CONFIG: config,
      REL_AI_MCP_STATE_DIR: state,
      REL_AI_MCP_TOKEN: token,
      REL_AI_MCP_ISOLATED: '1',
      REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH: '1'
    }
  });
  let stderr = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', chunk => { stderr = (stderr + chunk).slice(-32768); });
  const closed = once(child, 'close');
  const controller = new AbortController();
  let timer;
  try {
    const deadline = Date.now() + 20_000;
    const ready = /HTTP server listening on http:\/\/127\.0\.0\.1:(\d+)/;
    while (Date.now() < deadline && !ready.test(stderr)) {
      if (child.exitCode != null || child.signalCode != null) throw new Error(`service exited before readiness\n${stderr}`);
      await delay(25);
    }
    const match = stderr.match(ready);
    assert.ok(match, stderr);
    if (openStream) {
      const base = 'http://127.0.0.1:' + match[1];
      const dashboard = await fetch(base + '/dashboard?token=' + encodeURIComponent(token), { signal: AbortSignal.timeout(5000) });
      const cookie = dashboard.headers.get('set-cookie')?.split(';')[0];
      assert.match(cookie, /^relai_dashboard_session=/);
      await dashboard.text();
      const stream = await fetch(base + '/events', {
        headers: { cookie },
        signal: AbortSignal.any([controller.signal, AbortSignal.timeout(15_000)])
      });
      assert.equal(stream.status, 200);
      assert.match(stream.headers.get('content-type'), /text\/event-stream/);
    }
    assert.ok(child.kill(signal));
    if (openStream) {
      await delay(30);
      assert.ok(child.kill(signal), 'duplicate stop must remain inside the owned drain');
    }
    const [code, deliveredSignal] = await Promise.race([
      closed,
      new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`service did not stop\n${stderr}`)), 8000); })
    ]);
    assert.equal(deliveredSignal, null);
    assert.equal(code, openStream ? 1 : 0, stderr);
    if (openStream) {
      assert.match(stderr, /Shutdown cleanup could not be confirmed/);
      assert.deepEqual(readInstalledHttpShutdownFailure(stderr),{http:'timeout',owner:'confirmed',ownerSteps:[]});
    } else {
      assert.doesNotMatch(stderr,/^RELAI_HTTP_SHUTDOWN_FAILURE=/m);
    }
  } finally {
    clearTimeout(timer);
    controller.abort();
    if (child.exitCode == null && child.signalCode == null) child.kill('SIGKILL');
    await closed.catch(() => {});
    fs.rmSync(fixture, { recursive: true, force: true });
  }
}

async function verifyParentControl() {
  const root = path.resolve(import.meta.dirname, '..');
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-cli-parent-control-'));
  const home = path.join(fixture, 'home');
  const state = path.join(fixture, 'state');
  const config = path.join(fixture, 'config.json');
  for (const directory of [home, state]) fs.mkdirSync(directory, { mode: 0o700 });
  fs.writeFileSync(config, JSON.stringify({ version: 7, stateDir: state, workspaces: {} }), { mode: 0o600 });
  const child = spawn(process.execPath, [path.join(root, 'bin/rel-ai-mcp-http.js'), '--host', '127.0.0.1', '--port', '0', '--no-profile-write'], {
    cwd: root,
    shell: false,
    stdio: ['pipe', 'ignore', 'pipe'],
    env: {
      PATH: process.env.PATH || '/usr/bin:/bin',
      HOME: home,
      REL_AI_MCP_CONFIG: config,
      REL_AI_MCP_STATE_DIR: state,
      REL_AI_MCP_TOKEN: 'cli-parent-control-test-token-0123456789',
      REL_AI_MCP_ISOLATED: '1',
      REL_AI_MCP_PARENT_CONTROL: '1'
    }
  });
  let stderr = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', chunk => { stderr = (stderr + chunk).slice(-32768); });
  const closed = once(child, 'close');
  try {
    const deadline = Date.now() + 20_000;
    const ready = /HTTP server listening on http:\/\/127\.0\.0\.1:(\d+)/;
    while (Date.now() < deadline && !ready.test(stderr)) {
      if (child.exitCode != null || child.signalCode != null) throw new Error(`service exited before readiness\n${stderr}`);
      await delay(25);
    }
    assert.match(stderr, ready);
    // EOF models the native parent disappearing. The private parent-controlled
    // CLI path must close the existing server without a network control route.
    child.stdin.end();
    const [code, signal] = await Promise.race([
      closed,
      new Promise((_, reject) => setTimeout(() => reject(new Error(`parent-controlled service did not stop\n${stderr}`)), 8000))
    ]);
    assert.equal(signal, null);
    assert.equal(code, 0, stderr);
  } finally {
    if (child.exitCode == null && child.signalCode == null) child.kill('SIGKILL');
    await closed.catch(() => {});
    fs.rmSync(fixture, { recursive: true, force: true });
  }
}

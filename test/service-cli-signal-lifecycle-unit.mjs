import assert from 'node:assert/strict';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { setTimeout as delay } from 'node:timers/promises';

// Windows process termination does not dispatch these POSIX signals in the child.
if (process.platform === 'win32') {
  console.log('Skipped HTTP CLI POSIX signal lifecycle on Windows.');
} else {
  await verifyShutdown('SIGINT', false);
  await verifyShutdown('SIGTERM', true);
  await verifyParentControl();
  console.log('HTTP CLI closes gracefully on POSIX and bounds an open dashboard stream.');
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
      REL_AI_MCP_ISOLATED: '1'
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
    if (openStream) assert.match(stderr, /Shutdown cleanup could not be confirmed/);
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

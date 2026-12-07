// Test a built Rust desktop lifecycle binary with two launches. Node is CI-only.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const binary = process.argv[2];
assert(process.platform === 'linux' || process.platform === 'win32');
assert(binary && path.isAbsolute(binary) && process.argv.length === 3,
  'usage: smoke-native-desktop-lifecycle ABSOLUTE_LIFECYCLE_SMOKE_EXECUTABLE');
assert(fs.lstatSync(binary).isFile());
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-native-single-instance-'));
const children = [];
const hidden = 'RELAI_NATIVE_SINGLE_INSTANCE_HIDDEN';
const restored = 'RELAI_NATIVE_SINGLE_INSTANCE_RESTORED';

try {
  const runtime = path.join(root, 'runtime');
  const secondCwd = path.join(root, 'untrusted-launch-directory');
  fs.mkdirSync(runtime, { mode: 0o700 });
  fs.mkdirSync(secondCwd);
  const isolated = {
    HOME: root, USERPROFILE: root, APPDATA: root, LOCALAPPDATA: root,
    TEMP: root, TMP: root, TMPDIR: root, XDG_CONFIG_HOME: root, XDG_CACHE_HOME: root,
    XDG_DATA_HOME: root, XDG_STATE_HOME: root, XDG_RUNTIME_DIR: runtime,
    REL_AI_DESKTOP_SMOKE_HOME: root
  };
  const excluded = new Set([...Object.keys(isolated), 'NODE_OPTIONS', 'NODE_PATH']);
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => {
    const name = key.toUpperCase();
    return !excluded.has(name) && !name.startsWith('REL_AI_') && !name.startsWith('WEBVIEW2_');
  }));
  Object.assign(env, isolated);

  const primary = launch("primary", [], root, env, hidden);
  await primary.ready;
  assert.equal(primary.child.exitCode, null, 'the primary must remain open while hidden');
  const secondary = launch("duplicate", ['--open', 'https://example.invalid/ignore-second-launch'], secondCwd, env);
  // If duplicate startup reaches setup or shows a renderer, the shared fixture
  // cannot be initialized twice and the process will fail rather than qualify.
  const expectedExit = { code: 0, signal: null };
  assert.deepEqual(await Promise.all([secondary.finished, primary.finished]),
    [expectedExit, expectedExit]);
  assert.deepEqual(secondary.lines(), [], 'a second renderer unexpectedly reported output');
  assert.deepEqual(primary.lines().filter(line => [hidden, restored].includes(line)), [hidden, restored]);
  assert.equal(fs.readdirSync(secondCwd).length, 0, 'secondary launch directory was modified');
  console.log(restored);
} finally {
  for (const child of children) {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
  }
  fs.rmSync(root, { recursive: true, force: true, maxRetries: 5 });
}

function launch(role, args, cwd, env, marker) {
  const child = spawn(binary, args, { cwd, env, shell: false, stdio: ['ignore', 'pipe', 'pipe'] });
  children.push(child);
  let out = '';
  let err = '';
  let resolveReady;
  const ready = new Promise(resolve => { resolveReady = resolve; });
  const lines = () => out.trim().split(/\r?\n/).filter(Boolean);
  const append = (old, chunk) => (old + chunk).slice(-65536);
  child.stdout.setEncoding('utf8').on('data', chunk => {
    out = append(out, chunk);
    if (marker && lines().includes(marker)) resolveReady();
  });
  child.stderr.setEncoding('utf8').on('data', chunk => { err = append(err, chunk); });
  let timedOut = false;
  const deadline = setTimeout(() => {
    timedOut = true;
    child.kill('SIGKILL');
  }, 45000);
  const stage = () => {
    if (role === "duplicate") return "forwarding activation and exiting without creating a window";
    if (!lines().includes(hidden)) return "rendering the genuine dashboard and observing it hidden";
    if (!lines().includes(restored)) return "activating the original dashboard and observing it restored";
    return "closing the restored dashboard normally";
  };
  const finished = new Promise((resolve, reject) => {
    child.once('error', error => { clearTimeout(deadline); reject(error); });
    child.once('close', (code, signal) => {
      clearTimeout(deadline);
      if (code !== 0 || signal !== null) {
        const outcome = timedOut ? "timed out" : "failed";
        reject(new Error("native " + role + " " + outcome + " while " + stage() +
          " (exit=" + (code ?? "none") + ", signal=" + (signal ?? "none") + ")\n" + err.slice(-2500)));
      } else resolve({ code, signal });
    });
  });
  return {
    child, lines, finished,
    ready: marker ? Promise.race([ready, finished.then(() => {
      throw new Error("the primary exited before the genuine dashboard was hidden" +
        (err ? "\n" + err.slice(-2500) : ""));
    })]) : undefined
  };
}

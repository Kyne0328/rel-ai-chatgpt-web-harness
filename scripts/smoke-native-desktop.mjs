// Launch a built Rust desktop candidate with a disposable profile. This is a
// build/CI harness only; Node is not a component of the shipped application.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const binary = process.argv[2];
assert(binary && path.isAbsolute(binary) && process.argv.length === 3,
  'usage: smoke-native-desktop ABSOLUTE_RUST_EXECUTABLE');
assert(fs.lstatSync(binary).isFile());
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-native-desktop-smoke-'));
const runtime = path.join(root, 'runtime');
fs.mkdirSync(runtime, { mode: 0o700 });
const marker = 'RELAI_NATIVE_DESKTOP_SMOKE_READY state=healthy workspaceCount=1';
let child;
try {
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
  child = spawn(binary, [], { cwd:root,env,shell:false,stdio:['ignore','pipe','pipe'] });
  let out = '', err = '';
  const safeAppend = (acc, chunk) => (acc + chunk.toString('utf8')).slice(-65536);
  child.stdout.on('data', chunk => { out = safeAppend(out,chunk); });
  child.stderr.on('data', chunk => { err = safeAppend(err,chunk); });
  let expired = false;
  const deadline = setTimeout(() => {
    expired = true;
    // Failure cleanup only. A successful run is a normal app-controlled exit.
    child.kill('SIGKILL');
  }, 45000);
  try {
    const finished = await new Promise((resolve,reject) => {
      child.once('error',reject);
      child.once('close',(code,signal) => resolve({code,signal}));
    });
    assert(!expired,'native desktop did not finish its own smoke lifecycle');
    assert.deepEqual(finished,{code:0,signal:null},'desktop failed: ' + err.slice(-2500));
    assert.equal(out.split(/\r?\n/).filter(line => line === marker).length, 1,
      'real typed frontend response was not witnessed: ' + err.slice(-2500));
    console.log(marker);
  } finally { clearTimeout(deadline); }
} finally {
  if (child && child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
  fs.rmSync(root,{recursive:true,force:true,maxRetries:5});
}

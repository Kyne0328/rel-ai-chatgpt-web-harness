// Launch a built Rust desktop candidate with a disposable profile. This is a
// build/CI harness only; Node is not a component of the shipped application.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const binary = process.argv[2];
assert(binary && path.isAbsolute(binary) && process.argv.length === (process.platform === 'win32' ? 4 : 3),
  'usage: smoke-native-desktop ABSOLUTE_RUST_EXECUTABLE [WINDOWS_PRIVATE_COMPAT_EXECUTABLE]');
assert(fs.lstatSync(binary).isFile());
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-native-desktop-smoke-'));
const runtime = path.join(root, 'runtime');
fs.mkdirSync(runtime, { mode: 0o700 });
const marker = 'RELAI_NATIVE_DESKTOP_SMOKE_READY state=healthy workspaceCount=1';
let child;
try {
  // Use the real historical JS profile-identity writer plus its built Rust
  // child, but only inside this brand-new directory, with synthetic credentials.
  if (process.platform === 'win32') {
    const previous = process.argv[3];
    assert(path.isAbsolute(previous) && fs.lstatSync(previous).isFile());
    const resources = path.join(root, 'private-fixture-payload');
    const target = path.join(resources, 'bin', 'relai-native', 'desktop-backend');
    fs.mkdirSync(target, { recursive: true });
    fs.copyFileSync(previous, path.join(target, 'relai-mcp.exe'), fs.constants.COPYFILE_EXCL);
    process.resourcesPath = resources;
    const { createTunnelCredentialStore } = await import('../electron/tunnel-credentials.js');
    const { createTunnelConnectionStore } = await import('../electron/tunnel-connections.js');
    const denied = () => { throw new Error('unexpected legacy provider'); };
    const stateDir = path.join(root, 'synthetic-rvk2-handoff');
    fs.mkdirSync(stateDir);
    const opts = { stateDir, nativeWindows: true,
      safeStorage: { isEncryptionAvailable: denied, encryptString: denied, decryptString: denied } };
    createTunnelCredentialStore(opts).setApiKey('fixture-only-primary-v2-handoff');
    createTunnelConnectionStore(opts).upsert({ tunnelId: 'tunnel_AlphaHandoff', apiKey: 'fixture-only-peer-v2-handoff' });
  }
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
    if (process.platform === 'win32') {
      const vault = 'RELAI_NATIVE_WINDOWS_VAULT legacy-v2-handoff-and-lifecycle-passed';
      assert.equal(out.split(/\r?\n/).filter(line => line === vault).length, 1,
        'native credential lifecycle or genuine v2 migration was not witnessed');
      console.log(vault);
      const menu = 'RELAI_NATIVE_WINDOWS_PRIMARY_SETTINGS menu-modal-cancel-save-passed';
      assert.equal(out.split(/\r?\n/).filter(line => line === menu).length, 1,
        'real native menu and owned modal were not witnessed');
      console.log(menu);
      const removal = 'RELAI_NATIVE_WINDOWS_PRIMARY_REMOVAL menu-cancel-remove-absent-passed';
      assert.equal(out.split(/\r?\n/).filter(line => line === removal).length, 1,
        'owned confirmation and fixed primary-only removal were not witnessed');
      console.log(removal);
    }
    console.log(marker);
  } finally { clearTimeout(deadline); }
} finally {
  if (child && child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
  fs.rmSync(root,{recursive:true,force:true,maxRetries:5});
}

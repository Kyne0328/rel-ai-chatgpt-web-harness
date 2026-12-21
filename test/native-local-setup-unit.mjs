import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import { initializeLocalSetup } from '../src/localSetup.js';
import { claimLinuxLocalSetup } from '../src/localSetupClaim.js';

function withState(root, action) {
  const previous = {
    config: process.env.REL_AI_MCP_CONFIG,
    state: process.env.REL_AI_MCP_STATE_DIR
  };
  const state = path.join(root, 'state');
  process.env.REL_AI_MCP_STATE_DIR = state;
  process.env.REL_AI_MCP_CONFIG = path.join(state, 'config.json');
  try {
    return action({ state, config: process.env.REL_AI_MCP_CONFIG });
  } finally {
    if (previous.config === undefined) delete process.env.REL_AI_MCP_CONFIG;
    else process.env.REL_AI_MCP_CONFIG = previous.config;
    if (previous.state === undefined) delete process.env.REL_AI_MCP_STATE_DIR;
    else process.env.REL_AI_MCP_STATE_DIR = previous.state;
  }
}

test('native local setup creates stock local-only state without exposing credentials', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-native-setup-'));
  try {
    withState(root, ({ state, config }) => {
      const receipt = initializeLocalSetup();
      assert.equal(receipt.ok, true);
      assert.match(receipt.files.config.device, /^\d+$/);
      assert.match(receipt.files.config.inode, /^\d+$/);
      assert.match(receipt.files.credentials.device, /^\d+$/);
      assert.match(receipt.files.credentials.inode, /^\d+$/);
      const env = fs.readFileSync(path.join(state, '.env'), 'utf8');
      assert.match(env, /^REL_AI_MCP_PORT=3333$/m);
      assert.match(env, /^REL_AI_MCP_LOCAL_ONLY=1$/m);
      const token = env.match(/^REL_AI_MCP_TOKEN="([^"]+)"$/m)?.[1] || '';
      assert.equal(token.length, 43);
      assert.doesNotMatch(env, /127\.0\.0\.1|http:\/\//);
      assert.equal(JSON.parse(fs.readFileSync(config, 'utf8')).stateDir, state);
      assert.equal(fs.statSync(path.join(state, '.env')).mode & 0o777, 0o600);
      assert.equal(fs.statSync(config).mode & 0o777, 0o600);
      assert.equal(fs.existsSync(path.join(state, 'connection.json')), false);
      assert.throws(() => initializeLocalSetup(), /already has saved state/);
      assert.equal(fs.readFileSync(path.join(state, '.env'), 'utf8'), env);
    });
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('native local setup has one winner under concurrent first-run attempts', async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-native-setup-race-'));
  try {
    const state = path.join(root, 'state');
    const config = path.join(state, 'config.json');
    const script = [
      "import { initializeLocalSetup } from './src/localSetup.js';",
      'try { initializeLocalSetup(); process.exit(0); } catch { process.exit(1); }'
    ].join('\n');
    const statuses = await Promise.all([0, 1].map(() => new Promise(resolve => {
      const child = spawn(
        process.execPath,
        ['--input-type=module', '--eval', script],
        { cwd: path.resolve('.'), env: { ...process.env, REL_AI_MCP_STATE_DIR: state, REL_AI_MCP_CONFIG: config } }
      );
      child.once('close', resolve);
    })));
    assert.equal(statuses.filter(status => status === 0).length, 1);
    assert.equal(statuses.filter(status => status === 1).length, 1);
    assert.equal(fs.statSync(path.join(state, '.env')).mode & 0o777, 0o600);
    assert.equal(fs.existsSync(path.join(state, 'connection.json')), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});


test('an interrupted selected first run never publishes a config before its durable Work database', {skip:process.platform!=='linux'}, () => {
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-fresh-writer-incomplete-'));
  try{
    withState(root,({state,config})=>{
      const link=fs.linkSync;let observed=false;
      fs.linkSync=function(from,to){
        if(path.basename(to)==='durable-state.sqlite' && fs.realpathSync.native(path.dirname(to))===fs.realpathSync.native(state)){
          observed=true;
          assert(fs.existsSync(path.join(state,'.env')),'only the credential name has been reserved');
          assert(!fs.existsSync(config),'a default-startable config must not have been advertised');
          throw new Error('fixture: interrupted immutable database publication');
        }
        return link(from,to);
      };
      syncBuiltinESMExports();
      try{assert.throws(()=>initializeLocalSetup({freshWorkWriter:true}),/fixture: interrupted/);}
      finally{fs.linkSync=link;syncBuiltinESMExports();}
      assert(observed);assert(!fs.existsSync(config));assert(!fs.existsSync(path.join(state,'.env')));
      assert(!fs.existsSync(path.join(state,'durable-state.sqlite')));
      assert(fs.existsSync(path.join(state,'work-writer-lifetime-v1.sqlite')));
      assert.throws(()=>initializeLocalSetup({freshWorkWriter:true}),/new state directory/);
      assert.throws(()=>initializeLocalSetup(),/already has saved state/);
      assert(!fs.existsSync(config),'retry must not repair or implicitly adopt an interrupted setup');
    });
  }finally{fs.rmSync(root,{recursive:true,force:true});}
});


test('plain first run can win while elected setup is paused after mkdir, without an elected slot', {skip:process.platform!=='linux'}, () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(),'relai-local-setup-mkdir-gap-'));
  try {
    withState(root,({state,config}) => {
      const mkdir = fs.mkdirSync;
      let plainReceipt;
      fs.mkdirSync = function (directory,options) {
        const outcome = mkdir(directory,options);
        if (directory === state && !plainReceipt) {
          // Pause the actual elected path at the old unclaimed boundary.
          // Plain setup accepts its now-existing empty private directory.
          plainReceipt = initializeLocalSetup();
        }
        return outcome;
      };
      syncBuiltinESMExports();
      try {
        assert.throws(() => initializeLocalSetup({freshWorkWriter:true}),
          /Work writer cohort could not be verified|Native local setup already has saved state/u);
      } finally { fs.mkdirSync = mkdir; syncBuiltinESMExports(); }
      assert.equal(plainReceipt?.ok,true);
      const original = fs.lstatSync(path.join(state,'.env'),{bigint:true});
      assert.equal(String(original.ino),plainReceipt.files.credentials.inode);
      assert.equal(JSON.parse(fs.readFileSync(config,'utf8')).requiredWorkWriterEpoch,undefined);
      assert.deepEqual(fs.readdirSync(state).sort(),['.env','config.json']);
      assert.throws(() => initializeLocalSetup({freshWorkWriter:true}),/new state directory/);
      assert.deepEqual(fs.readdirSync(state).sort(),['.env','config.json']);
    });
  } finally { fs.rmSync(root,{recursive:true,force:true}); }
});

test('elected setup wins before its lifetime slot; plain refusal cannot publish either file', {skip:process.platform!=='linux'}, () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(),'relai-local-setup-elected-claim-'));
  try {
    withState(root,({state,config}) => {
      const open = fs.openSync, claim = '.relai-local-setup-claim-v1';
      let observed = false;
      fs.openSync = function (name,...args) {
        const fd = open(name,...args);
        if (typeof name === 'string' && path.basename(name) === claim && !observed) {
          observed = true;
          assert.throws(() => initializeLocalSetup(),/already owned/u);
          assert.deepEqual(fs.readdirSync(state),[claim]);
        }
        return fd;
      };
      syncBuiltinESMExports();
      try {
        assert.equal(initializeLocalSetup({freshWorkWriter:true}).ok,true);
      } finally { fs.openSync = open; syncBuiltinESMExports(); }
      assert(observed);
      assert.match(JSON.parse(fs.readFileSync(config,'utf8')).requiredWorkWriterEpoch,/^2:/u);
      assert(fs.existsSync(path.join(state,'work-writer-lifetime-v1.sqlite')));
      assert(fs.existsSync(path.join(state,'durable-state.sqlite')));
      assert(!fs.existsSync(path.join(state,claim)));
      assert.throws(() => initializeLocalSetup(),/already has saved state/);
    });
  } finally { fs.rmSync(root,{recursive:true,force:true}); }
});

test('setup claim dedupes a held directory and refuses a stale cross-directory claim without touching it', {skip:process.platform!=='linux'}, () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(),'relai-local-setup-claim-identity-'));
  try {
    const first = path.join(root,'first'), second = path.join(root,'second');
    for (const dir of [first,second]) fs.mkdirSync(dir,{mode:0o700});
    const claim = '.relai-local-setup-claim-v1';
    const duplicate = claimLinuxLocalSetup([first,first + '/.']);
    try { duplicate.verify(); assert.deepEqual(fs.readdirSync(first),[claim]); }
    finally { duplicate.release(); }
    assert.deepEqual(fs.readdirSync(first),[]);
    const locate = dir => fs.lstatSync(dir,{bigint:true});
    const ordered = [first,second].sort((left,right) => locate(left).ino < locate(right).ino ? -1 : 1);
    const stale = path.join(ordered[1],claim);
    fs.writeFileSync(stale,'inert stale claim',{mode:0o600,flag:'wx'});
    const previous = locate(stale);
    assert.throws(() => claimLinuxLocalSetup([ordered[1],ordered[0]]),/already owned/u);
    assert.deepEqual(fs.readdirSync(ordered[0]),[]);
    assert.equal(fs.readFileSync(stale,'utf8'),'inert stale claim');
    assert.equal(locate(stale).ino,previous.ino);
    const replacementPath = path.join(ordered[0],claim);
    const old = claimLinuxLocalSetup([ordered[0]]);
    const oldIdentity = locate(replacementPath);
    fs.unlinkSync(replacementPath);
    fs.writeFileSync(replacementPath,'inert foreign replacement',{mode:0o600,flag:'wx'});
    const replacement = locate(replacementPath);
    assert.notEqual(oldIdentity.ino,replacement.ino,'holding the original fd must prevent inode reuse');
    assert.throws(() => old.verify(),/already owned/u);
    assert.throws(() => old.release(),/already owned/u);
    assert.equal(locate(replacementPath).ino,replacement.ino);
    assert.equal(fs.readFileSync(replacementPath,'utf8'),'inert foreign replacement');
  } finally { fs.rmSync(root,{recursive:true,force:true}); }
});

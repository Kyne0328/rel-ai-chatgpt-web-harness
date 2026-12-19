import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import { initializeLocalSetup } from '../src/localSetup.js';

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

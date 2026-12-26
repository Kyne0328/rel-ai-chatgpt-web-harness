import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const base = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-machine-scope-'));
const stateDir = path.join(base, 'state');
const configPath = path.join(base, 'config.json');
fs.mkdirSync(stateDir, { recursive: true });
process.env.REL_AI_MCP_CONFIG = configPath;
process.env.REL_AI_MCP_STATE_DIR = stateDir;

try {
  const { makeDefaultConfig, invalidateConfigCache } = await import('../src/config.js');
  const { resolveGeneralMachineScope, machineWorkDirectory } = await import('../src/generalMachineScope.js');
  const { callTool } = await import('../src/tools/callTool.js');

  const config = { ...makeDefaultConfig(), stateDir, workspaces: {} };
  assert.equal(resolveGeneralMachineScope(config, {}, 'exec'), null);
  config.machineAccess.enabled = true;
  assert.equal(resolveGeneralMachineScope(config, {workspace:'fake'}, 'exec'), null);
  assert.equal(resolveGeneralMachineScope(config, {}, 'publish.commit'), null);
  assert.equal(resolveGeneralMachineScope(config, {}, 'edit'), null);
  const selected = resolveGeneralMachineScope(config, {}, 'exec');
  assert.equal(selected.alias, '@machine');
  assert.equal(selected.path, machineWorkDirectory(config));
  assert.equal(fs.statSync(selected.path).isDirectory(), true);
  assert.equal(Object.keys(config.workspaces).length, 0, 'no synthetic project may be registered');

  fs.writeFileSync(configPath, JSON.stringify(config));
  invalidateConfigCache();
  const result = await callTool('relai_exec', {
    executable: process.execPath,
    argv: ['-e', 'process.stdout.write("projectless-ok")'],
    timeoutMs: 15_000,
    maxOutputBytes: 2000
  });
  assert.equal(result.ok, true, JSON.stringify(result));
  assert.equal(result.exitCode, 0, JSON.stringify(result));
  assert.match(result.stdout, /projectless-ok/);
  assert.equal(result.workspace, '@machine');

  let processId = '';
  try {
    const managed = await callTool('relai_process', {
      action:'start',kind:'interactive',purpose:'Projectless process integration test',
      executable:process.execPath,
      argv:['-e','process.stdin.on("data", b => process.stdout.write(b))'],
      pty:true,columns:80,rows:24,startupWaitMs:0
    });
    assert.equal(managed.ok,true,JSON.stringify(managed));
    processId=managed.processId;
    assert.ok(processId,'native managed process identity');
    const listed=await callTool('relai_process',{action:'list'});
    assert.equal(listed.ok,true,JSON.stringify(listed));
    assert.ok(listed.processes.some(item => item.processId === processId));
    const wrote=await callTool('relai_process',{action:'write',processId,input:'projectless-ping\n'});
    assert.equal(wrote.ok,true,JSON.stringify(wrote));
  } finally {
    if(processId) {
      const stopped=await callTool('relai_process',{action:'stop',processId});
      assert.equal(stopped.ok,true,JSON.stringify(stopped));
    }
  }
  assert.deepEqual(JSON.parse(fs.readFileSync(configPath, 'utf8')).workspaces, {});
  console.log('Projectless machine actions execute inside a private folder without a synthetic project.');
} finally {
  delete process.env.REL_AI_MCP_CONFIG;
  delete process.env.REL_AI_MCP_STATE_DIR;
  try { fs.rmSync(base, { recursive: true, force: true, maxRetries: 8, retryDelay: 100 }); }
  catch (error) {
    if (!['EPERM', 'EBUSY'].includes(error.code)) { process.exitCode=1; console.error(error); }
    else console.warn('Windows managed process handles retained the test-owned temporary directory.');
  }
}

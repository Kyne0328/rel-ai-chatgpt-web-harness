import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
const bin=path.join(root,'crates','relai-mcp','target','debug',
  process.platform==='win32'?'relai-mcp.exe':'relai-mcp');
if(!fs.existsSync(bin)){
  console.log('Native device integration skipped: build the Rust relai-mcp binary to run this test.');
  process.exit(0);
}
// The Windows native profile owner rejects broadly writable temp directories.
// Place the fixture beneath this user's existing owner-controlled profile.
const secureParent=process.platform==='win32'?path.join(os.homedir(),'.rel-ai-mcp'):os.tmpdir();
fs.mkdirSync(secureParent,{recursive:true,mode:0o700});
const temp=fs.mkdtempSync(path.join(secureParent,'relai-device-e2e-'));
const configPath=path.join(temp,'config.json');
process.env.REL_AI_MCP_CONFIG=configPath;
process.env.REL_AI_MCP_STATE_DIR=temp;
try {
  const {makeDefaultConfig,invalidateConfigCache}=await import('../src/config.js');
  const {callTool}=await import('../src/tools/callTool.js');
  const {closeNativeDeviceConnections}=await import('../src/deviceNativeBridge.js');
  const config={...makeDefaultConfig(),stateDir:temp,workspaces:{},
    deviceAccess:{
      serial:{enabled:true,allowWrite:false,approvedPorts:[]},
      ssh:{enabled:true,allowInput:false,approvedHosts:[],executable:''}
    }};
  fs.writeFileSync(configPath,JSON.stringify(config));
  invalidateConfigCache();
  try{
    const serial=await callTool('relai_serial',{action:'list'});
    assert.equal(serial.ok,true,JSON.stringify(serial));
    assert.ok(Array.isArray(serial.ports));
    assert.equal(Object.keys(config.workspaces).length,0);
    const begun = await callTool('relai_work', {
      action:'begin', title:'Projectless device trace test',
      objective:'Check authorized device inventory without creating a project.',
      steps:[{title:'Inspect native device list',status:'in_progress'}]
    });
    const workId = begun.work_id;
    assert.match(workId,/^[A-Za-z0-9_-]+$/);
    try {
      const attributed = await callTool('relai_serial',{action:'list',work_id:workId});
      assert.equal(attributed.ok,true,JSON.stringify(attributed));
      const workLog = path.join(temp,'general-work',workId,'device-activity.jsonl');
      assert.ok(fs.existsSync(workLog), 'device operation is attributed to the durable projectless work session');
      assert.match(fs.readFileSync(workLog,'utf8'),/relai_serial/);
    } finally {
      const finished = await callTool('relai_work',{action:'finish',work_id:workId,
        summary:'Native device inventory tested without a project.'});
      assert.equal(finished.ok,true,JSON.stringify(finished));
    }
    await assert.rejects(() => callTool('relai_serial',{action:'open',port:'COM9988'}),
      error => error?.code === 'SERIAL_ACCESS_DENIED');
    await assert.rejects(() => callTool('relai_ssh',{action:'open',host:'router.local',user:'admin'}),
      error => error?.code === 'SSH_ACCESS_DENIED');
    const metadata=path.join(temp,'general-work','adhoc','device-activity.jsonl');
    assert.ok(fs.existsSync(metadata));
    const activity=fs.readFileSync(metadata,'utf8');
    assert.ok(activity.includes('relai_serial'));
    assert.ok(!activity.includes('dataBase64'));
    assert.ok(!fs.existsSync(path.join(temp,'general-work','adhoc','captures')));
    console.log('Native serial inventory and exact-port/host denial through public MCP succeeded.');
  } finally {closeNativeDeviceConnections();}
} finally {
  delete process.env.REL_AI_MCP_CONFIG;
  delete process.env.REL_AI_MCP_STATE_DIR;
  try { fs.rmSync(temp,{recursive:true,force:true,maxRetries:8,retryDelay:100}); }
  catch (error) {
    if (!['EPERM','EBUSY'].includes(error.code)) { process.exitCode=1; console.error(error); }
    else console.warn('Windows task-history file handles retained the temporary test profile.');
  }
}

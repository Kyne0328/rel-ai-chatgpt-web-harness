// Stock semantic check only. Inputs are synthetic retained terminal records;
// This never starts a job, uses a live PID, or accesses a real profile.
import assert from 'node:assert/strict';
import * as fs from 'node:fs';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {pathToFileURL} from 'node:url';

const [stock,root]=process.argv.slice(2);
assert(path.isAbsolute(stock) && path.isAbsolute(root));
assert(fs.lstatSync(root).isDirectory() && fs.readdirSync(root).length===0);
assert.equal(process.env.HOME,root);
assert.equal(process.env.REL_AI_MCP_STATE_DIR,root);
assert(process.permission);
assert.equal(process.permission.has('child'),false);
assert.equal(process.permission.has('net'),false);
assert.equal(process.permission.has('addons'),false);
process.kill=()=>{ throw new Error('Process probing and signaling disabled by fixture'); };
const imp=p=>import(pathToFileURL(path.join(stock,p)).href);
const {listManagedProcesses}=await imp('src/processManager.ts');
const {principalFingerprint}=await imp('src/mcp/principal.ts');

const rows=[
  ['owner-new','owner','fixture','exited',30_000],
  ['owner-old','owner','fixture','stopped',70_000],
  ['owner-other-workspace','owner','other','exited',5_000],
  ['other-principal','other','fixture','exited',10_000],
];
const loaded=[];
const ids={};
const baseTime=Date.now();
for(const [label,owner,workspace,status,distance] of rows){
  const processId='proc_'+createHash('sha256').update(label).digest('hex').slice(0,24);
  ids[label]=processId;
  const directory=path.join(root,'processes',processId);
  fs.mkdirSync(directory,{recursive:true,mode:0o700});
  const f=path.join(directory,'metadata.json');
  const s=JSON.stringify({processId,principalKey:principalFingerprint({clientId:owner}),workspaceId:workspace,
    status,label,lifecycle:'persistent',workSessionId:'synthetic-other-work',pid:null,
    startedAt:new Date(baseTime-distance-1_000).toISOString(),endedAt:new Date(baseTime-distance).toISOString(),
    exitCode:0,terminationConfirmed:true,rootExitConfirmed:true});
  fs.writeFileSync(f,s,{mode:0o600});
  loaded.push([f,s]);
}
const ask=(args,context={})=>listManagedProcesses({stateDir:root},args,
  {connector:true,principal:{clientId:'owner'},...context});
const projected=x=>x.processes.map(p=>p.processId);
const workspace='fixture';
const def=ask({workspace});
const old=ask({workspace,includeTerminal:true});
const bounded=ask({workspace,includeTerminal:true,limit:1});
const stopped=ask({workspace,status:'stopped'});
const differentPrincipal=ask({workspace,includeTerminal:true},{principal:{clientId:'nobody'}});
assert.deepEqual(def,{ok:true,processes:[],count:0});
assert.deepEqual(projected(old),[ids['owner-new'],ids['owner-old']]);
assert.equal(old.count,2);
assert.deepEqual(projected(bounded),[ids['owner-new']]);
assert.deepEqual(projected(stopped),[ids['owner-old']]);
assert.deepEqual(differentPrincipal,{ok:true,processes:[],count:0});
assert.throws(()=>ask({workspace:'other',includeTerminal:true},{workspace}),
  {code:'PROCESS_WORKSPACE_MISMATCH'});
assert.throws(()=>ask({includeTerminal:true}),{code:'PROCESS_WORKSPACE_CONTEXT_REQUIRED'});
for(const [f,s] of loaded)assert.equal(fs.readFileSync(f,'utf8'),s);
assert.equal(fs.readdirSync(path.join(root,'processes')).length,4);
console.log(JSON.stringify({source:'tagged listManagedProcesses function, not MCP wire',
  syntheticRetainedRecords:4,checks:7,defaultActiveCount:def.count,terminalCount:old.count,
  terminalOrder:old.processes.map(p=>p.label),foreignPrincipalCount:differentPrincipal.count,
  inputBytesUnchanged:true,processLaunchAllowed:false,networkAllowed:false},null,2));

// Compare ordinary Rust MCP Audit with the released graph projection on precisely
// the same selected labels. The tagged oracle uses hand-seeded in-memory rows:
// no repository indexing, native provider, source execution or external calls.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {DatabaseSync} from 'node:sqlite';
import {spawnSync} from 'node:child_process';
const [tag,prepared,svc,pin,mode='candidate']=process.argv.slice(2);
assert(['control','candidate'].includes(mode));
const TAG='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const sha=b=>crypto.createHash('sha256').update(b).digest('hex');
assert.equal(sha(fs.readFileSync(svc)),pin);
const git=(...args)=>spawnSync('/usr/bin/git',['-C',tag,...args],{env:{PATH:'/usr/bin:/bin',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'}});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),TAG);
for(const f of ['src/repository/intelligence/architecture.js','src/repository/intelligence/limits.js','src/repository/intelligence/languages.js','src/repository/intelligence/queryService.js','test/helpers/http-mcp.mjs']){
 const p=git('show',TAG+':'+f);assert.equal(p.status,0);assert.equal(sha(p.stdout),sha(fs.readFileSync(path.join(prepared,f))));
}
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')).href);
const load=f=>import(pathToFileURL(path.join(prepared,'src/repository/intelligence',f)).href);
const {analyzeArchitecture}=await load('architecture.js');const {isTestPath}=await load('languages.js');
function oracle(labels){
 const db=new DatabaseSync(':memory:');
 try{
  db.exec('CREATE TABLE files(id INTEGER, path TEXT, language TEXT, is_test INTEGER);CREATE TABLE symbols(file_id INTEGER);CREATE TABLE edges(id INTEGER,source_file_id INTEGER,target_file_id INTEGER,type TEXT,target_name TEXT,confidence REAL)');
  labels.forEach((p,i)=>db.prepare('INSERT INTO files VALUES (?,?,?,?)').run(i+1,p,'javascript',Number(isTestPath(p))));
  const rows=analyzeArchitecture(db,{workspaceRoot:''}).modules;
  return rows.map(({name,fileCount,testFileCount,languages})=>({name,fileCount,testFileCount,languages}));
 }finally{db.close()}
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-audit-module-')); const workspace='audit-fixture';
let positives=0,declines=0,multi=0;
function run(labels,grants,args={}){
 const holder=fs.mkdtempSync(path.join(root,'case-')),work=path.join(holder,'work'),state=path.join(holder,'state'),config=path.join(holder,'config.json');
 fs.mkdirSync(work);fs.mkdirSync(state); for(const p of labels){fs.mkdirSync(path.dirname(path.join(work,p)),{recursive:true});fs.writeFileSync(path.join(work,p),'// AUDIT_BODY_CANARY\n');}
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[workspace]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 const env={PATH:'',HOME:holder,XDG_CONFIG_HOME:holder,TMPDIR:holder,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_STATE_DIR:state,...(grants?{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grants)}:{})};
 const packet=mcpBody(1,'tools/call',{name:'relai_inspect',arguments:{workspace,action:'audit',...args}});
 const s=spawnSync(svc,['--stdio','--config',config],{env,cwd:work,input:packet+'\n',encoding:'utf8',timeout:8000});assert.equal(s.status,0,s.stderr);assert(!s.stdout.includes('AUDIT_BODY_CANARY'));return JSON.parse(s.stdout.trim());
}
try{
 const labels=['src/ui/alpha.js','src/ui/beta.spec.js','src/ui/charlie.js'];
 for(const [group,maxFiles,expectedModule] of [[labels,undefined,'src/ui'],[labels,2,'src/ui'],[labels,1,'src/ui'],[['root.spec.js','worker.js'],undefined,'(root)'],[['packages/ui/check.test.js','packages/ui/worker.js'],undefined,'packages/ui'],[['src/repository/core/a.js','src/repository/core/z.js'],undefined,'src/repository/core']]){
  const selected=[...group].sort().slice(0,maxFiles??group.length),reference=oracle(selected);
  assert.equal(reference.length,1);assert.equal(reference[0].name,expectedModule);assert.equal(reference[0].fileCount,selected.length);
  const packet=run(group,group,maxFiles===undefined?{}:{maxFiles}); const result=packet.result?.structuredContent;assert(result?.ok,JSON.stringify({group,packet}));assert.equal(result.sourceReturned,false);assert.equal(result.completeRepositoryEvidence,false);
  assert.equal(result.architecture.analyzedFileCount,selected.length);
  if(mode==='control')assert(!('modules' in result));else assert.deepEqual(result.modules,reference);
  positives++;
 }
 const different=['apps/alpha.js','apps/beta.js'];assert.equal(oracle(different).length,2);const r=run(different,different).result?.structuredContent;assert(r?.ok);assert(!('modules' in r));multi++;
 for(const [grant,args] of [[null,{}],[[labels[0]],{}],[labels,{refresh:false}],[labels,{workspace:'other'}],[labels,{maxFiles:0}],[labels,{paths:[labels[0]]}]]){
  assert([-32601,-32602].includes(run(labels,grant,args).error?.code));declines++;
 }
 console.log(JSON.stringify({tag:TAG,service:pin,mode,singleModuleCases:positives,multiModuleOmissions:multi,unchangedDeclines:declines,oracle:'tagged pure graph analyzer; hand-seeded memory rows, no indexer',fullAuditParity:false}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

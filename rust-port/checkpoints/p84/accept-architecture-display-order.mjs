// Tagged ordinary Architecture ranking and exact-file ASCII tie ordering (no edges).
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const [tag,prepared,service,pin,mode='candidate']=process.argv.slice(2);
assert(['control','candidate'].includes(mode));
const TAG='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const sha=data=>crypto.createHash('sha256').update(data).digest('hex');
const clean={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(...args)=>spawnSync('/usr/bin/git',['-C',tag,...args],{env:clean,maxBuffer:8*1024*1024});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),TAG);
assert.equal(git('status','--porcelain','--untracked-files=all').stdout.toString().trim(),'');
assert.equal(sha(fs.readFileSync(service)),pin);
for(const file of ['package-lock.json','src/tools/actionRegistry.js','src/repository/intelligence/queryService.js',
 'src/repository/intelligence/architecture.js','src/repository/intelligence/inspection.js',
 'src/repository/intelligence/treeSitter.js','src/repository/intelligence/languages.js',
 'test/helpers/http-mcp.mjs','test/helpers/mcp-client.mjs','bin/rel-ai-mcp.js']) {
 const exact=git('show',TAG+':'+file);
 assert.equal(exact.status,0,file);
 assert.equal(sha(exact.stdout),sha(fs.readFileSync(path.join(prepared,file))),file);
}
const imp=p=>import(pathToFileURL(path.join(prepared,p)).href);
const {mcpBody}=await imp('test/helpers/http-mcp.mjs');
const {startMcpClient}=await imp('test/helpers/mcp-client.mjs');
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-architecture-projection-'));
const workspace='architecture-fixture', home=path.join(root,'home'), guard=path.join(root,'guard.mjs');
const env={HOME:home,TMPDIR:root,PATH:'',XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',
 REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const selected={
 'apps/Zoo/main.rs':'fn main() {}\n',
 'apps/beta/main.rs':'fn main() {}\n',
 'apps/Beta/main.rs':'fn main() {}\n',
 'apps/beta_kit/main.js':'export const fixture = 7;\n',
 'apps/beta-kit/main.py':'def fixture():\n    return 4\n',
 'apps/beta.kit/main.go':'package main\nfunc main() {}\n',
 'apps/beta2/main.ts':'export type Fixture = boolean;\n',
 'apps/alpha/app.ts':'export type Fixture = boolean;\n',
};
const grant=Object.keys(selected);
const contrasting={name:'synthetic-architecture',private:true,main:'apps/Zoo/main.rs'};
const outside='src/OUTSIDE_ARCHITECTURE_CANARY.rs';
const content='ARCH_SOURCE_CANARY';
const request={workspace,action:'architecture'};
const architecture={
 strategy:'granted-filename-hints',coverage:'explicitFileGrant',verifiedFileCount:grant.length,sourceBytesRead:false,
 manifestsInspected:false,graphAnalyzed:false,runtimeEntryPointsVerified:false,completeRepositoryEvidence:false,
};
let stockQueries=0, linkedExact=0, refusals=0,catalogControls=0,client;
const observations=[];

function fixture(kind,manifest,modified=false,extras={}){
 const holder=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(holder,'project'),state=path.join(holder,'state');
 const config=path.join(holder,'config.json');
 fs.mkdirSync(work,{mode:0o700});fs.mkdirSync(state,{mode:0o700});
 function write(label,body){
  const target=path.join(work,label);
  fs.mkdirSync(path.dirname(target),{recursive:true,mode:0o700});fs.writeFileSync(target,body,{mode:0o600});
  return target;
 }
 const files=[...Object.entries(selected).map(([f,b])=>write(f,modified?'// '+content+'\n?\n':b)),
  ...Object.entries(extras).map(([f,b])=>write(f,b))];
 if(manifest)files.push(write('package.json',JSON.stringify(manifest)+'\n'));
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,
  endpoint:''},workspaces:{[workspace]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 const fingerprint=()=>[config,...files].map(file=>sha(fs.readFileSync(file)));
 const initial=fingerprint();
 return {work,state,config,untouched(){assert.deepEqual(fingerprint(),initial);}};
}
function linked(f,args,grants=grant,method='tools/call'){
 const procEnv={...env,REL_AI_MCP_STATE_DIR:f.state};
 if(grants)Object.assign(procEnv,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grants)});
 const input=mcpBody(1,method,method==='tools/call'?{name:'relai_inspect',arguments:args}:{})+'\n';
 const reply=spawnSync(service,['--stdio','--config',f.config],{encoding:'utf8',cwd:f.work,env:procEnv,
  timeout:12000,maxBuffer:1024*1024,input});
 assert.equal(reply.status,0,reply.error?.message||reply.stderr);
 assert(!reply.stdout.includes('OUTSIDE_ARCHITECTURE_CANARY'));
 assert(!reply.stdout.includes(content));
 f.untouched();
 return JSON.parse(reply.stdout.trim());
}
const maxes=[undefined,1,2.8,4,200];
function projection(result){
 assert.equal(result.ok,true);
 assert.equal(result.workspace,workspace);
 assert.equal(result.action,'architecture');
 return {
  modules:result.modules.map(({name,fileCount,testFileCount,languages})=>({name,fileCount,testFileCount,languages})),
  entryPoints:result.entryPoints.map(({path,language,score,reasons})=>({path,language,score,reasons})),
 };
}
function accepted(f,maxResults,common) {
 const reply=linked(f,{...request,maxResults});
 assert.equal(reply.result?.isError,false,JSON.stringify(reply));
 const body=reply.result.structuredContent;
 assert.deepEqual(body.architecture,{...architecture,scopeResultsTruncated:(maxResults??200)<grant.length});
 const recorded=projection(body);
 for(const key of ['graph','relationshipTypes','hotspots','layers','cycles','communities','index','summary','truncated'])assert(!Object.hasOwn(body,key));
 assert(!body.entryPoints.some(row=>row.reasons.includes('package-entry')));
 if(mode==='candidate'){
  assert.deepEqual(recorded,common);
  linkedExact++;
 }
 return recorded;
}
async function onStock(f,queryList,indexedCount=grant.length){
 client=startMcpClient({root:prepared,configPath:f.config,env:{...clear,...env,
   REL_AI_MCP_STATE_DIR:f.state,NODE_OPTIONS:'--import='+guard},timeoutMs:15000});
 let id=1;client.initialize(id);await client.waitFor(id);
 const responses=[];
 for(const maxResults of queryList){
  client.call(++id,'relai_inspect',{...request,maxResults});
  let body=(await client.waitFor(id)).result?.structuredContent;
  if(body?.status==='running'){
   const operationId=body.operationId;
   assert.match(operationId,/^fallback_[0-9a-f-]+$/);
   for(let attempt=0;attempt<20;attempt++){
    // Read the returned result of the already-running synthetic query only.
    client.call(++id,'relai_work',{workspace,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
    const seen=(await client.waitFor(id)).result?.structuredContent?.backgroundOperation;
    if(seen?.status!=='running'){body=seen?.result;break;}
   }
  }
  assert.equal(body?.ok,true,JSON.stringify(body));
  assert.equal(body.intelligence?.authority,'repository-structural');
  assert.equal(body.architecture?.strategy,'bounded-file-graph');
  assert.equal(body.architecture?.analyzedFileCount,indexedCount);
  assert.equal(body.architecture?.analyzedEdgeCount,0);
  responses.push(projection(body));stockQueries++;
 }
 await client.closeGracefully();client=null;
 f.untouched();return responses;
}
try{
 fs.mkdirSync(home,{mode:0o700});
 fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`);
 const outsideFiles={[outside]:'fn outside() {}\n'};
 const s=fixture('stock',null),f=fixture('linked',null,false,outsideFiles);
 const contrast=fixture('linked-contrast',contrasting,true,outsideFiles);
 const common=await onStock(s,maxes);
 const expectHints=['apps/beta_kit/main.js','apps/beta-kit/main.py','apps/beta.kit/main.go',
   'apps/beta/main.rs','apps/Beta/main.rs','apps/beta2/main.ts','apps/Zoo/main.rs','apps/alpha/app.ts'];
 const expectModules=['apps/alpha','apps/beta','apps/Beta','apps/beta_kit','apps/beta-kit',
   'apps/beta.kit','apps/beta2','apps/Zoo'];
 assert.deepEqual(common[0].entryPoints.map(row=>row.path),expectHints);
 assert.deepEqual(common[0].modules.map(row=>row.name),expectModules);
 assert.equal(common[1].entryPoints[0].score,8);
 for(const [index,max] of maxes.entries()){
  const body=accepted(f,max,common[index]);
  assert.deepEqual(accepted(contrast,max,common[index]),body);
  if(mode==='control'){
   assert.notDeepEqual(body.modules,common[index].modules);
   assert.notDeepEqual(body.entryPoints,common[index].entryPoints);
   assert.equal(body.modules[0].name,'apps/Beta');
   assert.equal(body.entryPoints[0].path,'apps/Beta/main.rs');
  }
  observations.push({maxResults:max??null,taggedFirstHint:common[index].entryPoints[0].path,
   linkedFirstHint:body.entryPoints[0].path,taggedFirstModule:common[index].modules[0].name,
   linkedFirstModule:body.modules[0].name});
 }
 const listed=linked(f,{},grant,'tools/list').result.tools;
 assert(listed.some(t=>t.name==='relai_inspect'&&t.inputSchema.properties.action.enum.includes('architecture')));
 const unavailable=linked(f,{},null,'tools/list').result.tools;
 assert(!unavailable.some(t=>t.name==='relai_inspect'&&t.inputSchema.properties.action.enum.includes('architecture')));
 catalogControls+=2;
 for(const [instance,args,paths] of [
   [f,request,null],[f,request,[grant[0]]],[contrast,request,[...grant,'package.json']],
   [f,request,[...grant,'src/missing.rs']],[f,{...request,workspace:'different'},grant],
   [f,{...request,maxResults:0},grant],[f,{...request,maxResults:201},grant],[f,{...request,path:grant[0]},grant],
 ]){
  const reply=linked(instance,args,paths);
  assert([-32601,-32602].includes(reply.error?.code)&&!reply.result,JSON.stringify(reply));refusals++;
 }
 console.log(JSON.stringify({stock:TAG,serviceSha256:pin,mode,stockQueries,linkedExact,
  refusals,catalogControls,observations,fixtureUntouched:true,sourceBytesRead:false,
  completeRepositoryEvidence:false}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

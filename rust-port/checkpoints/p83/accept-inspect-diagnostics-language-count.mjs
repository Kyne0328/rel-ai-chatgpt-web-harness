// Compare the no-target tagged Diagnostics language inventory with the scoped Rust projection.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const [tag,prepared,service,pin,mode='candidate',fixtureType='entry']=process.argv.slice(2);
assert(['candidate','control'].includes(mode));
assert(['entry','library'].includes(fixtureType));
const library=fixtureType==='library';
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-diagnostics-projection-'));
const workspace='architecture-fixture', home=path.join(root,'home'), guard=path.join(root,'guard.mjs');
const env={HOME:home,TMPDIR:root,PATH:'',XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',
 REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const selected=library?{
 'src/lib.rs':'pub struct Value;\n','src/model.rs':'pub struct Model;\n',
 'formats/codec.py':'class Codec: pass\n','types/model.ts':'export type Model = number;\n',
}:{
 'main.rs':'fn main() {}\n','loose.rs':'fn loose() {}\n','scripts/cli.py':'def fixture():\n    return 4\n',
 'src/main.rs':'fn main() {}\n','src/main_test.rs':'fn fixture() {}\n',
 'apps/ui/app.ts':'export function app(): number { return 3; }\n','apps/ui/scope.spec.ts':'export type TestFixture = boolean;\n',
 'packages/widget/index.js':'export const fixture = 7;\n','src/repository/intelligence/util.rs':'fn fixture() {}\n',
 'src/common/helper.rs':'fn fixture() {}\n',
};
const grant=Object.keys(selected);
const contrasting={name:'synthetic-architecture',private:true,main:'src/main.rs'};
const outside='src/OUTSIDE_DIAGNOSTICS_CANARY.rs';
const content='SOURCE_DIAGNOSTICS_CANARY';

let client;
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
const query={workspace,action:'diagnostics'};
function linked(f,kind,args,paths=grant){
 const procEnv={...env,REL_AI_MCP_STATE_DIR:f.state};
 if(paths)Object.assign(procEnv,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(paths)});
 const input=mcpBody(1,kind,kind==='tools/call'?{name:'relai_inspect',arguments:args}:{})+'\n';
 const reply=spawnSync(service,['--stdio','--config',f.config],{encoding:'utf8',cwd:f.work,env:procEnv,
  timeout:12000,maxBuffer:1024*1024,input});
 assert.equal(reply.status,0,reply.error?.message||reply.stderr);
 assert(!reply.stdout.includes('OUTSIDE_DIAGNOSTICS_CANARY'));
 assert(!reply.stdout.includes(content));
 assert(!reply.stdout.includes('npm run'));
 f.untouched();return JSON.parse(reply.stdout.trim());
}
function assertDenied(reply) {
 assert([-32601,-32602].includes(reply.error?.code),JSON.stringify(reply));
 assert(!reply.result);
}
try{
 fs.mkdirSync(home,{mode:0o700});
 fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`);

 const f=fixture('stock-diagnostics',null);
 client=startMcpClient({root:prepared,configPath:f.config,env:{...clear,...env,REL_AI_MCP_STATE_DIR:f.state,
   NODE_OPTIONS:'--import='+guard},timeoutMs:15000});
 let id=1;client.initialize(id);await client.waitFor(id);
 client.call(++id,'relai_inspect',{workspace,action:'diagnostics'});
 let raw=await client.waitFor(id), body=raw.result?.structuredContent;
 if(body?.status==='running'){
   const operationId=body.operationId;
   assert.match(operationId,/^fallback_[0-9a-f-]+$/);
   for(let attempt=0;attempt<20;attempt++){
    client.call(++id,'relai_work',{workspace,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
    const seen=(await client.waitFor(id)).result?.structuredContent?.backgroundOperation;
    if(seen?.status!=='running'){body=seen?.result;break;}
   }
 }
 assert.equal(body?.ok,true,JSON.stringify(raw));
 assert.equal(body.action,'diagnostics');
 assert.equal(body.diagnosticsExecuted,false);
 for (const name of ['languages','diagnosticCommands','validationCommands','languageServers','next','diagnosticsExecuted']){
  assert(Object.hasOwn(body,name),name);
 }
 f.untouched();
 assert.deepEqual(body.languages,library?{python:1,rust:2,typescript:1}:{javascript:1,python:1,rust:6,typescript:2});
 const ordinary=fixture('linked-diagnostics',null);
 const contrast=fixture('linked-contrast',{name:'synthetic',private:true,scripts:{lint:'eslint src'}},true,
                        {[outside]:'fn outside() {}\n','src/extra.ts':'export const x = 2;\n',
                         ...(library?{'src/main.rs':'fn main() {}\n','src/secret.ts':'export type X = number;\n',
                           ...Object.fromEntries(Array.from({length:9},(_,i)=>['src/file'+i+'.ts','export type X = number;\n']))}:{})});
 const profile={coverage:'explicitFileGrant',verifiedFileCount:grant.length,sourceBytesRead:false,manifestsInspected:false,
                diagnosticCommandsInspected:false,languageServersProbed:false,completeRepositoryEvidence:false};
 let matches=0,refusals=0;
 for(const instance of [ordinary,contrast]){
  const reply=linked(instance,'tools/call',query);
  const names=linked(instance,'tools/list').result.tools;
  const inspection=names.find(t=>t.name==='relai_inspect');
  const actions=inspection?.inputSchema.properties.action.enum||[];
  assert.equal(actions.includes('architecture'),!library);
  if(library){assertDenied(linked(instance,'tools/call',{...query,action:'architecture'}));refusals++;}
  if(mode==='control'){
   assertDenied(reply);
   assert(!actions.includes('diagnostics'));
   continue;
  }
  const details=reply.result?.structuredContent;
  assert.equal(reply.result?.isError,false,JSON.stringify(reply));
  assert.deepEqual(details.languages,body.languages);
  assert.equal(details.action,'diagnostics');
  assert.equal(details.diagnosticsExecuted,false);
  assert.deepEqual(details.readiness,profile);
  for(const field of ['diagnostics','diagnosticCommands','validationCommands','languageServers','index'])assert(!Object.hasOwn(details,field));
  assert.match(details.next,/not checked or run/);
  assert(inspection.inputSchema.properties.action.enum.includes('diagnostics'));
  if(library){
   assert.deepEqual(actions,['diagnostics']);
   assert.deepEqual(Object.keys(inspection.inputSchema.properties).sort(),['action','workspace']);
   assert.equal(inspection.inputSchema.additionalProperties,false);
   assert.equal(inspection.inputSchema.properties.action.const,'diagnostics');
  }else assert.deepEqual(inspection.inputSchema.oneOf.at(-1),{type:'object',additionalProperties:false,required:['workspace','action'],
    properties:{workspace:{type:'string'},action:{type:'string',const:'diagnostics'}}});
  matches++;
 }
 for(const [request,paths] of [
   [query,null],[query,['src/main.rs']],[query,['src/main.rs','src/common/helper.rs']],
   [query,[...grant,'package.json']],[query,[...grant,'src/missing.py']],
   [{...query,path:'src/main.rs'},grant],[{...query,refresh:false},grant],
   [{...query,work_id:'not-a-task'},grant],[{...query,command:'ignored'},grant],
   [{...query,workspace:'outside'},grant]
 ]){
  assertDenied(linked(contrast,'tools/call',request,paths));refusals++;
 }
 if(library){
  for(const [args,paths] of [
   [query,['src/model.rs','src/lib.rs']],[query,['formats/codec.py']],
   [{...query,maxResults:2},grant],[query,[...grant,'src/secret.ts']],
   [query,[...grant,...Array.from({length:9},(_,i)=>'src/file'+i+'.ts')]],
  ]){assertDenied(linked(contrast,'tools/call',args,paths));refusals++;}
 }
 console.log(JSON.stringify({stock:TAG,serviceSha256:pin,mode,fixtureType,actualTaggedOrdinary:true,
   languages:body.languages,matches,refusals,wholeRepoClaim:false,
   fixtureUntouched:true,diagnosticsExecuted:false,noManifestOrProviderEvidence:true}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

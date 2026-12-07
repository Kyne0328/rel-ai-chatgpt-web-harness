// Prove a batch Search -> positional Definition -> exact Read on one unchanged stdio scope.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createInterface} from 'node:readline';
const [tag,prepared,service,pin,mode='candidate']=process.argv.slice(2);
assert.equal(mode,'candidate');
assert.equal(process.version,'v26.8.2');
const digest=x=>createHash('sha256').update(x).digest('hex');
assert.equal(digest(fs.readFileSync(service)),pin);
const tagged='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const git=(...argv)=>spawnSync('/usr/bin/git',['-C',tag,...argv],{env:{PATH:'/usr/bin:/bin',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0',LC_ALL:'C'},maxBuffer:8*1024*1024});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),tagged);
for(const file of ['src/bridge/search.js','src/bridge/queryBatch.js','src/repository/intelligence/queryService.js','src/repository/intelligence/inspection.js','src/repository/intelligence/treeSitter.js','vendor/tree-sitter/rust/tree-sitter-rust.wasm','src/localRepoBridge.ts','src/safety.js','src/bridge/writeGuidance.js','src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json']){
 const x=git('show',tagged+':'+file);assert.equal(x.status,0,file);assert.deepEqual(x.stdout,fs.readFileSync(path.join(prepared,file)),file);
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-same-grant-source-navigation-')),alias='source-navigation';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};const spawn=cp.spawn;for(const k of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[k]=deny;cp.spawn=(file,args,opts)=>{const approved=['= picked()','fn picked('].some(term=>JSON.stringify(args)===JSON.stringify(['grep','-n','-z','-I','--untracked','--no-color','-F','-e',term]));if(file!=='/usr/bin/git'||opts?.shell!==false||opts.cwd!==process.cwd()||!approved)return deny();return spawn(file,args,{...opts,env:{PATH:'',HOME:process.env.HOME,LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0',GIT_CEILING_DIRECTORIES:process.cwd()}})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const label='src/values.rs',labels=[label],shadow='src/other.rs';
const localText='// independent synthetic source file\r\n' +
  'pub fn picked() -> u16 { 42 }\r\n\r\n' +
  'fn caller() -> u16 { let value: u16 = picked(); value + 1 }\r\n';
const selected={[label]:localText};
function makeFixture(kind,more={}){
 const home=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(home,'project'),state=path.join(home,'state'),config=path.join(home,'config.json');
 for(const p of [work,state])fs.mkdirSync(p,{mode:0o700});
 const inputs=[];
 for(const [key,body] of Object.entries({...selected,...more,...(kind==='rust'?{[shadow]:'UNGRANTED_SOURCE_MARKER\n'}:{})})){
  const p=path.join(work,key);fs.mkdirSync(path.dirname(p),{recursive:true,mode:0o700});fs.writeFileSync(p,body,{mode:0o600});inputs.push(p);
 }
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[alias]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 inputs.push(config);const sums=inputs.map(p=>digest(fs.readFileSync(p)));
 return {home,work,state,config,unchanged:()=>assert.deepEqual(inputs.map(p=>digest(fs.readFileSync(p))),sums)};
}
async function run(kind,f,grant,callback){
 const env={HOME:f.home,TMPDIR:root,PATH:'',LC_ALL:'C',XDG_CONFIG_HOME:f.home,XDG_STATE_HOME:f.home,REL_AI_MCP_CONFIG:f.config,
 REL_AI_MCP_STATE_DIR:f.state,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 if(kind==='stock')env.NODE_OPTIONS='--import='+guard;
 else if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const child=spawn(kind==='stock'?process.execPath:service,kind==='stock'?[path.join(prepared,'bin/rel-ai-mcp.js')]:['--stdio','--config',f.config],{cwd:f.work,env,stdio:['pipe','pipe','pipe']});
 const lines=createInterface({input:child.stdout}),iterator=lines[Symbol.asyncIterator]();let id=0,errors='',timeout=false;
 child.stderr.on('data',chunk=>errors+=chunk.toString().slice(0,1000));
 const timer=setTimeout(()=>{timeout=true;child.kill();},18000),closed=once(child,'close');
 async function call(name,args={}){
  const method=name?'tools/call':'server/discover',params=name?{name,arguments:args}:{};
  params._meta={'io.modelcontextprotocol/protocolVersion':'2026-07-28','io.modelcontextprotocol/clientInfo':{name:'fixture',version:'1'},'io.modelcontextprotocol/clientCapabilities':{}};
  child.stdin.write(JSON.stringify({jsonrpc:'2.0',id:++id,method,params})+'\n');
  const row=await iterator.next();assert(!row.done,timeout?'stdio timed out':errors);
  const parsed=JSON.parse(row.value);assert.equal(parsed.id,id);assert(!row.value.includes('UNGRANTED_SOURCE_MARKER'));
  return parsed;
 }
 try{
  const init=await call();assert(init.result,JSON.stringify(init));
  const result=await callback(call);child.stdin.end();
  const [code]=await closed;assert.equal(code,0,errors);f.unchanged();return result;
 }finally{clearTimeout(timer);if(child.exitCode==null&&!child.killed)child.kill();lines.close();}
}
const body=reply=>{assert(!reply.error&&!reply.result?.isError,JSON.stringify(reply));assert(reply.result.structuredContent?.ok);return reply.result.structuredContent;};
async function follow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
  const scope={workspace:alias};
  const initial=body(await call('relai_search',{...scope,action:'text',queries:['= picked()','fn picked('],fixed:true,contextBefore:0,contextAfter:0}));
  assert.equal(initial.queryCount,2);assert.equal(initial.uniqueFileCount,1);
  const [use,definition]=initial.results;
  function select(result){
   assert.equal(result.matches.length,1);assert.equal(result.files.length,1);
   const [match]=result.matches,[file]=result.files;
   assert.equal(match.path,file.path);assert.deepEqual(file.ranges[0].matchLines,[match.line]);assert.equal(file.sha256,digest(localText));
   return {path:match.path,line:match.line,text:match.text,hash:file.sha256};
  }
  const ref=select(use),decl=select(definition);
  const symbol=/= ([A-Za-z][a-zA-Z0-9]*)\(\)/.exec(ref.text)?.[1];assert.equal(symbol,'picked');
  const column=ref.text.indexOf(symbol)+1;assert(column>1);
  const query={...scope,action:'definition',path:ref.path,symbol,line:ref.line,column};
  let reply=await call('relai_inspect',query);
  let inspect=reply.result?.structuredContent;
  if(kind==='stock'&&inspect?.status==='running'){
   const id=inspect.operationId;assert.match(id,/^fallback_[0-9a-f-]+$/);
   for(let i=0;i<20;i++){
    const observation=(await call('relai_work',{...scope,action:'result',operationId:id,waitMs:500,maxResponseBytes:262144})).result?.structuredContent?.backgroundOperation;
    if(observation?.status!=='running'){inspect=observation?.result;break;}
   }
  }
  assert.equal(inspect?.ok,true,JSON.stringify(reply));assert.equal(inspect?.action,'definition');
  assert.equal(inspect.fallbackResultKind,'symbol');assert.equal(inspect.definitionCount,1);
  const [found]=inspect.definitions;
  assert.equal(found.name,symbol);assert.equal(found.path,decl.path);assert.equal(found.line,decl.line);assert.equal(found.sourceSha256,decl.hash);
  if(kind==='rust'){
   assert.deepEqual(inspect.anchor,{path:ref.path,line:ref.line,column,classification:'call'});assert.equal(inspect.languageServerAttempted,false);
  }
  const ranges=[{path:ref.path,startLine:ref.line,endLine:ref.line},{path:found.path,startLine:found.line,endLine:found.endLine}];
  const read=body(await call('relai_read',{...scope,ranges,maxBytes:1000,guidanceMode:'none'}));
  assert.equal(read.returnedCount,2);assert.deepEqual(read.skipped,[]);
  assert.deepEqual(read.items.map(item=>item.path),[ref.path,found.path]);
  for(const [i,row] of ranges.entries()){
   const item=read.items[i];assert.equal(item.sha256,ref.hash);assert.equal(item.lineRange.startLine,row.startLine);
   assert.equal(item.lineRange.endLine,row.endLine);assert.equal(item.content,localText.split('\r\n').slice(row.startLine-1,row.endLine).join('\r\n')+'\r\n');
  }
  if(kind==='rust'){
   const invalid=await call('relai_read',{...scope,ranges:[ranges[0],{path:shadow,startLine:1,endLine:1}],maxBytes:1000,guidanceMode:'none'});
   assert(invalid.error||invalid.result?.isError);assert(!invalid.result?.structuredContent?.items?.length);
  }
  return {ref,decl,definition:{name:found.name,path:found.path,line:found.line,column:found.column,endLine:found.endLine,endColumn:found.endColumn,sha256:found.sourceSha256},reads:read.items.map(({path,content,sha256,lineRange,returnedBytes})=>({path,content,sha256,lineRange,returnedBytes}))};
 });
}
try{
 const taggedEvidence=await follow('stock'),ported=await follow('rust');
 assert.deepEqual(ported,taggedEvidence);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,singleProcessPerImplementation:true,exactGrantSize:1,groupedSearchTerms:2,receiptDerivedDefinition:true,exactOrderedReadWindows:ported.reads.length,wrongPathRefused:true}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

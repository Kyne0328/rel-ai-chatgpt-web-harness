// Pin tagged ordinary Read guidance validation and a same-session editor repair on two exact files.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createInterface} from 'node:readline';
const [tag,prepared,service,pin,mode='candidate']=process.argv.slice(2);
assert.match(pin,/^[0-9a-f]{64}$/);
assert(['prior','candidate'].includes(mode));
assert.equal(process.version,'v26.8.2');
const digest=x=>createHash('sha256').update(x).digest('hex');
assert.equal(digest(fs.readFileSync(service)),pin);
assert.equal(digest(fs.readFileSync(process.execPath)),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
const tagged='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const git=(...argv)=>spawnSync('/usr/bin/git',['-C',tag,...argv],{env:{PATH:'/usr/bin:/bin',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0',LC_ALL:'C'},maxBuffer:8*1024*1024});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),tagged);
for(const file of ['src/localRepoBridge.ts','src/safety.js','src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json','src/mcp/results.js','src/tools/operationDefinitionValues.js']){
 const x=git('show',tagged+':'+file);assert.equal(x.status,0,file);assert.deepEqual(x.stdout,fs.readFileSync(path.join(prepared,file)),file);
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-read-validation-probe-')),alias='read-validation-fixture';
const guard=path.join(root,'guard.mjs');
// Do not run helper commands, fetch, or use a host profile when taking the reference snapshot.
fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const note='notes/guide.md', cfg='src/options.yaml';
const selected={[note]:'# Synthetic guide\r\nvalue = yes ✓\r\n',[cfg]:'enabled: true\r\n# summary\r\n'};
const labels=[note,cfg];
const shadow='notes/unlisted.txt',blocked='.env.synthetic';
function makeFixture(kind,more={}){
 const home=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(home,'project'),state=path.join(home,'state'),config=path.join(home,'config.json');
 for(const p of [work,state])fs.mkdirSync(p,{mode:0o700});
 const inputs=[];
 for(const [key,body] of Object.entries({...selected,...more,...(kind==='rust'?{[shadow]:'UNGRANTED_SOURCE_MARKER\n',[blocked]:'EXCLUDED_LABEL_MARKER\n'}:{})})){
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
  const parsed=JSON.parse(row.value);assert.equal(parsed.id,id);
  return parsed;
 }
 try{
  const init=await call();assert(init.result,JSON.stringify(init));
  const result=await callback(call);child.stdin.end();
  const [code]=await closed;assert.equal(code,0,errors);f.unchanged();return result;
 }finally{
  clearTimeout(timer);
  if(child.exitCode==null&&!child.killed)child.kill();
  await closed;
  lines.close();
 }
}

const enumError='data/guidanceMode must be equal to one of the allowed values';
const typed='data/guidanceMode must be string, '+enumError;
const range={path:cfg,startLine:1,endLine:1};
const cases=[
 [{guidanceMode:'compcat'},enumError],
 [{guidanceMode:' FULL '},enumError],
 [{guidanceMode:''},enumError],
 [{guidanceMode:1},typed],
 [{guidanceMode:null},typed],
 [{guidanceMode:false},typed],
 [{guidanceMode:['full']},typed],
 [{guidanceMode:'compcat',startLine:0},enumError],
 [{guidanceMode:'compcat',ranges:[{path:cfg,startLine:2,endLine:1}]},enumError],
 [{guidanceMode:{type:'SOURCE_DO_NOT_ECHO'},maxBytes:'1000',startLine:'1',endLine:'3',ranges:[{path:cfg,endLine:'2'}]},
  'data/maxBytes must be number, data/startLine must be number, data/endLine must be number, data/ranges/0/endLine must be number, '+typed],
];
const expected=issue=>({isError:true,content:[{type:'text',text:'Input validation error: Invalid arguments for tool relai_read: '+issue}]});
const pinned=(reply)=>{
 assert(!reply.error&&!reply.result?.isError,JSON.stringify(reply));
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=reply.result.structuredContent;
 assert.equal(structuredContent.ok,true);
 return {structuredContent,content:reply.result.content,isError:reply.result.isError};
};
function errorBody(kind,answer){
 assert.equal(answer.error,undefined);
 const {resultType,_meta,...payload}=answer.result;
 assert.equal(resultType,'complete');
 if(kind==='stock'){
  assert(!Object.hasOwn(payload,'cacheScope'));assert(!Object.hasOwn(payload,'ttlMs'));
  return payload;
 }
 // Read keeps private, zero-TTL local transport metadata on errors.
 // Assert it on the untouched result before comparing only the error body.
 const {cacheScope,ttlMs,...body}=payload;
 assert.equal(cacheScope,'private');assert.equal(ttlMs,0);
 return body;
}
async function flow(kind){
 return run(kind,makeFixture(kind),kind==='rust'?[...labels,blocked]:labels,async call=>{
  const base={workspace:alias,paths:labels,maxBytes:1000};
  const invalid=[];
  for(const [request,message] of cases){
   const answer=await call('relai_read',{...base,...request});
   const wire=JSON.stringify(answer); assert(!wire.includes('SOURCE_DO_NOT_ECHO'));assert(!wire.includes('Synthetic guide'));assert(!wire.includes('enabled: true'));
   if(process.env.RELAI_WITNESS_RAW==='1')console.error(JSON.stringify({kind,answer}));
   if(kind==='rust'&&mode==='prior'){
    assert(answer.error||answer.result?.isError);
    assert.notDeepEqual(answer.error??errorBody(kind,answer),expected(message));
   }else assert.deepEqual(errorBody(kind,answer),expected(message));
   invalid.push(message);
  }
  // Correct only the typo: preserve the two current windows and request order.
  const read={...base,ranges:[range],startLine:2,endLine:2};
  const guidance=['compact','full','none'],retries=[];
  for(const guidanceMode of guidance){
   const response=pinned(await call('relai_read',{...read,guidanceMode}));
   assert.equal(response.structuredContent.requestedCount,2);
   assert.deepEqual(response.structuredContent.skipped,[]);
   const rows=response.structuredContent.items;
   assert.deepEqual(rows.map(r=>[r.path,r.lineRange.startLine,r.content,r.sha256]),[
    [note,2,'value = yes ✓\r\n',digest(selected[note])],[cfg,1,'enabled: true\r\n',digest(selected[cfg])]
   ]);
   assert(rows.every(r=>Object.hasOwn(r,'writeGuidance')===(guidanceMode==='full')));
   retries.push(response);
  }
  let denied=0;
  if(kind==='rust')for(const request of [
   {...base,paths:[note,shadow]},{...base,paths:[note,blocked]},{...base,workspace:'other'},
   {...base,paths:['notes']},{...base,asResource:true},{...base,ranges:[{path:shadow,startLine:1}]}
  ]){
   const answer=await call('relai_read',{...request,guidanceMode:'compcat'});
   assert.deepEqual(answer.error,{code:-32602,message:request.asResource?'File resource unavailable.':'Read denied or file unavailable.'});denied++;
  }
  return {invalid,retries,denied};
 });
}
try {
 const stock=await flow('stock'),rust=await flow('rust');
 assert.deepEqual(rust.invalid,stock.invalid);assert.deepEqual(rust.retries,stock.retries);
 assert.equal(rust.denied,6);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({result:'pass',mode,release:tagged,rustSha256:pin,
  invalidGuidanceReceipts:rust.invalid.length,matchedTaggedInvalidReceipts:mode==='candidate'?rust.invalid.length:0,
  matchedSameSessionOrdinaryReads:rust.retries.length,protectedRefusals:rust.denied}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

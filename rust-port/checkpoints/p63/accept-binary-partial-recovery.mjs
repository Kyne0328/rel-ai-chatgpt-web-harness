// Exercise partial Read and exact same-session recovery on one initially binary-looking file.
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
for(const file of ['src/localRepoBridge.ts','src/safety.js','src/bridge/writeGuidance.js','src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json']){
 const x=git('show',tagged+':'+file);assert.equal(x.status,0,file);assert.deepEqual(x.stdout,fs.readFileSync(path.join(prepared,file)),file);
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-binary-partial-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const labels=['src/alpha.txt','src/beta.txt','src/gamma.txt'];
const [a,b,c]=labels;
const rows={
 [a]:['alpha café','A second',''],
 [b]:['beta header','b synthetic BINARY_SOURCE_CANARY',''],
 [c]:['gamma header','C snow 雪🧭','']
};
const desired=Object.fromEntries(labels.map(p=>[p,rows[p].join('\r\n')]));
const selected={...desired,[b]:desired[b].replace('synthetic','syntheti\0')};
assert.equal(Buffer.byteLength(selected[b]),Buffer.byteLength(desired[b]));
const shadow='unlisted-project-file.txt';
function makeFixture(kind,more={}){
 const home=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(home,'project'),state=path.join(home,'state'),config=path.join(home,'config.json');
 for(const p of [work,state])fs.mkdirSync(p,{mode:0o700});
 const inputs=[];
 for(const [key,body] of Object.entries({...selected,...more,...(kind==='rust'?{[shadow]:'UNGRANTED_SOURCE_MARKER\n'}:{})})){
  const p=path.join(work,key);fs.mkdirSync(path.dirname(p),{recursive:true,mode:0o700});fs.writeFileSync(p,body,{mode:0o600});inputs.push(p);
 }
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[alias]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 inputs.push(config);const sums=inputs.map(p=>digest(fs.readFileSync(p)));
 return {home,work,state,config,replace:(key,body)=>{
  assert.equal(key,b);const dest=path.join(work,key),i=inputs.indexOf(dest);assert(i>=0);
  assert.equal(digest(fs.readFileSync(dest)),sums[i]);const tmp=dest+'.fixture-new';
  fs.writeFileSync(tmp,body,{mode:0o600,flag:'wx'});fs.renameSync(tmp,dest);sums[i]=digest(body);
 },unchanged:()=>assert.deepEqual(inputs.map(p=>digest(fs.readFileSync(p))),sums)};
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
 }finally{clearTimeout(timer);if(child.exitCode==null&&!child.killed)child.kill();lines.close();}
}
const view=reply=>{
 assert(!reply.error&&reply.result?.structuredContent, JSON.stringify(reply));
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=reply.result.structuredContent;
 return {content:reply.result.content,isError:reply.result.isError,structuredContent};
};
const which=(p,line)=>({path:p,startLine:line,endLine:line});
function checkRows(reply,ordered){
 const v=reply.structuredContent;
 assert.equal(v.returnedCount,ordered.length);
 assert.equal(v.items.length,ordered.length);
 for(const [i,row] of v.items.entries()){
  const {path:p,startLine:l}=ordered[i],text=desired[p];
  assert.equal(row.path,p);assert.equal(row.sha256,digest(text));assert.equal(row.bytes,Buffer.byteLength(text));
  assert.equal(row.content,rows[p][l-1]+'\r\n');
  assert.equal(row.returnedBytes,Buffer.byteLength(row.content));
  assert.equal(row.truncated,false);assert.deepEqual(row.lineRange,{startLine:l,endLine:l,totalLines:rows[p].length});
 }
}
async function flow(kind){
 const f=makeFixture(kind);
 return run(kind,f,labels,async call=>{
  const params={workspace:alias,guidanceMode:'none',maxBytes:1000};
  const request=async ranges=>view(await call('relai_read',{...params,ranges}));
  const q=[which(c,2),which(b,2),which(a,1),which(b,1)];
  const before=await request(q);
  const v=before.structuredContent;
  assert(v.ok);assert.equal(before.isError,false);assert.equal(v.partial,true);assert.equal(v.requestedCount,4);
  assert.deepEqual(v.skipped,[{path:b,reason:'binary-looking file'},{path:b,reason:'binary-looking file'}]);
  checkRows(before,[q[0],q[2]]);
  assert(!JSON.stringify(before).includes('BINARY_SOURCE_CANARY'));
  const skipped=await request(v.skipped.map(({path},i)=>which(path,i+1)));
  assert(skipped.isError);
  assert(!skipped.structuredContent.ok);
  assert.equal(skipped.structuredContent.partial,undefined);
  assert.equal(skipped.structuredContent.requestedCount,2);
  assert.deepEqual(skipped.structuredContent.skipped,v.skipped);
  checkRows(skipped,[]);
  assert(!JSON.stringify(skipped).includes('BINARY_SOURCE_CANARY'));
  f.replace(b,desired[b]);
  const retry=await request(q),r=retry.structuredContent;
  assert(!retry.isError);assert(r.ok);assert.equal(r.partial,undefined);assert.deepEqual(r.skipped,[]);
  checkRows(retry,q);
  assert.equal(r.items[1].sha256,r.items[3].sha256);
  assert.deepEqual(r.items[0],v.items[0]);assert.deepEqual(r.items[2],v.items[1]);
  if(kind==='rust'){
   const denied=await call('relai_read',{...params,ranges:[q[0],which(shadow,1)]});
   assert(denied.error||denied.result?.isError);assert(!denied.result?.structuredContent?.items?.length);
   assert(!JSON.stringify(denied).includes('UNGRANTED_SOURCE_MARKER'));
  }
  return [before,skipped,retry];
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');assert.deepEqual(candidate,reference);
 assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionCallsPerTransport:3,exactFileReceipts:6,
  partialBeforeRepair:true,allBinaryRefused:true,binaryBytesNeverReturned:true,digestsAndCRLFExact:true,
  mixedGrantDenied:1,pathsWereAlreadyGranted:3}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

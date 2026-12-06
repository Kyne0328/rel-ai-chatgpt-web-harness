// Verify the genuine 1.3.0 and Rust stdio BOM/CRLF two-file Read continuation paths on synthetic inputs.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-bom-continue-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const labels=['src/alpha.txt','src/beta.txt'];
const [a,b]=labels;
const rows={
 [a]:['\uFEFF'+'a'.repeat(996)+'🧭 BOM row A','a spare','a last'],
 [b]:['b intro','b'.repeat(997)+'雪🧭 broad row B','b résumé 🧭 narrow','b tail']
};
const selected=Object.fromEntries(labels.map(p=>[p,rows[p].join('\r\n')+'\r\n']));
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
 }finally{clearTimeout(timer);if(child.exitCode==null&&!child.killed)child.kill();lines.close();}
}
const body=reply=>{assert(!reply.error&&!reply.result?.isError,JSON.stringify(reply));assert(reply.result.structuredContent?.ok);return reply.result.structuredContent;};
const staticReply=reply=>{
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=body(reply);
 return {content:reply.result.content,isError:reply.result.isError,structuredContent};
};
const window=(path,startLine,endLine)=>({path,startLine,endLine});
const bytes=x=>Buffer.byteLength(x,'utf8');
function checkIdentity(row,label){
 assert.equal(row.type,'file');assert.equal(row.path,label);assert.equal(row.bytes,bytes(selected[label]));
 assert.equal(row.sha256,digest(selected[label]));assert.equal(row.returnedBytes,bytes(row.content));
 assert.equal(row.lineCount,rows[label].length+1);
}
const base={workspace:alias,guidanceMode:'none'};
async function flow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
  const results=[];let refusals=0;
  for(const [i,order] of [labels,[b,a]].entries()){
   const ranges=order.map(p=>p===a?window(a,1,2):window(b,2,4));
   const broad=staticReply(await call('relai_read',{...base,ranges,maxBytes:1000}));
   const before=broad.structuredContent.items;
   assert.equal(broad.structuredContent.returnedCount,2);
   assert.deepEqual(broad.structuredContent.skipped,[]);assert(broad.structuredContent.truncated);
   assert.deepEqual(before.map(x=>x.path),order);
   for(const [i,r] of before.entries()){
    checkIdentity(r,order[i]);assert(r.truncated);assert(r.hint.includes('startLine/endLine'));
    assert.equal(r.lineRange.startLine,ranges[i].startLine);assert.equal(r.lineRange.endLine,ranges[i].endLine);
    assert.equal(r.content,r.path===a?'\uFEFF'+'a'.repeat(996):'b'.repeat(997)+'雪');
   }
   const target=before.map(r=>({path:r.path,line:r.lineRange.startLine+(r.path===b?1:0),sha256:r.sha256}));
   for(const r of before)assert(target.find(t=>t.path===r.path).line<=r.lineRange.endLine);
   // This request is built only from the emitted labels/ranges, not from the
   // expected fixture input. It combines a default and one exact override.
   const [x,y]=target;
   const follow={...base,paths:target.map(t=>t.path),startLine:x.line,endLine:x.line,
    ranges:[window(y.path,y.line,y.line)],maxBytes:2000};
   const narrow=staticReply(await call('relai_read',follow));const receipt=narrow.structuredContent;
   assert.equal(receipt.requestedCount,2);assert.equal(receipt.returnedCount,2);
   assert.deepEqual(receipt.skipped,[]);assert.equal(receipt.truncated,undefined);
   for(const [i,r] of receipt.items.entries()){
    const t=target[i];checkIdentity(r,t.path);assert.equal(r.sha256,t.sha256);assert.equal(r.truncated,false);
    assert.equal(r.hint,undefined);assert.equal(r.content,rows[t.path][t.line-1]+'\r\n');
    assert.deepEqual(r.lineRange,{startLine:t.line,endLine:t.line,totalLines:rows[t.path].length+1});
    if(r.path===a)assert(r.content.startsWith('\uFEFF'));
   }
   const normalized=staticReply(await call('relai_read',{...base,ranges:target.map(t=>window(t.path,t.line,t.line)),maxBytes:2000}));
   assert.deepEqual(normalized,narrow);
   if(kind==='rust'&&i===0){
    const refused=await call('relai_read',{...follow,ranges:[window(shadow,y.line,y.line)]});
    assert(refused.error||refused.result?.isError);assert(!refused.result?.structuredContent?.items?.length);
    assert(!JSON.stringify(refused).includes('UNGRANTED_SOURCE_MARKER'));
    refusals++;
   }
   results.push({broad,narrow,bytes:receipt.items.map(r=>r.returnedBytes)});
  }
  return {results,refusals};
 });
}
try{
 const taggedRun=await flow('stock'),linked=await flow('rust');
 assert.deepEqual(linked.results,taggedRun.results);assert.equal(linked.refusals,1);
 assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({mode,tagged,serviceSha256:pin,matchedWorkflows:linked.results.length,
  callsPerWorkflow:3,newOrderedReceipts:12,returnedContinuationBytes:linked.results.map(r=>r.bytes),
  refusedMixedGrantBatch:linked.refusals,bomPreserved:true,crlfPreserved:true,exactDigests:true,
  excludedEnvelope:['server identity','cacheScope','ttlMs','runtime timing']}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

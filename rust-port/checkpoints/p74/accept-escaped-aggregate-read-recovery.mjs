// Full exact-grant batch at the ordinary aggregate byte budget; derive narrower Unicode lines from the clipped receipts.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-escaped-read-budget-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const labels=Array.from({length:96},(_,i)=>'logs/fixture-'+String(i+1).padStart(3,'0')+'.txt');
const escaped=String.fromCharCode(92,34).repeat(512);
const rows=Object.fromEntries(labels.map((p,i)=>[p,[escaped+' long row '+(i+1),'selected café 雪 🧭 '+(i+1),'tail','']]));
const selected=Object.fromEntries(labels.map(p=>[p,rows[p].join('\r\n')]));
const shadow='logs/ungranted.txt', bytes=x=>Buffer.byteLength(x,'utf8');
assert.equal(bytes(escaped),1024);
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
const range=(path,line)=>({path,startLine:line,endLine:line});
function check(item,p,body,isClipped){
 assert.equal(item.path,p);assert.equal(item.sha256,digest(selected[p]));assert.equal(item.bytes,bytes(selected[p]));
 assert.equal(item.lineCount,rows[p].length);assert.equal(item.content,body);
 assert.equal(item.returnedBytes,bytes(body));assert.equal(item.truncated,isClipped);
 assert.equal(Boolean(item.hint),isClipped);
}
async function flow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
  const base={workspace:alias,maxBytes:1024,guidanceMode:'none'};
  const read=async args=>staticReply(await call('relai_read',{...base,...args}));
  const paths=[...labels.slice(32),...labels.slice(0,32)].reverse();
  const broad=await read({paths,maxEntries:1}),r=broad.structuredContent;
  assert.equal(r.requestedCount,96);assert.equal(r.returnedCount,96);assert.deepEqual(r.skipped,[]);assert(r.truncated);
  for(const [i,p] of paths.entries()){
   check(r.items[i],p,escaped,true);assert.equal(r.items[i].lineRange,undefined);
  }
  const budget=r.items.reduce((n,x)=>n+x.returnedBytes,0);
  assert.equal(budget,96*1024);
  const serialized=bytes(JSON.stringify(r));assert(serialized>196608&&serialized<512*1024);
  const targets=[95,45,10,0].map(i=>r.items[i]);
  for(const t of targets)assert(t.hint.includes('startLine/endLine'));
  const derived=targets.map(t=>range(t.path,t.lineCount-2));
  const narrower=await read({paths:targets.map(t=>t.path),ranges:derived}),n=narrower.structuredContent;
  assert.equal(n.requestedCount,4);assert.equal(n.returnedCount,4);assert.deepEqual(n.skipped,[]);assert(!n.truncated);
  for(const [i,t] of targets.entries()){
   const p=t.path,l=derived[i].startLine,result=n.items[i];
   check(result,p,rows[p][l-1]+'\r\n',false);assert.equal(result.sha256,t.sha256);
   assert.deepEqual(result.lineRange,{startLine:l,endLine:l,totalLines:rows[p].length});
  }
  let denied=0;
  if(kind==='rust')for(const q of [
   {paths:targets.map(t=>t.path),ranges:derived,maxEntries:1},
   {ranges:[...derived,range(shadow,1)]}
  ]){
   const result=await call('relai_read',{...base,...q});
   assert(result.error||result.result?.isError);assert(!result.result?.structuredContent?.items?.length);
   assert(!JSON.stringify(result).includes('UNGRANTED_SOURCE_MARKER'));denied++;
  }
  return {receipts:[broad,narrower],budget,serialized,denied};
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');assert.deepEqual(candidate.receipts,reference.receipts);
 assert.equal(candidate.serialized,reference.serialized);
 assert.equal(candidate.denied,2);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionSuccessfulCallsPerTransport:2,
  matchedFileReceipts:100,exactGrantedFiles:96,returnedContentBytes:candidate.budget,
  encodedStructuredBytes:candidate.serialized,inertDirectoryCapOnFullGrant:true,narrowedUnicodeAndCRLF:true,unchangedRefusals:candidate.denied}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

// Verify Read refresh on an in-place exact-grant edit that preserves file size, inode and mtime.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-inplace-mtime-read-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const label='notes/editor.txt', labels=[label], shadow='notes/not-granted.txt';
const original='header café\r\nmode = old  next = stable 🧭\r\ntail 雪 value\r\n';
const edited  ='header café\r\nmode = new\r\nnext = stable 🧭\r\ntail 雪 value\r\n';
const selected={[label]:original};
const bytes=x=>Buffer.byteLength(x,'utf8');
assert.equal(bytes(original),bytes(edited));assert.notEqual(digest(original),digest(edited));
function makeFixture(kind,more={}){
 const home=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(home,'project'),state=path.join(home,'state'),config=path.join(home,'config.json');
 for(const p of [work,state])fs.mkdirSync(p,{mode:0o700});
 const inputs=[];
 for(const [key,body] of Object.entries({...selected,...more,...(kind==='rust'?{[shadow]:'UNGRANTED_SOURCE_MARKER\n'}:{})})){
  const p=path.join(work,key);fs.mkdirSync(path.dirname(p),{recursive:true,mode:0o700});fs.writeFileSync(p,body,{mode:0o600});inputs.push(p);
 }
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[alias]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 inputs.push(config);const sums=inputs.map(p=>digest(fs.readFileSync(p)));
 const f=path.join(work,label),point=1700000000;
 fs.utimesSync(f,point,point);const stat=fs.statSync(f,{bigint:true});
 const sameStamp=()=>{
  const now=fs.statSync(f,{bigint:true});
  assert.equal(now.mtimeNs,stat.mtimeNs);assert.equal(now.ino,stat.ino);assert.equal(now.size,stat.size);
 };
 return {home,work,state,config,
  edit:text=>{fs.writeFileSync(f,text,{flag:'w'});fs.utimesSync(f,point,point);sameStamp();},
  unchanged:()=>{sameStamp();assert.deepEqual(inputs.map(p=>digest(fs.readFileSync(p))),sums);}
 };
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
const which=(path,startLine,endLine=startLine)=>({path,startLine,endLine});
function check(reply,actual,ranges){
 const result=reply.structuredContent,rows=actual.split('\r\n');
 assert.equal(result.requestedCount,ranges.length);assert.equal(result.returnedCount,ranges.length);
 assert.deepEqual(result.skipped,[]);assert.equal(result.truncated,undefined);
 for(const [i,q] of ranges.entries()){
  const r=result.items[i];assert.equal(r.path,label);assert.equal(r.sha256,digest(actual));
  assert.equal(r.bytes,bytes(actual));assert.equal(r.returnedBytes,bytes(r.content));assert.equal(r.lineCount,rows.length);
  assert.equal(r.content,rows[q.startLine-1]+'\r\n');assert.equal(r.truncated,false);
  assert.deepEqual(r.lineRange,{startLine:q.startLine,endLine:q.endLine,totalLines:rows.length});
  assert.deepEqual(r.writeGuidance.fileShape,{bytes:bytes(actual),lineCount:rows.length,extension:'.txt',interpolationMarkers:0});
 }
}
async function flow(kind){
 const f=makeFixture(kind);
 return run(kind,f,labels,async call=>{
  const base={workspace:alias,maxBytes:1000,guidanceMode:'full'};
  const read=async ranges=>staticReply(await call('relai_read',{...base,ranges}));
  const warm=[which(label,2),which(label,3)],first=await read(warm);
  check(first,original,warm);
  const saved=first.structuredContent.items.map(row=>which(row.path,row.lineRange.startLine,row.lineRange.endLine));
  f.edit(edited);
  const refreshed=await read(saved);
  check(refreshed,edited,saved);
  const oldTail=first.structuredContent.items[1],current=refreshed.structuredContent.items[1];
  assert(new Set(refreshed.structuredContent.items.map(item=>item.sha256)).size===1);
  assert.notEqual(oldTail.content,current.content);assert.notEqual(oldTail.sha256,current.sha256);
  assert.equal(current.lineCount,oldTail.lineCount+1);
  const moved=[which(current.path,current.lineRange.endLine+1)];
  const located=await read(moved);check(located,edited,moved);
  assert.equal(located.structuredContent.items[0].content,oldTail.content);
  assert.equal(located.structuredContent.items[0].sha256,current.sha256);
  let refused=0;
  if(kind==='rust'){
    const denied=await call('relai_read',{...base,ranges:[moved[0],which(shadow,1)]});
    assert(denied.error||denied.result?.isError);assert(!denied.result?.structuredContent?.items?.length);
    assert(!JSON.stringify(denied).includes('UNGRANTED_SOURCE_MARKER'));refused++;
  }
  f.edit(original);
  const restored=await read(saved);assert.deepEqual(restored,first);
  return {replies:[first,refreshed,located,restored],refused};
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');assert.deepEqual(candidate.replies,reference.replies);
 assert.equal(candidate.refused,1);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionSuccessfulCallsPerTransport:4,matchedFileReceipts:7,
  sameInodeSizeAndMtime:true,bytes:bytes(original),lineCountBefore:4,lineCountAfter:5,
  freshDigestsAndGuidanceAfterEdit:true,refoundShiftedLine:true,originalReceiptRestored:true,unchangedRefusals:candidate.refused}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

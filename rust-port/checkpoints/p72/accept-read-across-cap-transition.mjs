// Same-session Read must not retain stale metadata when a granted file crosses the ordinary size ceiling.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-read-cap-transition-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const label='notes/ledger.txt',labels=[label],shadow='notes/not-granted.txt';
const byteLength=x=>Buffer.byteLength(x,'utf8');
const prefix='header\r\nStable café 🧭 line\r\n';
const original=prefix+'x'.repeat(96*1024-byteLength(prefix));
const newLine='New appendix 雪 added\r\n';
const grown=original+'\r\n'+newLine+'y'.repeat(63331);
const selected={[label]:original};
assert.equal(byteLength(original),96*1024);
assert(byteLength(grown)>96*1024&&byteLength(grown)<256*1024);
function makeFixture(kind,more={}){
 const home=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(home,'project'),state=path.join(home,'state'),config=path.join(home,'config.json');
 for(const p of [work,state])fs.mkdirSync(p,{mode:0o700});
 const inputs=[];
 for(const [key,body] of Object.entries({...selected,...more,...(kind==='rust'?{[shadow]:'UNGRANTED_SOURCE_MARKER\n'}:{})})){
  const p=path.join(work,key);fs.mkdirSync(path.dirname(p),{recursive:true,mode:0o700});fs.writeFileSync(p,body,{mode:0o600});inputs.push(p);
 }
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[alias]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 inputs.push(config);const sums=inputs.map(p=>digest(fs.readFileSync(p)));
 const target=path.join(work,label),originalInode=fs.statSync(target).ino;
 return {home,work,state,config,
  set:body=>{fs.writeFileSync(target,body);assert.equal(fs.statSync(target).ino,originalInode);},
  unchanged:()=>assert.deepEqual(inputs.map(p=>digest(fs.readFileSync(p))),sums)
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
function check(row,txt,line,expected,totalLines){
 assert.equal(row.path,label);assert.equal(row.bytes,byteLength(txt));assert.equal(row.sha256,digest(txt));
 assert.deepEqual(row.lineRange,{startLine:line,endLine:line,totalLines});
 assert.equal(row.lineCount,totalLines);assert.equal(row.content,expected);
 assert.equal(row.returnedBytes,byteLength(expected));assert.equal(row.truncated,false);
 assert(row.writeHint);
}
async function flow(kind){
 const fixture=makeFixture(kind);
 return run(kind,fixture,labels,async call=>{
  const base={workspace:alias,maxBytes:2048,guidanceMode:'compact'};
  const read=async ranges=>staticReply(await call('relai_read',{...base,ranges}));
  const before=await read([which(label,2)]),first=before.structuredContent.items[0];
  assert.equal(before.structuredContent.returnedCount,1);
  check(first,original,2,'Stable café 🧭 line\r\n',3);
  const saved=which(first.path,first.lineRange.startLine,first.lineRange.endLine);
  fixture.set(grown);
  const during=await read([which(first.path,first.lineCount+1),saved]),receipt=during.structuredContent;
  assert.equal(receipt.requestedCount,2);assert.equal(receipt.returnedCount,2);assert.deepEqual(receipt.skipped,[]);
  const [added,current]=receipt.items;
  check(added,grown,4,newLine,5);check(current,grown,2,first.content,5);
  assert.notEqual(current.sha256,first.sha256);assert.equal(current.sha256,added.sha256);
  let denied=0;
  if(kind==='rust')for(const q of [
    {workspace:alias,ranges:[saved],guidanceMode:'compact'},
    {...base,paths:[first.path],startLine:2},
    {...base,ranges:[saved,which(shadow,1)]}
  ]){
    const response=await call('relai_read',q);
    assert(response.error||response.result?.isError);assert(!response.result?.structuredContent?.items?.length);
    assert(!JSON.stringify(response).includes('UNGRANTED_SOURCE_MARKER'));denied++;
  }
  fixture.set(original);
  const restored=await read([saved]);assert.deepEqual(restored,before);
  return {replies:[before,during,restored],denied};
 });
}
try{
 const tag=await flow('stock'),rust=await flow('rust');assert.deepEqual(rust.replies,tag.replies);
 assert.equal(rust.denied,3);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionSuccessfulCallsPerTransport:3,matchedFileReceipts:4,
  originalBytes:byteLength(original),grownBytes:byteLength(grown),sameInode:true,
  freshDigestsAndLineMetadataAcrossCap:true,restoredReceiptExact:true,unchangedRefusals:rust.denied}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

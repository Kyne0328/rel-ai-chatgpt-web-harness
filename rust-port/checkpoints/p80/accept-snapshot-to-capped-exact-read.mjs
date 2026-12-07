// Follow metadata-only Snapshot labels into an already-supported bounded Read without widening the grant.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-snapshot-capped-read-')),alias='snapshot-capped-read-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const label='release notes/build ledger.txt', labels=[label], shadow='release notes/other ledger.txt';
const bodyMarker='PRIVATE_TO_READ_RECEIPT café 🧭';
const suffix='\r\n'+bodyMarker+'\r\nClose record 雪\r\n';
const bytes=x=>Buffer.byteLength(x,'utf8');
const localText='x'.repeat(256*1024-bytes(suffix))+suffix,selected={[label]:localText};
assert.equal(bytes(localText),256*1024);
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
const wnd=(path,startLine,endLine=startLine)=>({path,startLine,endLine});
const manifestKeep=(m)=>({workspace:m.workspace,files:m.files,fileCount:m.fileCount,truncated:m.truncated,skipped:m.skipped});
function check(item,content,start,end,clipped){
 assert.equal(item.path,label);assert.equal(item.sha256,digest(localText));assert.equal(item.bytes,bytes(localText));
 assert.equal(item.content,content);assert.equal(item.returnedBytes,bytes(content));assert.equal(item.truncated,clipped);
 assert.deepEqual(item.lineRange,{startLine:start,endLine:end,totalLines:4});
 assert.equal(item.lineCount,4);
}
async function flow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
   const scope={workspace:alias},base={...scope,maxBytes:1000,guidanceMode:'none'};
   const initial=body(await call('relai_snapshot',{...scope,includeFiles:true,maxEntries:8}));
   const manifest=manifestKeep(initial);
   assert.deepEqual(manifest,{...scope,files:[label],fileCount:1,truncated:false,skipped:[]});
   assert(!JSON.stringify(initial).includes(bodyMarker));assert(!JSON.stringify(initial).includes(shadow));
   const [selectedPath]=manifest.files;
   const wide=staticReply(await call('relai_read',{...base,paths:[selectedPath],endLine:3}));
   assert.equal(wide.structuredContent.returnedCount,1);assert(wide.structuredContent.truncated);
   const [first]=wide.structuredContent.items;check(first,'x'.repeat(1000),1,3,true);
   assert(first.hint.includes('startLine/endLine'));assert(!JSON.stringify(wide).includes(bodyMarker));
   const end=first.lineRange.endLine;
   const targets=[wnd(first.path,end),wnd(first.path,end-1)];
   const last=staticReply(await call('relai_read',{...base,ranges:targets}));
   assert.equal(last.structuredContent.returnedCount,2);assert.deepEqual(last.structuredContent.skipped,[]);
   const [tail,selected]=last.structuredContent.items;
   check(tail,'Close record 雪\r\n',3,3,false);check(selected,bodyMarker+'\r\n',2,2,false);
   const summary=body(await call('relai_snapshot',{...scope,includeFiles:false,maxEntries:8}));
   assert(!Object.hasOwn(summary,'files'));assert(!JSON.stringify(summary).includes(bodyMarker));
   let refused=0;
   if(kind==='rust'){
    const denied=await call('relai_read',{...base,ranges:[targets[0],wnd(shadow,2)]});
    assert(denied.error||denied.result?.isError);assert(!denied.result?.structuredContent?.items?.length);
    assert(!JSON.stringify(denied).includes('UNGRANTED_SOURCE_MARKER'));refused++;
   }
   return {matching:{manifest,wide,last},refused};
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');
 assert.deepEqual(candidate.matching,reference.matching);assert.equal(candidate.refused,1);
 assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionSuccessfulCallsPerTransport:4,
  matchedFileReceipts:3,exactMetadataPath:true,cappedFileBytes:bytes(localText),initialReturnedBytes:1000,
  noContentInSnapshot:true,receiptDerivedExactCRLF:true,snapshotNoListOmittedFiles:true,unchangedRefusals:candidate.refused}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

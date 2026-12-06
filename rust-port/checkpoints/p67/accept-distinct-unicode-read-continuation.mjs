// Distinct exact grants can render alike. Preserve the byte identity when narrowing Read windows.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-unicode-exact-read-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const labels=['Release Notes/café.txt','Release Notes/cafe\u0301.txt'];
const [a,b]=labels;
assert.notEqual(a,b);assert.equal(a.normalize('NFC'),b.normalize('NFC'));
const rows={
 [a]:['intro NFC','a'.repeat(999)+'🧭 over budget','NFC résumé selected','A tail',''],
 [b]:['b'.repeat(998)+'雪 over budget','NFD café selected','B tail','']
};
const selected=Object.fromEntries(labels.map(p=>[p,rows[p].join('\r\n')]));
const shadow='Release Notes/CAFÉ.txt';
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
const which=(path,startLine,endLine=startLine)=>({path,startLine,endLine});
async function flow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
   const common={workspace:alias,guidanceMode:'none',maxBytes:1000};
   const read=async args=>staticReply(await call('relai_read',{...common,...args}));
   const first=await read({ranges:[which(b,1,2),which(a,2,3)]}),rows0=first.structuredContent.items;
   const [early,deferred]=rows0;
   assert.deepEqual(rows0.map(x=>x.path),[b,a]);
   assert.equal(first.structuredContent.returnedCount,2);
   assert.deepEqual(first.structuredContent.skipped,[]);assert(first.structuredContent.truncated);
   assert.notEqual(early.sha256,deferred.sha256);
   assert.equal(early.content,'b'.repeat(998));assert.equal(deferred.content,'a'.repeat(999));
   for(const r of rows0){assert(r.truncated);assert(r.hint.includes('startLine/endLine'));}
   const targets=[deferred,early].map(r=>({path:r.path,line:r.lineRange.endLine}));
   const ranges=targets.map(x=>which(x.path,x.line));
   const second=await read({ranges}),rows1=second.structuredContent.items;
   const fallback={paths:targets.map(x=>x.path),startLine:targets[1].line,endLine:targets[1].line,
      ranges:[which(deferred.path,1),ranges[0],ranges[1]]};
   const explicitly=await read(fallback);
   assert.deepEqual(explicitly,second);
   assert.deepEqual(rows1.map(x=>x.path),[a,b]);
   assert.deepEqual(rows1.map(x=>x.content),['NFC résumé selected\r\n','NFD café selected\r\n']);
   for(const [i,r] of rows1.entries()){
    const {path:p,line}=targets[i];assert.equal(r.sha256,rows0.find(x=>x.path===p).sha256);
    assert.equal(r.sha256,digest(selected[p]));assert.equal(r.bytes,Buffer.byteLength(selected[p]));
    assert.equal(r.returnedBytes,Buffer.byteLength(r.content));assert.equal(r.truncated,false);
    assert.deepEqual(r.lineRange,{startLine:line,endLine:line,totalLines:rows[p].length});
   }
   let denied=0;
   if(kind==='rust')for(const req of [
     {...fallback,ranges:[...fallback.ranges,which(shadow,1)]},
     {paths:[targets[0].path,shadow],startLine:1,endLine:1}
   ]){
     const refusal=await call('relai_read',{...common,...req});
     assert(refusal.error||refusal.result?.isError);assert(!refusal.result?.structuredContent?.items?.length);
     assert(!JSON.stringify(refusal).includes('UNGRANTED_SOURCE_MARKER'));denied++;
   }
   return {results:[first,second,explicitly],denied};
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');assert.deepEqual(candidate.results,reference.results);
 assert.equal(candidate.denied,2);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionSuccessfulCallsPerTransport:3,matchedFileReceipts:6,
  equivalentLookingPathsRemainDistinct:true,spacePreserved:true,lastExactOverrideWins:true,
  digestAndLineBoundsExact:true,unchangedRefusals:candidate.denied}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

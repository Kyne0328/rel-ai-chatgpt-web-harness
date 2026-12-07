// Exact read grants do not move with an inode, and recover when the same literal path returns.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-rename-exact-read-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const labels=['src/alpha.txt','src/beta.txt'];
const [a,b]=labels;
const rows={
 [a]:['intro A','alpha résumé 🧭 MOVED_BYTES_CANARY','end A',''],
 [b]:['intro B','beta 雪 current','end B','']
};
const selected=Object.fromEntries(labels.map(p=>[p,rows[p].join('\r\n')]));
const relocated='src/renamed-alpha.txt';
function makeFixture(kind,more={}){
 const home=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(home,'project'),state=path.join(home,'state'),config=path.join(home,'config.json');
 for(const p of [work,state])fs.mkdirSync(p,{mode:0o700});
 const inputs=[];
 for(const [key,body] of Object.entries({...selected,...more})){
  const p=path.join(work,key);fs.mkdirSync(path.dirname(p),{recursive:true,mode:0o700});fs.writeFileSync(p,body,{mode:0o600});inputs.push(p);
 }
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[alias]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 inputs.push(config);const sums=inputs.map(p=>digest(fs.readFileSync(p)));
 const original=path.join(work,a),away=path.join(work,relocated);
 const beforeInode=fs.statSync(original).ino;
 return {home,work,state,config,
   move:()=>{assert(!fs.existsSync(away));fs.renameSync(original,away);assert(!fs.existsSync(original));
     assert.equal(fs.statSync(away).ino,beforeInode);assert.equal(digest(fs.readFileSync(away)),digest(selected[a]));},
   restore:()=>{assert(!fs.existsSync(original));fs.renameSync(away,original);
     assert.equal(fs.statSync(original).ino,beforeInode);},
   unchanged:()=>{assert(!fs.existsSync(away));assert.deepEqual(inputs.map(p=>digest(fs.readFileSync(p))),sums);}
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
const which=(path,startLine=2,endLine=startLine)=>({path,startLine,endLine});
function check(item,p,matchLine){
 assert.equal(item.path,p);assert.equal(item.sha256,digest(selected[p]));
 assert.equal(item.bytes,Buffer.byteLength(selected[p]));
 assert.equal(item.content,rows[p][matchLine-1]+'\r\n');
 assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
 assert.deepEqual(item.lineRange,{startLine:matchLine,endLine:matchLine,totalLines:rows[p].length});
}
async function flow(kind){
 const fixture=makeFixture(kind);
 return run(kind,fixture,labels,async call=>{
   const common={workspace:alias,maxBytes:1000,guidanceMode:'none'};
   const read=async ranges=>staticReply(await call('relai_read',{...common,ranges}));
   const first=await read([which(a),which(b)]),result=first.structuredContent;
   assert.equal(result.requestedCount,2);assert.equal(result.returnedCount,2);assert.deepEqual(result.skipped,[]);
   for(const [i,p] of labels.entries())check(result.items[i],p,2);
   const exact=result.items.map(row=>which(row.path,row.lineRange.startLine,row.lineRange.endLine));
   fixture.move();
   const partial=await read(exact),body=partial.structuredContent;
   assert(body.ok&&body.partial);
   assert.equal(body.requestedCount,2);assert.equal(body.returnedCount,1);
   assert.deepEqual(body.items,[result.items[1]]);
   assert.equal(body.skipped.length,1);assert.equal(body.skipped[0].path,a);
   if(kind==='stock'){
    const reason=body.skipped[0].reason;
    assert(reason.startsWith('ENOENT: no such file or directory'));
    assert(reason.includes(path.join(fixture.work,a)));
    body.skipped[0].reason='unavailable';
   }else{
    assert.equal(body.skipped[0].reason,'unavailable');
    assert(!JSON.stringify(partial).includes(fixture.work));
   }
   assert(!JSON.stringify(partial).includes('MOVED_BYTES_CANARY'));
   let denied=0;
   if(kind==='rust')for(const ranges of [[which(relocated)],[which(b),which(relocated)]]){
     const refused=await call('relai_read',{...common,ranges});
     assert(refused.error||refused.result?.isError);assert(!refused.result?.structuredContent?.items?.length);
     assert(!JSON.stringify(refused).includes('MOVED_BYTES_CANARY'));
     denied++;
   }
   fixture.restore();
   const restored=await read(exact);
   assert.deepEqual(restored,first);
   return {receipts:[first,partial,restored],denied};
 });
}
try{
 const stock=await flow('stock'),rust=await flow('rust');assert.deepEqual(rust.receipts,stock.receipts);
 assert.equal(rust.denied,2);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionSuccessfulCallsPerTransport:3,
  matchedFileReceipts:5,stockPrivateMissingReasonRedacted:true,existingGrantDoesNotFollowRename:true,
  restoredInodeAndDigestsMatch:true,ungrantedTargetRefusals:rust.denied}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

// Compare successive reads across a controlled replacement of one synthetic exact-granted file.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-refresh-read-')),alias='bom-continue-fixture';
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
const body=reply=>{assert(!reply.error&&!reply.result?.isError,JSON.stringify(reply));assert(reply.result.structuredContent?.ok);return reply.result.structuredContent;};
const staticReply=reply=>{
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=body(reply);
 return {content:reply.result.content,isError:reply.result.isError,structuredContent};
};
const replacement=selected[b].replace('b résumé 🧭 narrow','b résumé 🧭 update');
assert.equal(Buffer.byteLength(replacement),Buffer.byteLength(selected[b]));
const which=(p,line)=>({path:p,startLine:line,endLine:line});
async function flow(kind){
 const f=makeFixture(kind);
 return run(kind,f,labels,async call=>{
   const request=async ranges=>staticReply(await call('relai_read',{workspace:alias,ranges,guidanceMode:'none',maxBytes:2000}));
   const q=[which(b,3),which(a,2),which(b,1)];
   const before=await request(q);
   f.replace(b,replacement);
   const after=await request(q),reversed=await request([...q].reverse());
   for(const [reply,order,changed] of [[before,q,false],[after,q,true],[reversed,[...q].reverse(),true]]){
    const v=reply.structuredContent;assert(v.ok);assert.equal(v.requestedCount,3);assert.equal(v.returnedCount,3);assert.deepEqual(v.skipped,[]);
    for(const [i,row] of v.items.entries()){
      const {path:p,startLine:l}=order[i],text=changed&&p===b?replacement:selected[p],lines=text.split('\r\n');
      assert.equal(row.path,p);assert.equal(row.sha256,digest(text));assert.equal(row.bytes,Buffer.byteLength(text));
      assert.equal(row.content,lines[l-1]+'\r\n');assert.equal(row.returnedBytes,Buffer.byteLength(row.content));
      assert.equal(row.truncated,false);assert.deepEqual(row.lineRange,{startLine:l,endLine:l,totalLines:lines.length});
    }
   }
   const old=before.structuredContent.items,now=after.structuredContent.items;
   assert.deepEqual(old[1],now[1]);assert.notEqual(old[0].content,now[0].content);assert.equal(old[2].content,now[2].content);
   assert.notEqual(old[2].sha256,now[2].sha256);assert.equal(now[0].sha256,now[2].sha256);
   if(kind==='rust'){
     const denied=await call('relai_read',{workspace:alias,ranges:[q[0],which(shadow,1)],guidanceMode:'none'});
     assert(denied.error||denied.result?.isError);assert(!denied.result?.structuredContent?.items?.length);
     assert(!JSON.stringify(denied).includes('UNGRANTED_SOURCE_MARKER'));
   }
   return [before,after,reversed];
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');assert.deepEqual(candidate,reference);
 assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,successfulRequestsPerTransport:3,matchedFileReceipts:9,
 equalByteLengthReplacement:true,changedAndUnchangedLinesChecked:true,siblingReceiptStable:true,ungrantedBatchRefused:1}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

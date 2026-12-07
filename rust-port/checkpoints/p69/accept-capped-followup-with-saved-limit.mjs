// Compare a receipt-derived capped continuation using both exact selectors and an inert saved directory cap.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createInterface} from 'node:readline';
const [tag,prepared,service,pin,mode='candidate']=process.argv.slice(2);
assert(['candidate','control'].includes(mode));
assert.equal(process.version,'v26.8.2');
const digest=x=>createHash('sha256').update(x).digest('hex');
assert.equal(digest(fs.readFileSync(service)),pin);
const tagged='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const git=(...argv)=>spawnSync('/usr/bin/git',['-C',tag,...argv],{env:{PATH:'/usr/bin:/bin',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0',LC_ALL:'C'},maxBuffer:8*1024*1024});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),tagged);
for(const file of ['src/localRepoBridge.ts','src/safety.js','src/bridge/writeGuidance.js','src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json']){
 const x=git('show',tagged+':'+file);assert.equal(x.status,0,file);assert.deepEqual(x.stdout,fs.readFileSync(path.join(prepared,file)),file);
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-capped-saved-limit-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const label='src/long-notes.txt', labels=[label];
const bytes=x=>Buffer.byteLength(x,'utf8');
const rows=Array.from({length:256},(_,i)=>{
 const prefix=(i===16?'🧭 split chunk: ':'')+'row '+String(i+1).padStart(3,'0')+' café 雪 — ';
 const width=i===0?1023:i===255?1025:1024;
 return prefix+'x'.repeat(width-bytes(prefix)-2)+'\r\n';
});
const text=rows.join(''),selected={[label]:text};
assert.equal(bytes(text),256*1024);
assert.equal(Buffer.from(text).subarray(16383,16387).toString(),'🧭');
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
const make=(startLine,endLine,path=label)=>({path,startLine,endLine});
const broad=[4,0,5,1,7,2,6,3].map(i=>make(i*32+1,(i+1)*32));
// Use eight distinct 32-line blocks, with the first block deliberately
// placing valid text across the scanner's 16-KiB chunk boundary.
const windows=[...broad];
assert.deepEqual(windows.map(r=>r.startLine).sort((a,b)=>a-b),[1,33,65,97,129,161,193,225]);
const clip=source=>{
 const b=Buffer.from(source).subarray(0,2048);
 try { return new TextDecoder('utf-8',{fatal:true}).decode(b); }
 catch {for(let end=b.length-1;end>=b.length-3;end--)try{
  return new TextDecoder('utf-8',{fatal:true}).decode(b.subarray(0,end));
 }catch{}}
 throw Error('bad fixture prefix');
};
async function flow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
  const base={workspace:alias,maxBytes:2048,guidanceMode:'compact'};
  const read=async ranges=>staticReply(await call('relai_read',{...base,ranges}));
  const first=await read(windows);
  const r=first.structuredContent;
  const check=(item,target,content)=>{
   assert.equal(item.path,label);assert.equal(item.sha256,digest(text));assert.equal(item.bytes,bytes(text));
   assert.equal(item.content,content);assert.equal(item.returnedBytes,bytes(content));
   assert.equal(item.lineCount,257);assert(item.writeHint);
   assert.deepEqual(item.lineRange,{startLine:target.startLine,endLine:target.endLine,totalLines:257});
  };
  assert.equal(r.requestedCount,8);assert.equal(r.returnedCount,8);assert(r.truncated);assert.deepEqual(r.skipped,[]);
  for(const [i,w] of windows.entries()){
   check(r.items[i],w,clip(rows.slice(w.startLine-1,w.endLine).join('')));
   assert(r.items[i].truncated);assert(r.items[i].hint.includes('startLine/endLine'));
  }
  const follow=r.items.slice().reverse().map(item=>make(item.lineRange.endLine,item.lineRange.endLine,item.path));
  // Append a ninth actual window if used outside the continuation. Neither a
  // ninth window nor one more byte or one more total line opens the capped scan.
  let refused=0;
  if(kind==='rust')for(const args of [
    {...base,ranges:windows,maxBytes:2049},
    {...base,ranges:[{...windows[0],endLine:windows[0].endLine+1},...windows.slice(1)]},
    {...base,ranges:[...windows,make(17,17)]},
    {...base,ranges:[...windows.slice(0,-1),make(1,1,shadow)]}
  ]){
    const result=await call('relai_read',args);
    assert(result.error||result.result?.isError);assert(!result.result?.structuredContent?.items?.length);
    assert(!JSON.stringify(result).includes('UNGRANTED_SOURCE_MARKER'));refused++;
  }
  const last=await read(follow),t=last.structuredContent;
  assert.equal(t.returnedCount,8);assert.equal(t.truncated,undefined);assert.deepEqual(t.skipped,[]);
  for(const [i,w] of follow.entries()){
   check(t.items[i],w,rows[w.startLine-1]);
   assert.equal(t.items[i].truncated,false);assert.equal(t.items[i].hint,undefined);
  }
  const chosen=t.items[1];
  const w=make(chosen.lineRange.endLine,chosen.lineRange.endLine,chosen.path);
  const echo={...base,paths:[w.path],ranges:[w],startLine:w.startLine,endLine:w.endLine};
  const plain=staticReply(await call('relai_read',echo));
  assert.deepEqual(plain.structuredContent.items,[chosen]);
  assert.equal(plain.structuredContent.returnedCount,1);assert.deepEqual(plain.structuredContent.skipped,[]);
  const kept=[];
  for(const maxEntries of [1,1.25,20000]){
   const result=await call('relai_read',{...echo,maxEntries});
   if(kind==='rust'&&mode==='control'){
    assert(result.error||result.result?.isError);assert(!result.result?.structuredContent?.items?.length);
   }else{
    const normalized=staticReply(result);assert.deepEqual(normalized,plain);kept.push(normalized);
   }
  }
  return {replies:[first,last,plain],refused,kept};
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');assert.deepEqual(candidate.replies,reference.replies);
 assert.equal(reference.kept.length,3);
 if(mode==='candidate')assert.deepEqual(candidate.kept,reference.kept);
 else assert.equal(candidate.kept.length,0);
 assert.equal(candidate.refused,4);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,taggedSameSessionCalls:6,retainedFileReceipts:17,
  newCappedMatches:candidate.kept.length,priorUnavailable:mode==='control'?3:0,fileBytes:bytes(text),
  combinedBudgetBytes:16384,retainedDirectoryCapInert:true,rustOutOfScopeRefusals:candidate.refused}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

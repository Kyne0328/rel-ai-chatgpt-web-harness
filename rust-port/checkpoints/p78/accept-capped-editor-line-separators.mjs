// Mixed editor-visible separators do not shift an ordinary capped Read’s LF-based line windows.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-read-editor-line-endings-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const label='docs/editor-lines.txt', labels=[label], shadow='docs/ungranted.txt';
const segments=[
 'x'.repeat(131071)+'🧭 clipped header\r\n',
 'bare CR\r remains; U+2028=\u2028 inside line two\n',
 'U+2029=\u2029 café 雪 in line three\r\n',
 '\r first character in line four\n',
 'last row with no LF and literal �'
];
const bodyText=segments.join(''),selected={[label]:bodyText};
const bytes=x=>Buffer.byteLength(x,'utf8');
assert(bytes(bodyText)>96*1024&&bytes(bodyText)<256*1024);
assert.equal([...bodyText].filter(c=>c==='\n').length,4);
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
// Node readline treats U+2028/U+2029 as separators. MCP stdio frames use
// LF only; their JSON strings may contain either Unicode character.
async function* frames(stream){
 stream.setEncoding('utf8');let buffered='';
 for await(const part of stream){
  buffered+=part;let end;
  while((end=buffered.indexOf('\n'))>=0){
   const frame=buffered.slice(0,end);buffered=buffered.slice(end+1);yield frame;
  }
 }
 assert.equal(buffered,'');
}
async function run(kind,f,grant,callback){
 const env={HOME:f.home,TMPDIR:root,PATH:'',LC_ALL:'C',XDG_CONFIG_HOME:f.home,XDG_STATE_HOME:f.home,REL_AI_MCP_CONFIG:f.config,
 REL_AI_MCP_STATE_DIR:f.state,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 if(kind==='stock')env.NODE_OPTIONS='--import='+guard;
 else if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const child=spawn(kind==='stock'?process.execPath:service,kind==='stock'?[path.join(prepared,'bin/rel-ai-mcp.js')]:['--stdio','--config',f.config],{cwd:f.work,env,stdio:['pipe','pipe','pipe']});
 const iterator=frames(child.stdout);let id=0,errors='',timeout=false;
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
 }finally{clearTimeout(timer);if(child.exitCode==null&&!child.killed)child.kill();child.stdout.destroy();}
}
const body=reply=>{assert(!reply.error&&!reply.result?.isError,JSON.stringify(reply));assert(reply.result.structuredContent?.ok);return reply.result.structuredContent;};
const staticReply=reply=>{
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=body(reply);
 return {content:reply.result.content,isError:reply.result.isError,structuredContent};
};
const range=(path,startLine,endLine=startLine)=>({path,startLine,endLine});
function check(row,w,text,truncated=false){
 assert.equal(row.path,label);assert.equal(row.sha256,digest(bodyText));assert.equal(row.bytes,bytes(bodyText));
 assert.equal(row.content,text);assert.equal(row.returnedBytes,bytes(text));assert.equal(row.truncated,truncated);
 assert.equal(row.lineCount,5);
 assert.deepEqual(row.lineRange,{startLine:w.startLine,endLine:Math.min(w.endLine,5),totalLines:5});
}
async function flow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
  const base={workspace:alias,maxBytes:1000,guidanceMode:'none'};
  const read=async args=>staticReply(await call('relai_read',{...base,...args}));
  const broad=await read({paths:[label],endLine:5}),first=broad.structuredContent.items[0];
  assert(first.hint.includes('startLine/endLine'));
  check(first,range(label,1,5),'x'.repeat(1000),true);
  const end=first.lineRange.endLine;
  const selectors=[range(first.path,end),range(first.path,end-3),range(first.path,end-2,end-1),range(first.path,end+1)];
  const exact=await read({ranges:selectors}),result=exact.structuredContent;
  assert.equal(result.returnedCount,4);assert.equal(result.requestedCount,4);
  assert.deepEqual(result.skipped,[]);assert.equal(result.truncated,undefined);
  for(const [i,content] of [segments[4],segments[1],segments[2]+segments[3],''].entries())
   check(result.items[i],selectors[i],content);
  assert(result.items[0].content.endsWith('�'));
  let refused=0;
  if(kind==='rust')for(const args of [
    {paths:[label],startLine:2},
    {ranges:[selectors[1],range(shadow,1)]}
  ]){
    const denied=await call('relai_read',{...base,...args});
    assert(denied.error||denied.result?.isError);assert(!denied.result?.structuredContent?.items?.length);
    assert(!JSON.stringify(denied).includes('UNGRANTED_SOURCE_MARKER'));refused++;
  }
  return {replies:[broad,exact],refused};
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');
 assert.deepEqual(candidate.replies,reference.replies);assert.equal(candidate.refused,2);
 assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionSuccessfulCallsPerTransport:2,
  matchedFileReceipts:5,cappedFileBytes:bytes(bodyText),logicalLFLines:5,rawCRAndUnicodeSeparatorsPreserved:true,
  literalReplacementAtEndPreserved:true,pastEofEmpty:true,unchangedRefusals:candidate.refused}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

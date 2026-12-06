// Verify the genuine 1.3.0 and Rust stdio grouped Search -> batched Read paths on synthetic inputs.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-grouped-read-workflow-')),alias='grouped-read-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const token='TARGET_MARKER';
const labels=['src/alpha.txt','src/beta.txt'];
const selected={
 'src/alpha.txt':['a intro','résumé 🧭 '+token+' alpha','a context','a divider','a quiet','雪 '+token+' omega','a tail',''],
 'src/beta.txt':['b intro','b context','b résumé '+token+' beta','b 🧭 suffix','b tail','']
};
for(const p of labels)selected[p]=selected[p].join('\r\n');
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
const stable = reply=>{
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=body(reply);
 const {content,isError,resultType}=reply.result;
 assert.equal(resultType,'complete');
 return {content,isError,structuredContent};
};
const checkMark=(x)=>assert(!JSON.stringify(x).includes('UNGRANTED_SOURCE_MARKER'));
function searchArgs(patch={}){
 return {workspace:alias,action:'text',fixed:true,mode:'context',pattern:token,
  groupByFile:true,contextBefore:1,contextAfter:1,mergeOverlaps:true,maxResults:8,maxFiles:2,maxRangesPerFile:8,
  maxRangeLines:5,maxBytes:3000,...patch};
}
async function workflow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
  let tested=0,refusals=0;
  const results=[];
  for(const [opts,count] of [[{},3],[{glob:labels[1]},1],[{contextBefore:2,contextAfter:2,maxRangeLines:10},2]]){
   const search=body(await call('relai_search',searchArgs(opts)));checkMark(search);
   assert.equal(search.returnedRangeCount,count);assert.equal(search.contextTruncated,false);
   assert.equal(search.omittedFiles,0);assert.equal(search.omittedRanges,0);
   const ranges=search.files.flatMap(f=>f.ranges.map(({startLine,endLine,matchLines,content})=>({
    path:f.path,startLine,endLine,matchLines,content,sha256:f.sha256,bytes:f.bytes,lineCount:f.lineCount
   })));
   assert.equal(ranges.length,count);
   if(!opts.glob)assert.deepEqual([...new Set(ranges.map(x=>x.path))].sort(),labels);
   const read=await call('relai_read',{workspace:search.workspace,guidanceMode:'none',maxBytes:2000,
    ranges:ranges.map(({path,startLine,endLine})=>({path,startLine,endLine}))});
   const view=stable(read),{items,requestedCount,returnedCount,skipped}=view.structuredContent;
   checkMark(view);assert.equal(requestedCount,count);assert.equal(returnedCount,count);assert.deepEqual(skipped,[]);
   for(const [i,r] of ranges.entries()){
    const item=items[i],raw=selected[r.path],lines=raw.split('\r\n'),withLF=lines.slice(r.startLine-1,r.endLine).join('\n');
    const expected=lines.slice(r.startLine-1,r.endLine).join('\r\n')+(r.endLine<lines.length?'\r\n':'');
    assert.deepEqual(item.lineRange,{startLine:r.startLine,endLine:r.endLine,totalLines:lines.length});
    assert.equal(item.path,r.path);assert.equal(item.sha256,r.sha256);assert.equal(item.sha256,digest(raw));
    assert.equal(item.bytes,r.bytes);assert.equal(item.bytes,Buffer.byteLength(raw));assert.equal(item.lineCount,r.lineCount);
    assert.equal(item.truncated,false);assert.equal(item.returnedBytes,Buffer.byteLength(expected));
    assert.equal(item.content,expected);assert.equal(r.content,withLF);
    for(const line of r.matchLines)assert(lines[line-1].includes(token));
    tested++;
   }
   if(kind==='rust'&&!opts.glob&&count===3){
    const first=ranges[0];
    const out=await call('relai_read',{workspace:search.workspace,guidanceMode:'none',maxBytes:2000,
     ranges:[{path:first.path,startLine:first.startLine,endLine:first.endLine},{path:shadow,startLine:1,endLine:1}]});
    assert(out.error||out.result?.isError);checkMark(out);assert(!out.result?.structuredContent?.items?.length);
    refusals++;
   }
   results.push({ranges,read:view});
  }
  return {results,tested,refusals};
 });
}
try{
 const stock=await workflow('stock'), rust=await workflow('rust');
 assert.equal(stock.tested,rust.tested);assert.equal(rust.tested,6);
 assert.equal(rust.refusals,1);
 assert.deepEqual(rust.results,stock.results);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,serviceSha256:pin,mode,stockAndRustWorkflowCases:rust.results.length,
  matchedOrderedReadWindows:rust.tested,refusedMixedGrantBatch:rust.refusals,twoExactGrants:true,
  sameOrdinaryStdioSession:true,excludedEnvelope:['server identity toolSurfaceVersion','cacheScope','ttlMs','runtime timing'],scope:'read receipt from actual grouped Search labels and UTF-8 / CRLF geometry'}));
}finally{fs.rmSync(root,{recursive:true,force:true});}

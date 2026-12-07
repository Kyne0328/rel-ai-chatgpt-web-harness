// Verify local tagged Snapshot read-only guidance across exact Search and Read.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createInterface} from 'node:readline';
const [tag,prepared,service,pin,mode='candidate']=process.argv.slice(2);
assert(['prior','candidate'].includes(mode));
assert.equal(process.version,'v26.8.2');
const digest=x=>createHash('sha256').update(x).digest('hex');
assert.equal(digest(fs.readFileSync(service)),pin);
assert.equal(digest(fs.readFileSync(process.execPath)),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
const tagged='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const git=(...argv)=>spawnSync('/usr/bin/git',['-C',tag,...argv],{env:{PATH:'/usr/bin:/bin',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0',LC_ALL:'C'},maxBuffer:8*1024*1024});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),tagged);
for(const file of ['src/localRepoBridge.ts','src/safety.js','src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json']){
 const x=git('show',tagged+':'+file);assert.equal(x.status,0,file);assert.deepEqual(x.stdout,fs.readFileSync(path.join(prepared,file)),file);
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p78-readonly-flow-')),alias='snapshot-order-fixture';
const guard=path.join(root,'guard.mjs');
// Do not run helper commands, fetch, or use a host profile when taking the reference snapshot.
fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const labels=['docs/guide.md','src/parser.txt'];
const pattern='P78_SEARCH_MARKER';
const selected={
 'docs/guide.md':'# Generated guide\r\nNo marker here.\r\n',
 'src/parser.txt':'Synthetic parser values\r\nP78_SEARCH_MARKER résumé ✓\r\nTail.\r\n'
};
const followup=[
 "Use the minimum tool calls needed",
 "relai_search when the code location is unknown",
 "relai_read only when a wider range or complete file is needed"
];
const shadow='unlisted-project-file.txt', blocked='.env.synthetic';
function makeFixture(kind,more={}){
 const home=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(home,'project'),state=path.join(home,'state'),config=path.join(home,'config.json');
 for(const p of [work,state])fs.mkdirSync(p,{mode:0o700});
 const inputs=[];
 for(const [key,body] of Object.entries({...selected,...more,...(kind==='rust'?{[shadow]:'UNGRANTED_SOURCE_MARKER\n',[blocked]:'EXCLUDED_LABEL_MARKER\n'}:{})})){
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
 }finally{
  clearTimeout(timer);
  if(child.exitCode==null&&!child.killed)child.kill();
  await closed;
  lines.close();
 }
}
const body=reply=>{assert(!reply.error&&!reply.result?.isError,JSON.stringify(reply));assert(reply.result.structuredContent?.ok);return reply.result.structuredContent;};
const inspect=(call,cap,includeFiles=true)=>call('relai_snapshot',{workspace:alias,includeFiles,maxEntries:cap}).then(body);
async function main(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
  const page=await inspect(call,8);
  assert.deepEqual(page.files,labels);assert.equal(page.fileCount,labels.length);
  assert.equal(page.truncated,false);assert.deepEqual(page.skipped,[]);
  assert(!JSON.stringify(page).includes(pattern));assert(!JSON.stringify(page).includes(shadow));
  if(kind==='stock'){
   const taggedFlow=page.recommendedFlow;
   assert.equal(taggedFlow[0],followup[0]);
   assert.equal(taggedFlow[1],followup[1]+'; adaptive context is included by default');
   assert.equal(taggedFlow[2],followup[2]+' before editing');
  }else if(mode==='prior')assert(!Object.hasOwn(page,'recommendedFlow'));
  else{
   assert.deepEqual(page.recommendedFlow,followup);
   assert(!page.recommendedFlow.join(' ').match(/relai_(edit|work|validate)|git|execute/i));
  }
  const path=page.files[1];
  // Tagged Search may call external helpers. The stock fixture's command
  // guard remains intact, so only Rust runs the bounded passive Search.
  let rowLine=2;
  if(kind==='rust'){
   const found=body(await call('relai_search',{
    workspace:alias,action:'text',fixed:true,mode:'compact',glob:path,pattern,maxResults:5
   }));
   assert.equal(found.matchCount,1);
   const [match]=found.matches;
   assert.equal(match.path,path);assert.equal(match.line,2);assert.equal(match.text,'P78_SEARCH_MARKER résumé ✓');
   rowLine=match.line;
  }
  const receipt=body(await call('relai_read',{workspace:alias,
   ranges:[{path,startLine:rowLine,endLine:rowLine}],guidanceMode:'none'}));
  const [line]=receipt.items;
  assert.equal(line.path,path);assert.equal(line.content,'P78_SEARCH_MARKER résumé ✓\r\n');
  assert.equal(line.sha256,digest(selected[path]));
  const noList=await inspect(call,8,false);assert(!Object.hasOwn(noList,'files'));
  if(kind==='rust')assert(!Object.hasOwn(noList,'recommendedFlow'));
  return {fileCount:page.fileCount,hasReadFlow:Array.isArray(page.recommendedFlow),path,line:rowLine,bytes:line.returnedBytes};
 });
}
try {
 const stock=await main('stock'),linked=await main('rust');
 assert.equal(stock.hasReadFlow,true);
 assert.equal(linked.hasReadFlow,mode==='candidate');
 const strip=({hasReadFlow,...body})=>body;
 assert.deepEqual(strip(linked),strip(stock));
 const only='assets/image.bin';
 await run('rust',makeFixture('rust',{[only]:Buffer.from([0,1,2])}),[only],async call=>{
  const page=await inspect(call,8);assert.deepEqual(page.files,[]);
  assert(!Object.hasOwn(page,'recommendedFlow'));assert(!JSON.stringify(page).includes(shadow));
 });
 console.log(JSON.stringify({result:'pass',mode,tagged,serviceSha256:pin,stock,linked,
  readOnlyGuidance:true,connectedExactRead:true,scopeFixedCompactSearchUsedOnlyInRust:true,notAdvertisedForNoListOrBinaryOnly:true,scope:'local stdio exact grants, no cap changes'}));
} finally {fs.rmSync(root,{recursive:true,force:true});}

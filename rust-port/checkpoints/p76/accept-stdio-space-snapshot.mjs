// Verify the genuine 1.3.0 and Rust stdio Snapshot->Read paths on synthetic inputs.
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
const tagged='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const git=(...argv)=>spawnSync('/usr/bin/git',['-C',tag,...argv],{env:{PATH:'/usr/bin:/bin',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0',LC_ALL:'C'},maxBuffer:8*1024*1024});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),tagged);
for(const file of ['src/localRepoBridge.ts','src/safety.js','src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json']){
 const x=git('show',tagged+':'+file);assert.equal(x.status,0,file);assert.deepEqual(x.stdout,fs.readFileSync(path.join(prepared,file)),file);
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p63-space-order-')),alias='snapshot-order-fixture';
const guard=path.join(root,'guard.mjs');
// Do not run helper commands, fetch, or use a host profile when taking the reference snapshot.
fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const labels=['docs-guide/file.txt','docs_guide/part one-1.txt','docs_guide/part one_1.txt','docs_guide/part one.1.txt','notes.txt'];
const selected=Object.fromEntries(labels.map((label,i)=>[label,'Synthetic '+i+'\r\nSelected row '+i+' résumé.\r\nTail.\n']));
const old=['docs-guide/file.txt','docs_guide/part one-1.txt','docs_guide/part one.1.txt','docs_guide/part one_1.txt','notes.txt'];
const correct=['docs_guide/part one_1.txt','docs_guide/part one-1.txt','docs_guide/part one.1.txt','docs-guide/file.txt','notes.txt'];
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
  const page=await inspect(call,8);assert.deepEqual(page.files,kind==='rust'&&mode==='prior'?old:correct);
  assert.equal(page.fileCount,labels.length);assert.equal(page.truncated,false);assert.deepEqual(page.skipped,[]);
  if(kind==='rust'){assert.equal(page.coverage,'explicitFileGrant');assert.equal(page.checkedFiles,labels.length);assert.equal(page.grantedFiles,labels.length);assert(!JSON.stringify(page).includes(shadow));assert(page.notInspected.includes('workspaceTree'));}
  assert(!JSON.stringify(page).includes('Selected row'));
  const label=page.files[0],r=body(await call('relai_read',{workspace:alias,ranges:[{path:label,startLine:2,endLine:2}],guidanceMode:'none'}));
  const row=r.items[0];assert.equal(row.path,label);const expected=selected[label].split('\r\n')[1]+'\r\n';assert.equal(row.content,expected);
  assert.equal(row.sha256,digest(selected[label]));assert.equal(row.returnedBytes,Buffer.byteLength(expected));
  for(const cap of [labels.length,1]){const cut=await inspect(call,cap);assert.deepEqual(cut.files,(kind==='stock'?correct:old).slice(0,cap));assert(cut.truncated);}
  const noFiles=await inspect(call,8,false);assert(!Object.hasOwn(noFiles,'files'));assert.equal(noFiles.fileCount,labels.length);
  return {files:page.files,firstReadLabel:label,firstReadBytes:row.returnedBytes,boundedAndNoListControls:3};
 });
}
try {
 const stock=await main('stock'),linked=await main('rust');
 if(mode==='candidate')assert.deepEqual(linked,stock);else{
  assert.notDeepEqual(linked.files,stock.files);assert.notEqual(linked.firstReadLabel,stock.firstReadLabel);
 }
 await run('rust',makeFixture('rust'),[...labels,blocked],async call=>{
  const page=await inspect(call,8);assert.deepEqual(page.files,old);
  assert.equal(page.omittedGrantedPaths,1);assert(!JSON.stringify(page).includes(blocked));
 });
 const knownBinary=['z.txt',Buffer.from([0,1,2])];
 const [binaryPath,binaryBytes]=knownBinary;
 const taggedBinary=await run('stock',makeFixture('stock',{[binaryPath]:binaryBytes}),[...labels,binaryPath],async call=>{
  const page=await inspect(call,10);
  // Tagged Snapshot includes the .txt label by extension; the port's
  // content probe instead retains its binary skip. Compare the shared
  // readable projection, not a claimed match in file classification.
  assert.deepEqual(page.files,[...correct,binaryPath]);
  assert.deepEqual(page.skipped,[]);
  return page.files.filter(label=>label!==binaryPath);
 });
 for(const [extra,value] of [knownBinary,['zé.txt','ordinary text\n']]){
  await run('rust',makeFixture('rust',{[extra]:value}),[...labels,extra],async call=>{
   const page=await inspect(call,10);
   assert.deepEqual(page.files,extra===binaryPath?(mode==='prior'?old:taggedBinary):[...old,extra]);
   assert.equal(page.checkedFiles,6);
   if(extra===binaryPath)assert.deepEqual(page.skipped,[{path:binaryPath,reason:'binary-looking file'}]);
  });
 }
 console.log(JSON.stringify({result:'pass',mode,tagged,serviceSha256:pin,stock,linked,taggedBinarySharedReadableOrder:true,documentedTxtClassificationDifference:true,unchangedProtectedOrNonportablePages:2,descriptorOrderTest:'source unit test; no extra I/O in sort',scope:'local stdio only, complete uncapped ordinary pages; capped-prefix policy and connector unchanged'}));
} finally {fs.rmSync(root,{recursive:true,force:true});}

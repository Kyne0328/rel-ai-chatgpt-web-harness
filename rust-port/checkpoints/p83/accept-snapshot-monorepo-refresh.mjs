// Compare root and nested manifest identity before and after ordinary editor saves in one stdio session.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createInterface} from 'node:readline';
const [tag,prepared,service,pin]=process.argv.slice(2);
assert.match(pin,/^[0-9a-f]{64}$/);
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-snapshot-monorepo-refresh-')),alias='monorepo-fixture';
const guard=path.join(root,'guard.mjs');
// Do not run helper commands, fetch, or use a host profile when taking the reference snapshot.
fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const nestedCargo='apps/cli/Cargo.toml', nestedGo='apps/server/go.mod';
const selected={[nestedCargo]:'[package]\nname = "child-cargo-private"\n',[nestedGo]:'module child-go-private\n'};
const labels=[...Object.keys(selected),'Cargo.toml','go.mod'];
const cargoA='[package]\nname = "root-a"\n',cargoB=cargoA.replace('root-a','root-b');
const rootGo='module example.invalid/root\n';
const shadow='tools/go.mod', blocked='.env.synthetic';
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
async function sequence(kind){
 const f=makeFixture(kind), top=name=>path.join(f.work,name);
 const compare=[];
 return run(kind,f,labels,async call=>{
  async function observe(id,rootManifests){
   const reply=await call('relai_snapshot',{workspace:alias,includeFiles:true});
   const page=body(reply), expected=Object.keys(rootManifests);
   const readable=[...Object.keys(selected),...expected].sort();
   // Directory traversal order is not the subject of this receipt.
   assert.deepEqual([...page.files].sort(),readable,id);
   assert.equal(page.fileCount,readable.length,id);assert.equal(page.truncated,false,id);
   assert.deepEqual(page.skipped,[],id);assert.deepEqual(page.manifests,expected,id);
   const hints=[...expected.includes('Cargo.toml')?['Rust project']:[],...expected.includes('go.mod')?['Go project']:[]];
   assert.deepEqual(page.hints,hints,id);
   assert.deepEqual(page.manifestContents??{},rootManifests,id);
   if(kind==='rust'){
    assert.equal(page.coverage,'explicitFileGrant',id);assert.equal(page.checkedFiles,4,id);
    assert.equal(page.unavailableFiles,2-expected.length,id);assert.equal(page.grantedFiles,4,id);
    assert.equal(page.additionalManifestsChecked,0,id);
    assert.equal(page.manifestContentsComplete,expected.length?false:undefined,id);
    assert(!JSON.stringify(reply).includes(shadow));assert(!JSON.stringify(reply).includes('UNGRANTED_SOURCE_MARKER'));
    assert(!JSON.stringify(reply).includes('EXCLUDED_LABEL_MARKER'));
   }
   for(const needle of ['child-cargo-private','child-go-private'])assert(!JSON.stringify(reply).includes(needle),id);
   for(const [rel,bytes] of Object.entries(rootManifests))assert.equal(fs.readFileSync(top(rel),'utf8'),bytes,id);
   f.unchanged();
   compare.push({id,files:readable,hints,manifests:page.manifests,manifestSha256:Object.fromEntries(expected.map(k=>[k,digest(page.manifestContents[k])]))});
  }
  await observe('nested-only',{});
  fs.writeFileSync(top('Cargo.toml'),cargoA,{mode:0o600});
  await observe('cargo-created',{'Cargo.toml':cargoA});
  // Atomic, same-size save to the exact previously named leaf. Test driver owns the staging path.
  fs.writeFileSync(path.join(f.home,'save'),cargoB,{mode:0o600});fs.renameSync(path.join(f.home,'save'),top('Cargo.toml'));
  fs.writeFileSync(top('go.mod'),rootGo,{mode:0o600});
  await observe('saved-and-added',{'Cargo.toml':cargoB,'go.mod':rootGo});
  fs.unlinkSync(top('Cargo.toml'));
  await observe('go-only',{'go.mod':rootGo});
  fs.unlinkSync(top('go.mod'));
  await observe('nested-only-again',{});
  return compare;
 });
}
try {
 const stock=await sequence('stock'),rust=await sequence('rust');
 assert.deepEqual(rust,stock);assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({result:'pass',release:tagged,rustSha256:pin,observations:rust,matchedTaggedWireProjection:true,authority:'explicitFileGrant',stdioSessions:2}));
} finally {fs.rmSync(root,{recursive:true,force:true});}

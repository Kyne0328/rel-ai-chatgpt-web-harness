// Verify startup catalog-to-Snapshot behavior across isolated exact-grant configurations.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createInterface} from 'node:readline';
const [tag,prepared,service,pin]=process.argv.slice(2);
assert.equal(process.version,'v26.8.2');
const digest=x=>createHash('sha256').update(x).digest('hex');
assert.equal(digest(fs.readFileSync(service)),pin);
assert.equal(digest(fs.readFileSync(process.execPath)),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(digest(fs.readFileSync(process.execPath)),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
const tagged='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const git=(...argv)=>spawnSync('/usr/bin/git',['-C',tag,...argv],{env:{PATH:'/usr/bin:/bin',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0',LC_ALL:'C'},maxBuffer:8*1024*1024});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),tagged);
for(const file of ['src/localRepoBridge.ts','src/safety.js','src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/actionRegistry.js','src/tools/operationDefinitionValues.js','bin/rel-ai-mcp.js','package-lock.json']){
 const x=git('show',tagged+':'+file);assert.equal(x.status,0,file);assert.deepEqual(x.stdout,fs.readFileSync(path.join(prepared,file)),file);
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p80-snapshot-catalog-')),alias='snapshot-order-fixture';
const guard=path.join(root,'guard.mjs');
// Do not run helper commands, fetch, or use a host profile when taking the reference snapshot.
fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const note='docs/guide.md';
const manifest='Cargo.toml';
const bodyText='[package]\r\nname = "p80-fixture"\r\nversion = "0.1.0"\r\n';
const selected={[note]:'# Synthetic fixture\r\n'};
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
 async function rpc(method,params={}){
  params._meta={'io.modelcontextprotocol/protocolVersion':'2026-07-28','io.modelcontextprotocol/clientInfo':{name:'fixture',version:'1'},'io.modelcontextprotocol/clientCapabilities':{}};
  child.stdin.write(JSON.stringify({jsonrpc:'2.0',id:++id,method,params})+'\n');
  const row=await iterator.next();assert(!row.done,timeout?'stdio timed out':errors);
  const parsed=JSON.parse(row.value);assert.equal(parsed.id,id);
  return parsed;
 }
 try{
  const init=await rpc('server/discover');
  assert(init.result.supportedVersions.includes('2026-07-28'));
  const result=await callback(rpc,init.result);child.stdin.end();
  const [code]=await closed;assert.equal(code,0,errors);f.unchanged();return result;
 }finally{
  clearTimeout(timer);
  if(child.exitCode==null&&!child.killed)child.kill();
  await closed;
  lines.close();
 }
}
const body=reply=>{assert(!reply.error&&!reply.result?.isError,JSON.stringify(reply));assert(reply.result.structuredContent?.ok);return reply.result.structuredContent;};
const slices=['workspace','maxEntries','includeFiles'];
function knownOptions(tool){
 const schema=tool.inputSchema;
 return {type:schema.type,additionalProperties:schema.additionalProperties,
  properties:Object.fromEntries(slices.map(x=>[x,schema.properties[x].type]))};
}
const boot=(kind,files,grant,phase)=>run(kind,makeFixture(kind,files),grant,async (rpc,discovery)=>{
 const listing=(await rpc('tools/list')).result.tools;
 const snapshot=listing.find(tool=>tool.name==='relai_snapshot');
 if(kind==='rust')assert(!listing.some(tool=>tool.name==='relai_validate'));
 if(phase==='noGrant'){
  assert(!snapshot);assert(!Object.hasOwn(discovery.capabilities,'tools'));
  const denied=await rpc('tools/call',{name:'relai_snapshot',arguments:{workspace:alias,includeFiles:true}});
  assert.deepEqual(denied.error,{code:-32602,message:'No file read grant is configured.'});
  return {exposed:false,denied:true};
 }
 assert(snapshot);assert(discovery.capabilities.tools);
 const opts=knownOptions(snapshot);
 assert.deepEqual(opts,{type:'object',additionalProperties:false,properties:{
  workspace:'string',maxEntries:'number',includeFiles:'boolean'
 }});
 const schema=snapshot.inputSchema;
 if(kind==='rust'){
  assert.deepEqual(schema.required,['workspace']);
  assert.deepEqual(schema.properties.maxEntries,{type:'number',minimum:1,maximum:20000});
 }else{
  // The actual released wire projection removes these stricter annotations.
  // Check supported types without claiming the full catalog schema is equal.
  assert.deepEqual(schema.required,[]);
  assert.deepEqual(schema.properties.maxEntries,{type:'number'});
 }
 if(kind==='rust'){
  assert(snapshot.description.includes('explicitly granted'));
  assert(snapshot.description.includes('does not scan')||snapshot.description.includes('No scanning'));
  assert.equal(snapshot.description.includes('8,000 bytes'),phase==='manifest');
 }
 const args={workspace:alias,includeFiles:true,maxEntries:4};
 const page=body(await rpc('tools/call',{name:snapshot.name,arguments:args}));
 const expected=phase==='manifest'?[manifest,note]:[note];
 assert.deepEqual(page.files,expected);assert.equal(page.fileCount,expected.length);assert.equal(page.truncated,false);
 assert.deepEqual(page.manifests,phase==='manifest'?[manifest]:[]);
 assert(!JSON.stringify(page).includes(shadow));
 if(phase==='manifest')assert.equal(page.manifestContents[manifest],bodyText);
 if(kind==='rust'){
  assert.equal(page.coverage,'explicitFileGrant');
  assert.equal(page.grantedFiles,expected.length);
  assert.equal(page.checkedFiles,expected.length);
 }
 return {exposed:true,files:page.files,manifests:page.manifests,options:opts};
});

try {
 const unlisted=await boot('rust',{},null,'noGrant');
 const plain=await boot('rust',{[manifest]:bodyText},[note],'ordinary');
 const exactManifest=await boot('rust',{[manifest]:bodyText},[note,manifest],'manifest');
 const taggedOrdinary=await boot('stock',{},null,'ordinary');
 const taggedManifest=await boot('stock',{[manifest]:bodyText},null,'manifest');
 assert.deepEqual(plain,taggedOrdinary);
 assert.deepEqual(exactManifest,taggedManifest);
 assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({result:'pass',tagged,serviceSha256:pin,unlisted,plain,exactManifest,
  matchedTaggedSupportedInputTypes:true,retainedStricterRustGrantAndLimitSchema:true,validateNeverInvoked:true,startups:5,unchangedFixtures:true}));
} finally {fs.rmSync(root,{recursive:true,force:true});}

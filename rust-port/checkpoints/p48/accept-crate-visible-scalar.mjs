// Pure tagged parse and existing ordinary local stdio on synthetic files.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const [tag,prepared,bin,expected,mode='control']=process.argv.slice(2);
const stock='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const clean={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(...args)=>spawnSync('/usr/bin/git',['-C',tag,...args],{env:clean,maxBuffer:8*1024*1024});
const sha=x=>crypto.createHash('sha256').update(x).digest('hex');
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),stock);
assert.equal(git('status','--porcelain','--untracked-files=all').stdout.toString().trim(),'');
assert.equal(sha(fs.readFileSync(bin)),expected);
for(const file of ['package-lock.json','src/repository/intelligence/treeSitter.js','src/repository/intelligence/languages.js','src/repository/intelligence/resolvers/index.js','vendor/tree-sitter/rust/tree-sitter-rust.wasm','test/helpers/http-mcp.mjs','test/helpers/mcp-client.mjs','src/tools/actionRegistry.js','src/repository/intelligence/queryService.js','bin/rel-ai-mcp.js']){
  const tagged=git('show',stock+':'+file);
  assert.equal(tagged.status,0,file);assert.equal(sha(tagged.stdout),sha(fs.readFileSync(path.join(prepared,file))),file);
}
const imp=p=>import(pathToFileURL(path.join(prepared,p)).href);
const {parseSourceFile}=await imp('src/repository/intelligence/treeSitter.js');
const {isTestPath}=await imp('src/repository/intelligence/languages.js');
const {mcpBody}=await imp('test/helpers/http-mcp.mjs');
const {startMcpClient}=await imp('test/helpers/mcp-client.mjs');
assert(['control','candidate'].includes(mode));
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-crate-scalar-'));
const workspace='crate-scalar-fixture';
const many=Array.from({length:8},(_,i)=>`pub const ITEM_${i}: usize = ${i}usize;`).join('\n')+'\n';
const cases=[
 ['src/count.rs','COUNT','constant','pub(crate) const COUNT: u16 = 4271u16;\n',true],
 ['tests/rate.rs','RATE','variable','/* inert fixture 🐝 */ pub(crate) static RATE: f64 =\r\n   0.25419f64;\r\n',true],
 ['src/flag.rs','FLAG','constant','  pub(crate) const FLAG: bool = true;\n',true],
 ['src/unit.rs','UNIT','variable',"  pub(crate) static UNIT: char = '雪';\n",true],
 ['src/control.rs','Widget','struct','pub struct Widget;\n',false],
 ['src/control.rs','Shown','trait','pub(crate) trait Shown { fn get(&self) -> u8; }\n',false],
 ['src/control.rs','SINGLE','constant','pub const SINGLE: u8 = 1;\n',false],
 ['src/control.rs','ITEM_7','constant',many,false],
];
const sourceMarker='PRIVATE_COMMENT_CANARY';
let denied=0,matched=0,control=0,stockOrdinary=0,scopeRefusals=0,client;
const admittedPositions=[];
try{
 const home=path.join(root,'home'),state=path.join(root,'state'),project=path.join(root,'project'),config=path.join(root,'pinned.json');
 for(const d of [home,state,project])fs.mkdirSync(d,{mode:0o700});
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[workspace]:{path:project}}}),{mode:0o600});
 const configSha=sha(fs.readFileSync(config));
 for(const d of ['src','tests'])fs.mkdirSync(path.join(project,d));
 const guard=path.join(root,'deny-process-and-network.mjs');
 fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`);
 const cleared=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
 async function stockRun(relativePath,source,symbol,want){
  const holder=fs.mkdtempSync(path.join(root,'stock-')),work=path.join(holder,'workspace'),state=path.join(holder,'state');
  const fixture=path.join(work,relativePath),cfg=path.join(holder,'config.json');
  fs.mkdirSync(path.dirname(fixture),{recursive:true,mode:0o700});fs.mkdirSync(state,{mode:0o700});
  fs.writeFileSync(fixture,source,{mode:0o600});
  fs.writeFileSync(cfg,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[workspace]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
  client=startMcpClient({root:prepared,configPath:cfg,env:{...cleared,HOME:home,TMPDIR:root,XDG_CONFIG_HOME:home,
    XDG_STATE_HOME:home,PATH:'',LC_ALL:'C',REL_AI_MCP_STATE_DIR:state,REL_AI_MCP_ISOLATED:'1',
    REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1',NODE_OPTIONS:'--import='+guard},
   timeoutMs:15000});
  let id=1;client.initialize(id);await client.waitFor(id);
  for(const maxResults of [undefined,1]){
   client.call(++id,'relai_inspect',{workspace,action:'symbol',symbol,maxResults});
   const packet=(await client.waitFor(id)).result;
   let body=packet?.structuredContent;
   if(body?.status==='running'){
    const operationId=body.operationId;
    assert.match(operationId,/^fallback_[0-9a-f-]+$/);
    for(let attempt=0;attempt<20;attempt++){
     // Read only the already-running synthetic query's returned operation ID.
     client.call(++id,'relai_work',{workspace,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
     const observation=(await client.waitFor(id)).result?.structuredContent?.backgroundOperation;
     if(observation?.status!=='running'){body=observation?.result;break;}
    }
   }
   assert.equal(body?.ok,true);
   assert.equal(body.definitionCount,1);
   const [{text,provider,confidence,...row}]=body.definitions;
   assert.equal(provider,'tree-sitter');assert.deepEqual(row,want);stockOrdinary++;
  }
  await client.closeGracefully();client=null;
  assert.equal(sha(fs.readFileSync(fixture)),sha(source));
 }
 function rust(relativePath, a, source, grant=[relativePath]){
   const absolute=path.join(project,relativePath);
   fs.mkdirSync(path.dirname(absolute),{recursive:true,mode:0o700});
   fs.writeFileSync(absolute,source,{mode:0o600});
   const env={HOME:home,TMPDIR:root,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',PATH:'',REL_AI_MCP_STATE_DIR:state};
   if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
   const reply=spawnSync(bin,['--stdio','--config',config],{encoding:'utf8',cwd:project,env,timeout:12000,maxBuffer:1024*1024,input:mcpBody(1,'tools/call',{name:'relai_inspect',arguments:a})+'\n'});
   assert.equal(reply.status,0,reply.error?.message||reply.stderr);
   assert.equal(sha(fs.readFileSync(absolute)),sha(source));
   const r=JSON.parse(reply.stdout.trim());
   assert(!reply.stdout.includes(sourceMarker));return r;
 }
 for(const [relativePath,symbol,kind,declaration,fresh] of cases){
  const source='// '+sourceMarker+'\n'+declaration;
  const facts=await parseSourceFile({relativePath,source});
  assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const [hit,...rest]=facts.symbols.filter(r=>r.name===symbol);assert.equal(rest.length,0);
  assert.equal(hit.kind,kind);
  const projection={name:symbol,qualifiedName:hit.qualifiedName,kind,path:relativePath,language:facts.language,
     test:isTestPath(relativePath),line:hit.startLine,column:hit.startColumn,endLine:hit.endLine,endColumn:hit.endColumn,sourceSha256:sha(source)};
  await stockRun(relativePath,source,symbol,projection);
  if(fresh)admittedPositions.push(projection);
  for(const maxResults of [undefined,1]){
   const r=rust(relativePath,{workspace,action:'symbol',symbol,maxResults},source);
   if(!fresh||mode==='candidate'){
    const selected=r.result?.structuredContent;
    assert.deepEqual(selected?.definitions,[projection],JSON.stringify(r));
    assert.equal(selected.coverage,'explicitSingleRustFileGrant');
    assert.equal(selected.syntaxOnly,true);
    assert.equal(selected.completeRepositoryEvidence,false);
    assert.equal(selected.definitionCount,1);
    for(const secret of ['4271u16','0.25419f64','雪','inert fixture','ITEM_0'])assert(!JSON.stringify(r).includes(secret));
    if(!fresh)control++;else matched++;
   }else{assert.equal(r.error?.code,-32602,JSON.stringify(r));denied++;}
  }
 }
 const query={workspace,action:'symbol',symbol:'Key'};
 for(const [p,source,argument,grant] of [
   ['src/.hidden.rs','pub(crate) const Key: u8 = 1;'],
   ['.hidden/fixture.rs','pub(crate) static Key: u8 = 1;'],
   ['src/control.rs','pub(self) const Key: u8 = 1;'],
   ['src/control.rs','pub(super) static Key: u8 = 1;'],
   ['src/control.rs','pub(in crate) const Key: u8 = 1;'],
   ['src/control.rs','pub (crate) static Key: u8 = 1;'],
   ['src/control.rs','pub(crate ) const Key: u8 = 1;'],
   ['src/control.rs','pub(crate) static mut Key: u8 = 1;'],
   ['src/control.rs','#[cfg(unavailable)] pub(crate) const Key: u8 = 1;'],
   ['src/control.rs','pub(crate) const Key: i8 = -1;'],
   ['src/control.rs','pub(crate) const Key: u8 = 1 + 1;'],
   ['src/control.rs','pub(crate) const Key: u8 = 1; const SIDE: u8 = 2;'],
   ['src/control.rs','const Key: u8 = 1; pub(crate) const SIDE: u8 = 2;'],
   ['src/control.rs','pub(crate) const Key: u8 = 1; static Key: u8 = 2;'],
   ['src/control.rs','mod sub { pub(crate) const Key: u8 = 1; }'],
   ['src/control.rs','pub(crate) const r#Key: u8 = 1;'],
   ['src/control.rs','static mut Key: u8 = 1;'],
   ['src/control.rs','#[cfg(unavailable)] const Key: u8 = 1;'],
   ['src/control.rs','const Key: u8 = anything();'],
   ['src/control.rs','const Key: u8 = 1 + 1;'],
   ['src/control.rs','const Key: i8 = -1;'],
   ['src/control.rs','const Key: u8 = 1; fn other() {}'],
   ['src/control.rs','const Key: u8 = 1; const Key: u8 = 2;'],
   ['src/control.rs','const Key: u8 = 1; const REUSED: u8 = 2; static REUSED: bool = false;'],
   ['src/control.rs','const Key: u8 = 1; use other::Example;'],
   ['src/control.rs','const Key: u8 = 1; static mut SIDE: u8 = 2;'],
   ['src/control.rs','const Key: u8 = 1; #[cfg(feature="inert")] const SIDE: u8 = 2;'],
   ['src/control.rs','const Key: u8 = 1; const SIDE: u8 = 1 + 1;'],
   ['src/control.rs','const Key: u8 = 1; mod outside;'],
   ['src/control.rs','const Key: u8 = 1;\n'+many],
   ['src/control.rs','const r#Key: u8 = 1;'],
   ['src/control.rs','pub(crate) const Key: u8 = 1;', {...query,workspace:'other'}],
   ['src/control.rs','pub(crate) const Key: u8 = 1;', {...query,path:'src/control.rs'}],
   ['src/control.rs','pub(crate) const Key: u8 = 1;', query, null],
   ['src/control.rs','pub(crate) const Key: u8 = 1;', query, ['src/control.rs','src/unit.rs']],
 ]){
  const denied=rust(p,argument ?? query,source,grant);
  assert([-32601,-32602].includes(denied.error?.code) && !denied.result,p+':'+source);
  scopeRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedParserProjections:cases.length,stockOrdinary,matched,denied,retained:control,scopeRefusals,admittedPositions,scope:'tagged parser plus ordinary stock single-file synthetic stdio and candidate exact-grant stdio; no project validation commands or provider launch'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

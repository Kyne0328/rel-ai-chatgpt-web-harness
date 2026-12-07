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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-callback-value-references-'));
const workspace='callback-value-references';
const decl='pub fn picked() -> u16 { 42 }\r\n';
const cases=[
 ['src/one.rs','fn picked() {}\r\nfn consume(PARAM_CANARY: fn()) { PARAM_CANARY(); }\r\nfn caller() { /* 🐝 */ consume(picked); }\r\n',true,[0,1]],
 ['tests/two.rs','fn caller() { accept(picked); picked(); accept(picked); }\nfn accept(PARAM_CANARY: fn()) { PARAM_CANARY() }\npub fn picked() {}\n',true,[1,2]],
 ['src/condition.rs','fn picked() {}\nfn accept(PARAM_CANARY: fn()) { PARAM_CANARY(); }\nfn caller() { if true { accept(picked); } else { picked(); } }\n',true,[1,1]],
 ['src/control.rs',decl+'pub fn view() -> u16 { picked() }\n',false,[1,0]],
 ['tests/control-usage.rs',decl+'pub fn view() { let value = picked; }\n',false,[0,1]],
];
const symbol='picked';
const projectReply=body=>{
 assert.equal(body?.ok,true);
 assert.equal(body.action,'references');
 assert.equal(body.symbol,symbol);
 const {action,matchCount,referenceCount,callCount,truncated}=body;
 const definitions=body.definitions?.map(({text,provider,confidence,...row})=>row);
 const items=body.items?.map(({path,line,column,classification,language,test})=>({path,line,column,classification,language,test}));
 return {action,matchCount,referenceCount,callCount,truncated,definitions,items};
};
const sourceMarker='PRIVATE_COMMENT_CANARY';
let denied=0,matched=0,control=0,stockOrdinary=0,scopeRefusals=0,client;
try{
 const home=path.join(root,'home'),state=path.join(root,'state'),project=path.join(root,'project'),config=path.join(root,'pinned.json');
 for(const d of [home,state,project])fs.mkdirSync(d,{mode:0o700});
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[workspace]:{path:project}}}),{mode:0o600});
 const configSha=sha(fs.readFileSync(config));
 for(const d of ['src','tests'])fs.mkdirSync(path.join(project,d));
 const guard=path.join(root,'deny-process-and-network.mjs');
 fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`);
 const cleared=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
 async function stockRun(relativePath,source,want,[calls,uses]){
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
  const results=[];
  for(const maxResults of [undefined,1,2]){
   client.call(++id,'relai_inspect',{workspace,action:'references',symbol,maxResults});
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
   const row=projectReply(body);
   assert.deepEqual(row.definitions,[want]);
   assert.equal(row.callCount,calls);
   assert.equal(row.referenceCount,calls+uses);
   assert.equal(row.matchCount,calls+uses);
   assert.equal(row.truncated,calls+uses>(maxResults??200));
   assert.equal(row.items.length,Math.min(calls+uses,maxResults??200));
   assert(row.items.every(hit=>hit.path===relativePath && hit.language==='rust' && hit.test===isTestPath(relativePath)));
   assert.deepEqual(row.items.map(hit=>hit.classification),[...Array(calls).fill('call'),...Array(uses).fill('usage')].slice(0,maxResults));
   results.push(row);stockOrdinary++;
  }
  await client.closeGracefully();client=null;
  assert.equal(sha(fs.readFileSync(fixture)),sha(source));
  return results;
 }
 function rust(relativePath, a, source, grant=[relativePath]){
   const absolute=path.join(project,relativePath);
   fs.writeFileSync(absolute,source,{mode:0o600});
   const env={HOME:home,TMPDIR:root,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',PATH:'',REL_AI_MCP_STATE_DIR:state};
   if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
   const reply=spawnSync(bin,['--stdio','--config',config],{encoding:'utf8',cwd:project,env,timeout:12000,maxBuffer:1024*1024,input:mcpBody(1,'tools/call',{name:'relai_inspect',arguments:a})+'\n'});
   assert.equal(reply.status,0,reply.error?.message||reply.stderr);
   assert.equal(sha(fs.readFileSync(absolute)),sha(source));
   const r=JSON.parse(reply.stdout.trim());
   assert(!reply.stdout.includes(sourceMarker));assert(!reply.stdout.includes("CONST_CANARY"));assert(!reply.stdout.includes("PARAM_CANARY"));assert(!reply.stdout.includes("consume(picked)"));return r;
 }
 for(const [relativePath,declaration,fresh,counts,raw=false] of cases){
  const source=raw?declaration:'// '+sourceMarker+'\n'+declaration;
  const facts=await parseSourceFile({relativePath,source});
  assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const [hit,...rest]=facts.symbols.filter(r=>r.name===symbol);assert.equal(rest.length,0);
  assert.equal(hit.kind,'function');
  const expectedDefinition={name:symbol,qualifiedName:hit.qualifiedName,kind:hit.kind,path:relativePath,language:facts.language,
     test:isTestPath(relativePath),line:hit.startLine,column:hit.startColumn,endLine:hit.endLine,endColumn:hit.endColumn,sourceSha256:sha(source)};
  const tagged=await stockRun(relativePath,source,expectedDefinition,counts);
  for(const [i,maxResults] of [undefined,1,2].entries()){
   const r=rust(relativePath,{workspace,action:'references',symbol,maxResults},source);
   if(!fresh||mode==='candidate'){
    assert.deepEqual(projectReply(r.result?.structuredContent),tagged[i],JSON.stringify(r));
    if(!fresh)control++;else matched++;
   }else{assert.equal(r.error?.code,-32602,JSON.stringify(r));denied++;}
  }
 }
 const query={workspace,action:'references',symbol};
 const ordinary='fn picked() {}\nfn consume(PARAM_CANARY: fn()) { PARAM_CANARY(); }\nfn caller() { consume(picked); }\n';
 const failures=[
  ...[
   ordinary.replace('consume(picked)', 'unknown(picked)'),
   ordinary.replace('consume(picked)', 'consume((picked))'),
   ordinary.replace('consume(picked)', 'consume(self::picked)'),
   ordinary.replace('consume(picked)', 'consume(picked, picked)'),
   ordinary.replace('consume(picked)', 'consume(other)'),
   ordinary.replace('consume(picked)', 'self::consume(picked)'),
   ordinary.replace('fn picked() {}', 'fn picked(x: u8) {}'),
   ordinary.replace('fn picked() {}', 'fn picked() -> u8 { 1 }'),
   ordinary.replace('PARAM_CANARY: fn()', 'PARAM_CANARY: fn(u8)'),
   ordinary.replace('PARAM_CANARY: fn()', 'PARAM_CANARY: unsafe fn()'),
   ordinary.replace('PARAM_CANARY: fn()', 'mut PARAM_CANARY: fn()'),
   ordinary.replace('PARAM_CANARY();', 'let x = PARAM_CANARY; x();'),
   ordinary.replace('PARAM_CANARY();', 'PARAM_CANARY(); PARAM_CANARY();'),
   ordinary.replace('consume(picked);', 'let consume = picked; consume(picked);'),
   ordinary+'fn second(cb: fn()) { cb(); }\n',
  ].map(s=>[s]),
  [ordinary,{...query,workspace:'outside'}],
  [ordinary,{...query,path:'src/refusals.rs'}],
  [ordinary,query,null],
  [ordinary,query,['src/refusals.rs','src/control.rs']],
  [ordinary,{workspace,action:'trace',symbol}],
 ];
 const hidden=rust('src/.hidden.rs',query,ordinary);
 assert([-32601,-32602].includes(hidden.error?.code)&&!hidden.result,JSON.stringify(hidden));scopeRefusals++;
 for(const [source,argument,grant] of failures){
  const denied=rust('src/refusals.rs',argument ?? query,source,grant);
  assert([-32601,-32602].includes(denied.error?.code) && !denied.result,JSON.stringify(denied));
  scopeRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedParserProjections:cases.length,stockOrdinary,matched,denied,retained:control,scopeRefusals,scope:'actual tagged same-file function References when the selected bare unit function is passed as a value to one exact local fn() receiver; argument is usage, never an inferred call; no source or execution'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

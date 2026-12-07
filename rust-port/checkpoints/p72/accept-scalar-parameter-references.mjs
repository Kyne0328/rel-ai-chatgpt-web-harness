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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-scalar-parameter-references-'));
const workspace='scalar-parameter-references';
const decl='pub fn chosen() -> u16 { 42 }\r\n';
const integer='pub(crate) fn chosen(parameter_canary: u16) -> u16 { parameter_canary }\r\n';
const boolean='fn chosen(parameter_canary: bool) -> bool { parameter_canary }\n';
const cases=[
 ['src/mixed.rs',integer+'fn view() -> u16 { /* 🐝 */ (chosen(9876) + chosen(12)) }\r\nfn callback() { let f = chosen; }\r\n',true,[2,1]],
 ['tests/observed.rs',boolean+'fn view() { let value = (chosen); }\n',true,[0,1]],
 ['src/boolean.rs',boolean+'fn view() { chosen(false); chosen(true); }\n',true,[2,0]],
 ['src/control.rs',decl+'pub fn view() -> u16 { chosen() }\n',false,[1,0]],
 ['tests/control-usage.rs',decl+'pub fn view() { let value = chosen; }\n',false,[0,1]],
];
const symbol='chosen';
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
   for (const canary of [sourceMarker,'parameter_canary','9876','🐝','chosen(false)']) {
      assert(!reply.stdout.includes(canary));
   }
   return r;
 }
 for(const [relativePath,declaration,fresh,counts] of cases){
  const source='// '+sourceMarker+'\n'+declaration;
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
 const ordinary=decl+'fn view() -> u16 { (chosen()) }\n';
 const unary=boolean+'fn view() { chosen(true); }\n';
 const failures=[
  ...[
   unary.replace('true)',')'),
   unary.replace('true)','false, false)'),
   unary.replace('true)','1)'),
   unary.replace('true)','!false)'),
   unary.replace('true)','(true))'),
   unary.replace('true)','other())'),
   unary.replace('chosen(true)','(chosen)(true)'),
   unary.replace('chosen(true)','self::chosen(true)'),
   unary.replace('chosen(true)','crate::chosen(true)'),
   unary.replace('fn view() {','fn view() { let chosen = false;'),
   unary.replace('parameter_canary: bool','chosen: bool'),
   unary.replace('parameter_canary: bool','mut parameter_canary: bool'),
   unary.replace('parameter_canary: bool','parameter_canary: &bool'),
   unary.replace('parameter_canary: bool','parameter_canary: bool, second: bool'),
   unary.replace('fn view()','fn view(flag: bool)'),
   unary+'fn view2() { other(true); }\nfn other() {}\n',
   unary+'fn view2() { chosen(); }\n',
   unary+'fn chosen() {}\n',
   'pub(crate) '+decl+'fn view() -> u16 { chosen() }\n',
  ].map(s=>[s]),
  [ordinary,{...query,workspace:'outside'}],
  [ordinary,{...query,path:'src/refusals.rs'}],
  [unary,query,null],
  [unary,query,['src/refusals.rs','src/control.rs']],
   // Exact former refusal is a tagged positive in accept-scalar-parameter-trace.mjs.
  [unary,{workspace,action:'trace',symbol,maxDepth:2}],
  // Exact previously refused anchor is a tagged positive in accept-scalar-parameter-hover.mjs.
  [unary,{workspace,action:'hover',symbol,path:'src/refusals.rs',line:2,column:14}],
 ];
 const hidden=rust('src/.hidden.rs',query,unary);
 assert([-32601,-32602].includes(hidden.error?.code)&&!hidden.result,JSON.stringify(hidden));
 scopeRefusals++;
 for(const [source,argument,grant] of failures){
  const denied=rust('src/refusals.rs',argument ?? query,source,grant);
  assert([-32601,-32602].includes(denied.error?.code) && !denied.result,JSON.stringify(denied));
  scopeRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedParserProjections:cases.length,stockOrdinary,matched,denied,retained:control,scopeRefusals,scope:'ordinary references in one granted Rust snapshot for exact simple uses of a selected one-parameter integer/bool function; positional metadata, counts and truncation only'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

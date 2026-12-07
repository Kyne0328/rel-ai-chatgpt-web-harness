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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-scalar-parameter-trace-'));
const workspace='scalar-parameter-trace';
const decl='pub fn picked() -> u16 { 42 }\r\n';
const cases=[
 ['src/mixed.rs','pub(crate) fn picked(parameter_canary: u16) -> u16 { parameter_canary }\r\nfn view() -> u16 { /* 🐝 */ picked(9876) + picked(12) }\r\nfn callback() { let f = picked; }\r\n',true,[2,1]],
 ['tests/with-const.rs','const CONST_CANARY: bool = false;\npub fn picked(parameter_canary: bool) -> bool { parameter_canary }\nfn view() { picked(true); let retry = picked; }\n',true,[1,1]],
 ['src/refuse.rs','fn picked(parameter_canary: bool) -> bool { parameter_canary }\nfn caller() { picked(true); }\n',true,[1,0],true,'picked'],
 ['src/refusals.rs','fn chosen(parameter_canary: bool) -> bool { parameter_canary }\nfn view() { chosen(true); }\n',true,[1,0],true,'chosen'],
 ['src/control.rs',decl+'pub fn view() -> u16 { picked() }\n',false,[1,0]],
 ['tests/control-usage.rs',decl+'pub fn view() { picked(); let value = picked; }\n',false,[1,1]],
];
let symbol='picked';
const projectReply=body=>{
 assert.equal(body?.ok,true,JSON.stringify(body));assert.equal(body.action,'trace');
 assert.equal(body.symbol,symbol);
 const pos=({path,line,column,classification,language,test})=>({path,line,column,classification,language,test});
 const definitions=body.definitions?.map(({text,provider,confidence,...row})=>row);
 const {definitionPaths,recommendedReadOrder}=body;
 return {definitions,definitionPaths,recommendedReadOrder,references:body.references?.map(pos),
     directCallers:body.directCallers?.map(pos),summary:{definitions:body.summary?.definitions,directCalls:body.summary?.directCalls}};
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
   client.call(++id,'relai_inspect',{workspace,action:'trace',symbol,maxResults});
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
   assert.equal(row.summary.directCalls,Math.min(calls,maxResults??20));
   assert.equal(row.references.length,Math.min(calls+uses,maxResults??20));
   assert(row.references.every(hit=>hit.path===relativePath && hit.language==='rust' && hit.test===isTestPath(relativePath)));
   assert.deepEqual(row.references.map(hit=>hit.classification),[...Array(calls).fill('call'),...Array(uses).fill('usage')].slice(0,maxResults));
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
   assert(!reply.stdout.includes(sourceMarker));assert(!reply.stdout.includes("CONST_CANARY"));assert(!reply.stdout.includes(" = 237;"));assert(!reply.stdout.includes("parameter_canary"));assert(!reply.stdout.includes("picked(9876)"));return r;
 }
 for(const [relativePath,declaration,fresh,counts,raw=false,target='picked'] of cases){
  symbol=target;
  const source=raw?declaration:'// '+sourceMarker+'\n'+declaration;
  const facts=await parseSourceFile({relativePath,source});
  assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const [hit,...rest]=facts.symbols.filter(r=>r.name===symbol);assert.equal(rest.length,0);
  assert.equal(hit.kind,'function');
  const expectedDefinition={name:symbol,qualifiedName:hit.qualifiedName,kind:hit.kind,path:relativePath,language:facts.language,
     test:isTestPath(relativePath),line:hit.startLine,column:hit.startColumn,endLine:hit.endLine,endColumn:hit.endColumn,sourceSha256:sha(source)};
  const tagged=await stockRun(relativePath,source,expectedDefinition,counts);
  for(const [i,maxResults] of [undefined,1,2].entries()){
   const r=rust(relativePath,{workspace,action:'trace',symbol,maxResults},source);
   if(!fresh||mode==='candidate'){
    assert.deepEqual(projectReply(r.result?.structuredContent),tagged[i],JSON.stringify(r));
    const body=r.result.structuredContent;
    assert.equal(body.coverage,'explicitSingleRustFileGrant');
    assert.equal(body.semanticResolution,false);
    assert.equal(body.completeRepositoryEvidence,false);
    assert.equal(body.languageServerAttempted,false);
    assert.equal(body.truncated,counts[0]+counts[1]>(maxResults??200));
    assert.deepEqual(body.sameFileCallerFunctions,body.directCallers.map(hit=>({
       callLine:hit.line,callColumn:hit.column,function:source.split('\n')[hit.line-1].match(/fn (\w+)/)[1],functionLine:hit.line,
    })));
    assert(body.relatedSymbols.every(hit=>hit.kind==='function'&&hit.path===relativePath));
    for(const name of ['importEdges','indirectImpact','affectedTests','uiSurfaces','registrationSurfaces'])assert.equal(body[name],undefined);

    if(!fresh)control++;else matched++;
   }else{assert.equal(r.error?.code,-32602,JSON.stringify(r));denied++;}
  }
 }
 symbol='picked';
 const query={workspace,action:'trace',symbol};
 const ordinary='fn picked(parameter_canary: bool) -> bool { parameter_canary }\nfn caller() { picked(true); }\n';
 const failures=[
  ...[
   ordinary.replace('picked(true)','picked()'),
   ordinary.replace('picked(true)','picked(1)'),
   ordinary.replace('picked(true)','picked((true))'),
   ordinary.replace('picked(true)','picked(true,false)'),
   ordinary.replace('picked(true)','picked(!false)'),
   ordinary.replace('picked(true)','self::picked(true)'),
   ordinary.replace('picked(true)','crate::picked(true)'),
   ordinary.replace('picked(true);','let cb = picked;'),
   ordinary.replace('parameter_canary: bool','picked: bool'),
   ordinary.replace('parameter_canary: bool','mut parameter_canary: bool'),
   ordinary.replace('parameter_canary: bool','parameter_canary: &bool'),
   ordinary.replace('fn caller()','fn caller(other: bool)'),
   ordinary+'fn beside() { other(true); }\nfn other() {}\n',
   ordinary+'const C: bool = false;\nconst D: bool = true;\n',
  ].map(s=>[s]),
  [ordinary,{...query,workspace:'outside'}],
  [ordinary,{...query,path:'src/refusals.rs'}],
  [ordinary,query,null],
  [ordinary,query,['src/refusals.rs','src/control.rs']],
  [ordinary,{workspace,action:'trace',symbol,maxDepth:2}],
 ];
 const hidden=rust('src/.hidden.rs',query,ordinary);
 assert([-32601,-32602].includes(hidden.error?.code)&&!hidden.result,JSON.stringify(hidden));scopeRefusals++;
 for(const [source,argument,grant] of failures){
  const denied=rust('src/refusals.rs',argument ?? query,source,grant);
  assert([-32601,-32602].includes(denied.error?.code) && !denied.result,JSON.stringify(denied));
  scopeRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedParserProjections:cases.length,stockOrdinary,matched,denied,retained:control,scopeRefusals,scope:'actual tagged same-file positive Trace intersection (definition, direct bare calls, positional references, read order) for selected function with one named integer/bool parameter called with one admissible literal; no parameter name, arguments, constant or repository graph disclosed'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

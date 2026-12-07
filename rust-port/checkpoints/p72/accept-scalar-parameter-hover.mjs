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
for(const file of ['package-lock.json','src/repository/intelligence/treeSitter.js','src/repository/intelligence/languages.js','src/repository/intelligence/resolvers/index.js','vendor/tree-sitter/rust/tree-sitter-rust.wasm','test/helpers/http-mcp.mjs','test/helpers/mcp-client.mjs','src/tools/actionRegistry.js','src/repository/intelligence/queryService.js','src/repository/intelligence/inspection.js','src/codeIntelligence/lspManager.js','bin/rel-ai-mcp.js']){
  const tagged=git('show',stock+':'+file);
  assert.equal(tagged.status,0,file);assert.equal(sha(tagged.stdout),sha(fs.readFileSync(path.join(prepared,file))),file);
}
const imp=p=>import(pathToFileURL(path.join(prepared,p)).href);
const {parseSourceFile}=await imp('src/repository/intelligence/treeSitter.js');
const {isTestPath}=await imp('src/repository/intelligence/languages.js');
const {mcpBody}=await imp('test/helpers/http-mcp.mjs');
const {startMcpClient}=await imp('test/helpers/mcp-client.mjs');
assert(['control','candidate'].includes(mode));
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-scalar-parameter-hover-'));
const workspace='scalar-parameter-hover';
const cases=[
 ['src/decimal.rs','pub(crate) fn picked(parameter_canary: u16) -> u16 { parameter_canary }\r\nfn caller() -> u16 { /* 🐝 */ picked(9876) }\r\n',true,'call'],
 ['tests/value.rs','pub fn picked(parameter_canary: bool) -> bool { parameter_canary }\nfn caller() { let value = picked; }\n',true,'usage'],
 ['src/bool.rs','fn picked(parameter_canary: bool) -> bool { parameter_canary }\nfn caller() -> bool { picked(true) }\n',true,'call'],
 // Exact formerly refused fixtures from the retained Definition and References gates.
 ['src/refuse.rs','fn picked(parameter_canary: bool) -> bool { parameter_canary }\nfn caller() { picked(true); }\n',true,'call','picked',true],
 ['src/refusals.rs','fn chosen(parameter_canary: bool) -> bool { parameter_canary }\nfn view() { chosen(true); }\n',true,'call','chosen',true],
 ['src/public.rs','pub(crate) fn picked() -> u16 { 41 }\nfn caller() -> u16 { picked() }\n',false,'call'],
 ['src/private.rs','fn picked() -> () {}\nfn caller() { let value = picked; }\n',false,'usage'],
];
const symbol='picked';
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
 async function stockRun(relativePath,source,args,want){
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
  client.call(++id,'relai_inspect',args);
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
  assert.equal(body?.ok,true,JSON.stringify(body));
  assert.equal(body.action,'hover');
  assert.equal(body.fallbackResultKind,'symbol');
  assert.equal(body.intelligence?.authority,'repository-structural');
  assert.equal(body.intelligence?.fallbackUsed,true);
  assert.equal(body.definitionCount,1);
  assert(!body.hover);
  const [{text,provider,confidence,...row}]=body.definitions;
  assert.equal(provider,'tree-sitter');assert.deepEqual(row,want);stockOrdinary++;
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
 for(const [relativePath,declaration,fresh,classification,target=symbol,raw=false] of cases){
  const source=raw?declaration:'// '+sourceMarker+'\n'+declaration;
  const facts=await parseSourceFile({relativePath,source});
  assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const [hit,...rest]=facts.symbols.filter(r=>r.name===target);assert.equal(rest.length,0);
  assert.equal(hit.kind,'function');
  const projection={name:target,qualifiedName:hit.qualifiedName,kind:'function',path:relativePath,language:facts.language,
     test:isTestPath(relativePath),line:hit.startLine,column:hit.startColumn,endLine:hit.endLine,endColumn:hit.endColumn,sourceSha256:sha(source)};
  const line=raw?2:3,column=source.split('\n')[line-1].indexOf(target)+1;
  assert(column>1);
  const args={workspace,action:'hover',path:relativePath,symbol:target,line,column};
  await stockRun(relativePath,source,args,projection);
  if(fresh)admittedPositions.push({definition:projection,anchor:{line,column,classification}});
  const r=rust(relativePath,args,source);
  if(!fresh||mode==='candidate'){
   const selected=r.result?.structuredContent;
   assert.equal(r.result?.isError,false);
   assert.deepEqual(selected?.definitions,[projection],JSON.stringify(r));
   assert.equal(selected.action,'hover');
   assert.equal(selected.fallbackResultKind,'symbol');
   assert.equal(selected.coverage,'explicitSingleRustFileGrant');
   assert.equal(selected.syntaxOnly,true);
   assert.equal(selected.completeRepositoryEvidence,false);
   assert.equal(selected.semanticResolution,false);
   assert.equal(selected.languageServerAttempted,false);
   assert.equal(selected.definitionCount,1);
   assert.deepEqual(selected.anchor,{path:relativePath,line,column,classification});
   const expected = ({
    'src/decimal.rs':['pub(crate) fn picked(_: u16) -> u16','crate','u16',1],
    'tests/value.rs':['pub fn picked(_: bool) -> bool','public','bool',1],
    'src/bool.rs':['fn picked(_: bool) -> bool','private','bool',1],
    'src/refuse.rs':['fn picked(_: bool) -> bool','private','bool',1],
    'src/refusals.rs':['fn chosen(_: bool) -> bool','private','bool',1],
    'src/public.rs':['pub(crate) fn picked() -> u16','crate','u16',0],
    'src/private.rs':['fn picked() -> ()','private','()',0],
   })[relativePath];
   const [signature,visibility,explicitReturnType,parameterCount]=expected;
   assert.deepEqual(selected.structuralHover,{signature,visibility,explicitReturnType,parameterCount});
   assert.equal(selected.hover,undefined);
   for(const secret of ['OMITTED_BODY_CANARY','omitted fixture','🐝','let value','{ 41 }','parameter_canary','9876'])assert(!JSON.stringify(r).includes(secret));
   if(fresh)matched++;else control++;
  }else{assert.equal(r.error?.code,-32602,JSON.stringify(r));denied++;}
 }
 const leaf='src/refuse.rs',base='pub(crate) fn picked() {}\nfn caller() { picked() }\n';
 const query={workspace,action:'hover',path:leaf,symbol,line:2,column:15};
 const unary='fn picked(parameter_canary: bool) -> bool { parameter_canary }\nfn caller() { picked(true); }\n';
 const u={...query};
 const ref=rust(leaf,{workspace,action:'references',symbol},unary).result?.structuredContent;
 assert.equal(ref?.coverage,'explicitSingleRustFileGrant');
 assert.equal(ref.callCount,1);assert.equal(ref.referenceCount,1);
 assert.deepEqual(ref.items,[{path:leaf,line:2,column:15,classification:'call',language:'rust',test:false}]);
 const retainedQualifier=rust(leaf,{...query,column:21},base.replace('caller() { picked()', 'caller() { self::picked()')).result?.structuredContent;
 assert.deepEqual(retainedQualifier?.anchor,{path:leaf,line:2,column:21,classification:'call'});
 assert.deepEqual(retainedQualifier.structuralHover,{signature:'pub(crate) fn picked()',visibility:'crate',explicitReturnType:null,parameterCount:0});
 for(const [filename,source,argument,grant] of [
   ...[
      unary.replace('true)','false, false)'),
      unary.replace('true)','1)'),
      unary.replace('true)','"string")'),
      unary.replace('true)','!false)'),
      unary.replace('true)','(true))'),
      unary.replace('true)','other())'),
      unary.replace('true)',')'),
      unary.replace('parameter_canary: bool','mut parameter_canary: bool'),
      unary.replace('parameter_canary: bool','parameter_canary: bool, other: bool'),
      unary.replace('parameter_canary: bool','parameter_canary: Option<bool>'),
      unary.replace('parameter_canary: bool','parameter_canary: &bool'),
      unary.replace('parameter_canary: bool','picked: bool'),
      unary.replace('fn caller()','fn caller(flag: bool)'),
      unary.replace('fn caller() {','fn caller() { helper(true);')+'fn helper() {}',
      unary.replace('true)','true)')+'fn another() { picked(); }',
   ].map(s=>[leaf,s,u]),
   [leaf,unary,{...u,column:u.column+1}],
   [leaf,unary.replace('picked(true)','self::picked(true)'),{...u,column:u.column+6}],
   [leaf,unary.replace('picked(true)','self::picked'),{...u,column:u.column+6}],
   // Exact former refusal is a tagged positive in accept-scalar-parameter-trace.mjs.
   [leaf,unary,{workspace,action:'trace',symbol,maxDepth:2}],
   [leaf,unary,u,null],
   [leaf,unary,u,[leaf,'src/other.rs']],
   ['src/.hidden.rs',unary,{...u,path:'src/.hidden.rs'}],
   [leaf,base,{...query,column:16}],
   [leaf,base,{...query,line:1,column:15}],
   [leaf,base,{...query,maxResults:1}],
   [leaf,base,{...query,workspace:'other'}],
   [leaf,base,{...query,path:'src/other.rs'}],
   [leaf,base,query,null],
   [leaf,base,query,[leaf,'src/other.rs']],
   ['src/.hidden.rs',base,{...query,path:'src/.hidden.rs'}],
   ['.hidden/fixture.rs',base,{...query,path:'.hidden/fixture.rs'}],
   [leaf,base.replace('pub(crate)','pub(super)'),query],
   [leaf,base.replace('pub(crate)','pub(in crate)'),query],
   [leaf,base.replace('pub(crate)','pub (crate)'),query],
   [leaf,base.replace('pub(crate)','pub(crate )'),query],
   [leaf,'pub(crate) fn picked() {}\npub(crate) fn caller() { picked() }\n',{...query,column:26}],
   [leaf,'pub(crate) fn other() {}\nfn picked() {}\nfn caller() { picked() }\n',{...query,line:3}],
   [leaf,'pub(crate) fn picked() {}\nfn caller() { picked() }\nfn picked() {}',query],
   [leaf,base.replace('picked() {}','picked(x: u8) {}'),query],
   [leaf,base.replace('picked() {}','picked() { let picked = other; }'),query],
   [leaf,base.replace('picked() {}','picked() { panic!() }'),query],
   [leaf,base.replace('picked() {}','picked() { (other()) }'),query],
   [leaf,base+'use unresolved::Item;',query],
   [leaf,base+' /* '+'x'.repeat(8192)+' */',query],
   [leaf,base.replace('caller() { picked()', 'caller() { crate::picked()'),{...query,column:22}],
   [leaf,base,{workspace,action:'references',symbol}],
   [leaf,base,{workspace,action:'trace',symbol}],
 ]){
  const refused=rust(filename,argument,source,grant);
  assert([-32601,-32602].includes(refused.error?.code) && !refused.result,filename+':'+source+JSON.stringify(refused));
  scopeRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedParserProjections:cases.length,stockOrdinary,matched,denied,retained:control,scopeRefusals,admittedPositions,scope:'tagged ordinary Hover Symbol fallback; normalized one-parameter integer/bool signature with anonymized binding; no source bodies, docs, inferred types or provider'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

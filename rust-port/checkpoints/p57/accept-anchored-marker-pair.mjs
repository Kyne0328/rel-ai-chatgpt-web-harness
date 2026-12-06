// Tagged no-provider Implementation and Rust AST projection on synthetic files.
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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-marker-implementation-'));
const workspace='dual-markers-fixture';
const dual='pub trait Marker {}\nstruct First;\nstruct Second;\nimpl Marker for First {}\nimpl Marker for Second {}\n';
const cases=[
 ['src/dual.rs',dual,'First','Second',true],
 ['src/dual.rs',dual,'Second','First',true],
 ['tests/reorder.rs','impl Marker for Last\r\n{\r\n}\r\npub(crate) struct Last;\r\npub(crate) trait Marker {\r\n}\r\nstruct Other;\r\nimpl Marker for Other {}\r\n','Last','Other',true],
 ['src/one-line.rs','pub trait Marker {}\nstruct Alpha; struct Beta;\nimpl Marker for Alpha {} impl Marker for Beta {}\n','Beta','Alpha',true],
 ['src/old.rs','pub(crate) trait Marker { fn private_method_canary(&self); }\r\nstruct Sole;\r\nimpl Marker for Sole { fn private_method_canary(&self) {} }\r\n','Sole',null,false],
];
const symbol='Marker';
const sourceMarker='PRIVATE_COMMENT_CANARY';
let denied=0,matched=0,retained=0,stockOrdinary=0,scopeRefusals=0,client;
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
  assert.equal(body.action,'implementation');
  assert.equal(body.fallbackResultKind,'symbol');
  assert.equal(body.intelligence?.authority,'repository-structural');
  assert.equal(body.intelligence?.fallbackUsed,true);
  assert.equal(body.definitionCount,1);
  assert(!body.implementations);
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
   assert(!reply.stdout.includes(sourceMarker));assert(!reply.stdout.includes('private_method_canary'));return r;
 }
 for(const [relativePath,declaration,name,unselected,fresh] of cases){
  const source='// '+sourceMarker+'\n'+declaration;
  const facts=await parseSourceFile({relativePath,source});assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const trait=facts.symbols.find(r=>r.name===symbol);
  assert.equal(trait?.kind,'trait');
  const relation=facts.relations.filter(r=>r.type==='IMPLEMENTS');
  assert.deepEqual(relation.map(r=>[r.sourceQualifiedName,r.targetName]).sort(),[name,...(unselected?[unselected]:[])].map(n=>[n,symbol]).sort());
  const rows=source.split('\n'), prefix='impl '+symbol+' for '+name;
  const l=rows.findIndex(r=>r.includes(prefix)), start=rows[l].indexOf(prefix), line=l+1, column=start+6;
  assert(start>=0);
  const projection={name:symbol,qualifiedName:trait.qualifiedName,kind:'trait',path:relativePath,language:facts.language,test:isTestPath(relativePath),
     line:trait.startLine,column:trait.startColumn,endLine:trait.endLine,endColumn:trait.endColumn,sourceSha256:sha(source)};
  const inlineCloser=rows[l].indexOf('}',start);
  const end=inlineCloser>=0?l:rows.findIndex((row,idx)=>idx>l&&row.trimEnd()==='}');assert(end>=l);
  const endColumn=inlineCloser>=0?(fresh?inlineCloser+2:rows[l].trimEnd().length+1):rows[end].trimEnd().length+1;
  const receipt={trait:symbol,implementor:name,path:relativePath,line,column:start+1,endLine:end+1,endColumn};
  const args={workspace,action:'implementation',path:relativePath,symbol,line,column};
  await stockRun(relativePath,source,args,projection);
  const r=rust(relativePath,args,source);
  if(mode==='candidate'||!fresh){
   assert.equal(r.result?.isError,false,JSON.stringify(r));const body=r.result.structuredContent;
   assert.equal(body.action,'implementation');assert.equal(body.fallbackResultKind,'symbol');assert.equal(body.definitionCount,1);
   assert.deepEqual(body.definitions,[projection]);assert.deepEqual(body.anchor,{path:relativePath,line,column});
   assert.deepEqual(body.structuralImplementation,receipt);
   assert.equal(body.syntaxOnly,true);assert.equal(body.semanticResolution,false);assert.equal(body.completeRepositoryEvidence,false);assert.equal(body.languageServerAttempted,false);
   assert.equal(body.implementations,undefined);assert.equal(body.implementationCount,undefined);
   if(unselected)assert(!JSON.stringify(r).includes(unselected),'unselected impl was exposed');
   if(fresh)matched++;else retained++;
  }else{assert.equal(r.error?.code,-32602);denied++;}
 }
 const leaf='src/sample.rs',base='trait Marker {}\nstruct Unit;\nimpl Marker for Unit {}\n';
 const query={workspace,action:'implementation',path:leaf,symbol,line:3,column:6};
 for(const [filename,source,args,grant] of [
   [leaf,base,query,null],[leaf,base,query,[leaf,'src/other.rs']],
   ['src/.hidden.rs',base,{...query,path:'src/.hidden.rs'}],
   [leaf,base,{...query,column:7}],[leaf,base,{...query,line:1}],[leaf,base,{...query,symbol:'Unit'}],
   [leaf,base,{...query,path:'src/other.rs'}],[leaf,base,{...query,workspace:'other'}],[leaf,base,{...query,maxResults:1}],
   [leaf,base.replace('trait Marker {}','trait Marker { fn ready(); }'),query],
   [leaf,base.replace('impl Marker for Unit {}','impl Marker for Unit { fn ready() {} }'),query],
   [leaf,base+'struct Extra;',query],[leaf,base.replace('struct Unit;','struct Unit(u8);'),query],
   [leaf,base.replace('struct Unit;','type Unit = u8;'),query],[leaf,base.replace('for Unit','for Other'),query],
   [leaf,base.replace('trait Marker','trait Other'),query],[leaf,base.replace('impl Marker','impl self::Marker'),query],

   [leaf,base.replace('impl Marker','#[cfg(test)] impl Marker'),query],[leaf,base+'// '+'q'.repeat(8192),query],
   [leaf,base.replace('trait Marker {}','trait Marker {/* omit this */}'),query],
   [leaf,base.replace('impl Marker for Unit {}','impl Marker for Unit { /* omit this */ }'),query],
   [leaf,base.replace('trait Marker {}','pub(in crate) trait Marker {}'),query],
   [leaf,base.replace('struct Unit;','pub(self) struct Unit;'),query],
   [leaf,base.replace('trait Marker {}','trait Marker {\r}'),query],
   [leaf,base.replace('impl Marker for Unit {}','impl Marker for Unit {\u00a0}'),query],
   [leaf,base.replace('impl Marker for Unit {}','impl Marker for Unit {\n fn now() {}\n}'),query],
   [leaf,base.replace('impl Marker for Unit {}','impl Marker for Unit {\n #![cfg(test)]\n}'),query],
   [leaf,base.replace('impl Marker for Unit {}','impl<T> Marker for Unit {\n}'),query],

   ...[
    ['fn visit(&self);','fn other(&self) {}'],
    ['fn visit(&self);',''],
    ['', 'fn visit(&self) {}'],
    ['fn visit(&self);','fn visit(&self) { let _ = 42; }'],
    ['fn visit(&self);','fn visit(&self) { /* not layout */ }'],
    ['fn visit(&self) {}','fn visit(&self) {}'],
    ['fn visit(&mut self);','fn visit(&mut self) {}'],
    ['fn visit();','fn visit() {}'],
    ['fn visit(&self) -> ();','fn visit(&self) -> () {}'],
    ['fn visit(&self); fn other(&self);','fn visit(&self) {} fn other(&self) {}'],
    ['fn visit<T>(&self);','fn visit<T>(&self) {}'],
    ['fn visit(&self);','#[inline] fn visit(&self) {}'],
    ['fn Marker(&self);','fn Marker(&self) {}'],
    ['fn Unit(&self);','fn Unit(&self) {}'],
   ].map(([required,provided])=>[leaf,`trait Marker { ${required} }\nstruct Unit;\nimpl Marker for Unit { ${provided} }\n`,query]),

   ...[
    [dual.replace('struct Second;','struct First;'),4,6],
    [dual.replace('for Second','for First'),4,6],
    [dual.replace('struct Second;','struct Missing;'),4,6],
    [dual.replace('struct Second;','struct Second(u8);'),4,6],
    [dual.replace('impl Marker for Second {}','impl Marker for Second { /* not layout */ }'),4,6],
    [dual.replace('impl Marker for Second {}','impl Marker for Second { fn extra() {} }'),4,6],
    [dual.replace('impl Marker for Second {}','impl OtherTrait for Second {}'),4,6],
    [dual.replace('impl Marker for Second {}','impl self::Marker for Second {}'),4,6],
    [dual.replace('impl Marker for Second {}','#[cfg(any())] impl Marker for Second {}'),4,6],
    [dual.replace('pub trait Marker {}','pub trait Marker { fn visit(&self); }').replaceAll(' {}',' { fn visit(&self) {} }'),4,6],
    [dual+'struct Third;\nimpl Marker for Third {}\n',4,6],
    [dual+'use std::fmt;\n',4,6],
    [dual,4,7],[dual,4,5],[dual,1,11],[dual,5,17],
   ].map(([source,line,column])=>[leaf,source,{...query,line,column}]),

 ]){
   const refusal=rust(filename,args,source,grant);assert([-32601,-32602].includes(refusal.error?.code),JSON.stringify(refusal));scopeRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedImplementationFallbacks:stockOrdinary,taggedParserImplementorWitnesses:cases.reduce((n,row)=>n+(row[3]?2:1),0),matched,denied,retained,scopeRefusals,scope:'ordinary same-file two-implementor marker traits; only exact requested anchored impl; no unselected relation, method or body; tag implementation call returns Symbol; separately match tag Rust AST relation; no provider parity'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

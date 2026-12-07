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
const workspace='trait-declaration-implementation';
const cases=[
 ['src/simple.rs','trait Marker {}\nstruct Thing;\nimpl Marker for Thing {}\n','Thing'],
 ['tests/reorder.rs','impl Marker for Reading {}\r\npub(crate) struct Reading { measurement_canary: bool }\r\npub(crate) trait Marker {}\r\n','Reading'],
 ['src/enum.rs','pub trait Marker {}\nenum State { VariantCanary, Other }\nimpl Marker for State {}\n','State'],
 ['src/accessor.rs','trait Marker { fn private_method_canary(&self) -> u8; }\nstruct Reading { measurement_canary: u8 }\nimpl Marker for Reading { fn private_method_canary(&self) -> u8 { self.measurement_canary } }\n','Reading'],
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
   assert(!reply.stdout.includes(sourceMarker));assert(!reply.stdout.includes('private_method_canary'));
   assert(!reply.stdout.includes('measurement_canary'));assert(!reply.stdout.includes('private_pair_canary'));assert(!reply.stdout.includes('VariantCanary'));assert(!reply.stdout.includes('{ 237 }'));return r;
 }
 for(const [relativePath,declaration,name] of cases){
  const source='// '+sourceMarker+'\n'+declaration;
  const facts=await parseSourceFile({relativePath,source});assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const trait=facts.symbols.find(r=>r.name===symbol);
  assert.equal(trait?.kind,'trait');
  const relation=facts.relations.filter(r=>r.type==='IMPLEMENTS');assert.equal(relation.length,1);assert.equal(relation[0].sourceQualifiedName,name);assert.equal(relation[0].targetName,symbol);
  const rows=source.split('\n'), l=rows.findIndex(r=>r.trimStart().startsWith('impl ')), line=l+1,column=rows[l].indexOf(symbol)+1;
  const projection={name:symbol,qualifiedName:trait.qualifiedName,kind:'trait',path:relativePath,language:facts.language,test:isTestPath(relativePath),
     line:trait.startLine,column:trait.startColumn,endLine:trait.endLine,endColumn:trait.endColumn,sourceSha256:sha(source)};
  const end=rows[l].trimEnd().endsWith('}')?l:rows.findIndex((row,idx)=>idx>l&&row.trimEnd()==='}');assert(end>=l);
  const receipt={trait:symbol,implementor:name,path:relativePath,line,column:rows[l].indexOf('impl')+1,endLine:end+1,endColumn:rows[end].trimEnd().length+1};
  const declLine=projection.line, declColumn=rows[declLine-1].indexOf(symbol)+1;
  for(const [anchorLine,anchorColumn,fresh] of [[declLine,declColumn,true],[line,column,false]]){
   const args={workspace,action:'implementation',path:relativePath,symbol,line:anchorLine,column:anchorColumn};
   await stockRun(relativePath,source,args,projection);
   const r=rust(relativePath,args,source);
   if(mode==='candidate'||!fresh){
    assert.equal(r.result?.isError,false,JSON.stringify(r));const body=r.result.structuredContent;
    assert.equal(body.action,'implementation');assert.equal(body.fallbackResultKind,'symbol');assert.equal(body.definitionCount,1);
    assert.deepEqual(body.definitions,[projection]);assert.deepEqual(body.anchor,{path:relativePath,line:anchorLine,column:anchorColumn});
    assert.deepEqual(body.structuralImplementation,receipt);
    assert.equal(body.syntaxOnly,true);assert.equal(body.semanticResolution,false);assert.equal(body.completeRepositoryEvidence,false);assert.equal(body.languageServerAttempted,false);
    assert.equal(body.implementations,undefined);assert.equal(body.implementationCount,undefined);
    if(fresh)matched++;else retained++;
   }else{assert.equal(r.error?.code,-32602,JSON.stringify(r));denied++;}
  }
 }
 const leaf='src/sample.rs',base='trait Marker {}\nstruct Unit;\nimpl Marker for Unit {}\n';
 const query={workspace,action:'implementation',path:leaf,symbol,line:3,column:6};
 const single='trait Marker {}\nstruct Unit { measurement_canary: bool }\nimpl Marker for Unit {}\n';
 const layout='measurement_canary: bool';

 const methodBase='trait Marker { fn private_method_canary(&self) -> u8; }\nstruct Unit;\nimpl Marker for Unit { fn private_method_canary(&self) -> u8 { 237 } }\n';
 const fieldBase='trait Marker { fn private_method_canary(&self) -> u8; }\nstruct Unit { measurement_canary: u8, private_pair_canary: bool }\nimpl Marker for Unit { fn private_method_canary(&self) -> u8 { self.measurement_canary } }\n';
 const enumBase='trait Marker {}\nenum Unit { VariantCanary, OtherVariantCanary }\nimpl Marker for Unit {}\n';
 const atTrait={...query,line:1,column:7};
 const multiple='trait Marker {}\nstruct Unit;\nstruct Other;\nimpl Marker for Unit {}\nimpl Marker for Other {}\n';
 for(const [filename,source,args,grant] of [
   [leaf,multiple,atTrait],
   [leaf,base,{...atTrait,column:8}],
   [leaf,base,{...atTrait,line:2}],
   [leaf,base,atTrait,null],[leaf,base,atTrait,[leaf,'src/other.rs']],
   ['src/.hidden.rs',base,{...atTrait,path:'src/.hidden.rs'}],
   [leaf,base.replace('impl Marker for Unit {}','impl Marker for Other {}'),atTrait],
   [leaf,base.replace('impl Marker for Unit {}',''),atTrait],
   [leaf,base.replace('struct Unit;','struct Unit<T>;'),atTrait],
   ...[
    fieldBase.replace('self.measurement_canary','self.private_pair_canary'),
    fieldBase.replace('self.measurement_canary','self.unknown'),
    fieldBase.replace('self.measurement_canary','self.measurement_canary()'),
    fieldBase.replace('self.measurement_canary','self .measurement_canary'),
    fieldBase.replace('self.measurement_canary','self.measurement_canary + 1'),
    fieldBase.replace('self.measurement_canary','{ self.measurement_canary }'),
    fieldBase.replace('self.measurement_canary','self.measurement_canary /* x */'),
    fieldBase.replace('self.measurement_canary','self.measurement_canary;'),
    fieldBase.replace('measurement_canary: u8','pub measurement_canary: u8'),
    fieldBase.replace('measurement_canary: u8','measurement_canary: u16'),
    fieldBase.replace('struct Unit { measurement_canary: u8, private_pair_canary: bool }','struct Unit;'),
    fieldBase.replace('struct Unit { measurement_canary: u8, private_pair_canary: bool }','enum Unit { VariantCanary }'),
    fieldBase.replace('-> u8;', '-> bool;'),
    fieldBase.replaceAll('(&self)', '(&mut self)'),
   ].map(x=>[leaf,x,query]),
   [leaf,fieldBase,query,[leaf,'src/other.rs']],[leaf,fieldBase,query,null],
   ['src/.hidden.rs',fieldBase,{...query,path:'src/.hidden.rs'}],[leaf,fieldBase,{...query,column:7}],
   ...[
    methodBase.replace('-> u8;', '-> bool;'),
    methodBase.replace('-> u8 { 237 }', '-> bool { true }'),
    methodBase.replace('{ 237 }', '{ 256 }'),
    methodBase.replace('{ 237 }', '{ 025 }'),
    methodBase.replace('{ 237 }', '{ +23 }'),
    methodBase.replace('{ 237 }', '{ 23u8 }'),
    methodBase.replace('{ 237 }', '{ 23 + 7 }'),
    methodBase.replace('{ 237 }', '{ let x = 1; x }'),
    methodBase.replace('{ 237 }', '{ 237 /* body comment */ }'),
    methodBase.replace('{ 237 }', '{ return 237; }'),
    methodBase.replace('{ 237 }', '{ 237; }'),
    methodBase.replaceAll('-> u8', '-> u16'),
    methodBase.replace('fn private_method_canary(&self) -> u8 {', 'fn other(&self) -> u8 {'),
    methodBase.replaceAll('(&self)', '(&mut self)'),
    methodBase.replace('struct Unit;', 'struct Unit { private_pair_canary: u8 }'),
    methodBase.replace('struct Unit;', 'enum Unit { VariantCanary }'),
    methodBase.replace('trait Marker {', 'trait Marker { fn extra(&self);'),
   ].map(x=>[leaf,x,query]),
   [leaf,methodBase,query,[leaf,'src/other.rs']],[leaf,methodBase,query,null],
   ['src/.hidden.rs',methodBase,{...query,path:'src/.hidden.rs'}],[leaf,methodBase,{...query,column:7}],
   ...[
    '',
    'VariantCanary, VariantCanary',
    'VariantCanary, B, C, D, E',
    'VariantCanary(u8), OtherVariantCanary',
    'VariantCanary { v: u8 }, OtherVariantCanary',
    'VariantCanary = 1, OtherVariantCanary',
    '#[cfg(test)] VariantCanary, OtherVariantCanary',
    'VariantCanary, /* hidden */ OtherVariantCanary',
    'r#VariantCanary, OtherVariantCanary',
   ].map(x=>[leaf,enumBase.replace('VariantCanary, OtherVariantCanary',x),query]),
   [leaf,enumBase.replace('enum Unit','enum Unit<T>'),query],
   [leaf,enumBase.replace('enum Unit','#[repr(u8)] enum Unit'),query],
   [leaf,enumBase.replace('enum Unit','pub(in crate) enum Unit'),query],
   [leaf,enumBase.replace('trait Marker {}','trait Marker { fn visit(&self); }').replace('impl Marker for Unit {}','impl Marker for Unit { fn visit(&self) {} }'),query],
   [leaf,enumBase+'struct Other;\nimpl Marker for Other {}\n',query],
   [leaf,enumBase,query,null],[leaf,enumBase,query,[leaf,'src/other.rs']],
   [leaf,enumBase,{...query,column:7}],['src/.hidden.rs',enumBase,{...query,path:'src/.hidden.rs'}],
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
    'pub measurement_canary: bool','pub(crate) measurement_canary: bool','measurement_canary: (bool,)',
    'measurement_canary: Option<bool>','measurement_canary: Leaf','measurement_canary: other::bool',
    'measurement_canary: bool, second: u8, third: i8','measurement_canary: bool, measurement_canary: i8','measurement_canary: bool, pub second: bool','measurement_canary: bool, second: Option<u8>','measurement_canary: bool, /* gap */ second: u8','measurement_canary: bool, #[cfg(test)] second: u8','measurement_canary: bool /* opaque */',
    '#[allow(dead_code)] measurement_canary: bool','measurement_canary: &bool',
    'measurement_canary: [u8; 1]','measurement_canary: str','r#measurement_canary: bool'
   ].map(member=>[leaf,single.replace(layout,member),query]),
   [leaf,single.replace('struct Unit','struct Unit<T>'),query],
   [leaf,single.replace('trait Marker {}','trait Marker { fn visit(&self); }').replace('impl Marker for Unit {}','impl Marker for Unit { fn visit(&self) {} }'),query],
   [leaf,single+'struct Other;\nimpl Marker for Other {}\n',query],
   [leaf,single+'type Flag = bool;\n',query],
   [leaf,single,query,[leaf,'src/else.rs']],[leaf,single,query,null],[leaf,single,{...query,column:7}],

 ]){
   const refusal=rust(filename,args,source,grant);assert([-32601,-32602].includes(refusal.error?.code),JSON.stringify(refusal));scopeRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedImplementationFallbacks:stockOrdinary,taggedParserImplementsRelations:cases.length,matched,denied,retained,scopeRefusals,scope:'ordinary unqualified trait declaration anchor selects its sole verified same-file implementation, preserving exact impl anchors and refusing ambiguity; no raw source, provider or execution; tag implementation call returns Symbol; separately match tag Rust AST relation; no provider parity'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

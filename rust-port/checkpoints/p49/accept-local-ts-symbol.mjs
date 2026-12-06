// Ordinary 1.3.0 TypeScript symbol facts and local-only strict declaration scope.
// Pure tagged parse and existing ordinary local stdio on synthetic files.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const [tag,prepared,bin,expected,mode='candidate']=process.argv.slice(2);
const stock='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const clean={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(...args)=>spawnSync('/usr/bin/git',['-C',tag,...args],{env:clean,maxBuffer:8*1024*1024});
const sha=x=>crypto.createHash('sha256').update(x).digest('hex');
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),stock);
assert.equal(git('status','--porcelain','--untracked-files=all').stdout.toString().trim(),'');
assert.equal(sha(fs.readFileSync(bin)),expected);
for(const file of ['package-lock.json','src/repository/intelligence/treeSitter.js','src/repository/intelligence/languages.js','src/repository/intelligence/resolvers/index.js','vendor/tree-sitter/rust/tree-sitter-rust.wasm','vendor/tree-sitter/typescript/tree-sitter-typescript.wasm','test/helpers/http-mcp.mjs','test/helpers/mcp-client.mjs','src/tools/actionRegistry.js','src/repository/intelligence/queryService.js','bin/rel-ai-mcp.js']){
  const tagged=git('show',stock+':'+file);
  assert.equal(tagged.status,0,file);assert.equal(sha(tagged.stdout),sha(fs.readFileSync(path.join(prepared,file))),file);
}
const imp=p=>import(pathToFileURL(path.join(prepared,p)).href);
const {parseSourceFile}=await imp('src/repository/intelligence/treeSitter.js');
const {isTestPath}=await imp('src/repository/intelligence/languages.js');
const {mcpBody}=await imp('test/helpers/http-mcp.mjs');
const {startMcpClient}=await imp('test/helpers/mcp-client.mjs');
assert(['control','candidate'].includes(mode));
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-ts-declaration-scope-'));
const workspace='constant-fixture';
const cases=[
 ['src/box.d.ts','Plain','interface','export interface Plain { readonly OMIT_PROPERTY?: string; }\r\n','existing'],
 ['src/catalog.d.ts','Named','interface','/* 🐝 */ export interface Named<T> {\r\n  OMIT_PROPERTY?: T | null;\r\n}\r\n','existing'],
 ['src/names.d.ts','Units','type',"export type Units = 'OMIT_LITERAL' | 's';\n",'existing'],
 ['src/token.d.ts','Options','type','type Options = {\n  readonly OMIT_PROPERTY?: string;\n};\n','existing'],
 ['src/nondeclaration.ts','Local','interface','export interface Local { readonly OMIT_PROPERTY?: string; }\n','fresh'],
 ['tests/outline.ts','Alias','type',"/* 🐝 */ export type Alias<T> =\r\n  T | 'OMIT_LITERAL';\r\n",'fresh'],
 ['src/shape.ts','Frame','interface','interface Frame<T> extends Base<T> {\n  readonly OMIT_PROPERTY?: T;\n}\nexport type OmittedAlias = string | number;\n','fresh'],
 ['src/mixed.ts','Local','interface','export interface Local { readonly OMIT_PROPERTY?: string; }\nexport const OMIT_RUNTIME = 4271;\n','mixed'],
 ['tests/public.rs','Timer','trait','pub trait Timer { fn HiddenWake(&self); }\n','rust'],
];
const sourceMarker='PRIVATE_COMMENT_CANARY';
const taggedRows=[];
let priorDenied=0, readControls=0, retainedRust=0, retainedDts=0, matchedTs=0, stockOrdinary=0, retainedDtsCatalogs=0, strictTsCatalogs=0, mixedTsRefusals=0, boundaryRefusals=0,client;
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
 function rust(relativePath, a, source, grant=[relativePath],method='tools/call',name='relai_inspect'){
   const absolute=path.join(project,relativePath);
   fs.mkdirSync(path.dirname(absolute),{recursive:true,mode:0o700});
   fs.writeFileSync(absolute,source,{mode:0o600});
   const env={HOME:home,TMPDIR:root,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',PATH:'',REL_AI_MCP_STATE_DIR:state};
   if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
   const reply=spawnSync(bin,['--stdio','--config',config],{encoding:'utf8',cwd:project,env,timeout:12000,maxBuffer:1024*1024,input:mcpBody(1,method,method==='tools/list'?{}:{name,arguments:a})+'\n'});
   assert.equal(reply.status,0,reply.error?.message||reply.stderr);
   assert.equal(sha(fs.readFileSync(absolute)),sha(source));
   const r=JSON.parse(reply.stdout.trim());
   if(name!=='relai_read')assert(!reply.stdout.includes(sourceMarker));
   if(name==='relai_inspect'){assert(!reply.stdout.includes('Hidden'));assert(!reply.stdout.includes('OMIT_'));assert(!reply.stdout.includes('OmittedAlias'));}return r;
 }
 for(const [relativePath,symbol,kind,declaration,category] of cases){
  const source='// '+sourceMarker+'\n'+declaration;
  const facts=await parseSourceFile({relativePath,source});
  assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const [hit,...rest]=facts.symbols.filter(r=>r.name===symbol);assert.equal(rest.length,0);
  assert.equal(hit.kind,kind);
  const projection={name:symbol,qualifiedName:hit.qualifiedName,kind,path:relativePath,language:facts.language,
     test:isTestPath(relativePath),line:hit.startLine,column:hit.startColumn,endLine:hit.endLine,endColumn:hit.endColumn,sourceSha256:sha(source)};
  await stockRun(relativePath,source,symbol,projection);
  const localPositive=category==='existing'||(category==='fresh'&&mode==='candidate');
  const expectCandidate=localPositive||category==='rust';
  taggedRows.push({path:relativePath,symbol,kind,span:[projection.line,projection.column,projection.endLine,projection.endColumn],
    taggedOrdinaryCalls:2,linked:expectCandidate?'exact-positive':'refused'});
  for(const maxResults of [undefined,1]){
   const r=rust(relativePath,{workspace,action:'symbol',symbol,maxResults},source);
   if(expectCandidate){
    assert.equal(r.result?.isError,false);
    assert.deepEqual(r.result?.structuredContent?.definitions,[projection],JSON.stringify(r));
    assert.equal(r.result.structuredContent.definitionCount,1);
    if(localPositive){
     assert.equal(r.result.structuredContent.coverage,'explicitSingleTypeScriptDeclarationFileGrant');
     assert.equal(r.result.structuredContent.syntaxOnly,true);
     assert.equal(r.result.structuredContent.completeRepositoryEvidence,false);
    }
    if(category==='fresh')matchedTs++;
    else if(category==='existing')retainedDts++;
    else retainedRust++;
   }else{
    assert([-32601,-32602].includes(r.error?.code) && !r.result, JSON.stringify(r));
    if(category==='mixed')mixedTsRefusals++;
    else priorDenied++;
   }
  }
  if(category!=='rust'){
   const tools=rust(relativePath,{},source,[relativePath],'tools/list').result.tools;
   assert(!tools.some(t=>t.name==='relai_preview_typescript_declarations'));
   const inspect=tools.filter(t=>t.name==='relai_inspect');
   // A catalog sees only the granted label; whole-file syntax is checked on call.
   if(category==='existing'||mode==='candidate'){
    assert.equal(inspect.length,1);
    assert.equal(inspect[0].inputSchema.properties.action.const,'symbol');
    assert.deepEqual(inspect[0].inputSchema.required,['workspace','action','symbol']);
    assert.equal(inspect[0].inputSchema.additionalProperties,false);
    if(category==='existing')retainedDtsCatalogs++;
    if(category==='fresh')strictTsCatalogs++;
    if(category==='existing')assert.equal(inspect[0].description,'Locate one exact top-level interface or type alias in the sole explicitly granted visible TypeScript declaration file (.d.ts). A supported declaration-only file is required. Returns only declaration positions and file identity; no source, member or type data, language server, or other files.');
    else assert.equal(inspect[0].description,'Locate one exact top-level interface or type alias in the sole explicitly granted visible TypeScript .ts file. The entire file must use the supported interface and type alias syntax only; no imports or value declarations. Returns only declaration positions and file identity; no source, member or type data, language server, or other files.');
   }else assert.equal(inspect.length,0);
   const read=rust(relativePath,{workspace,paths:[relativePath],startLine:1,endLine:1,guidanceMode:'none',maxBytes:1000},
                   source,[relativePath],'tools/call','relai_read').result?.structuredContent;
   assert(read?.ok);
   assert.equal(read.items[0].sha256,sha(source));readControls++;
  }
 }
 const dts='src/refuse.d.ts',ts='src/refuse.ts', valid='export interface Contract { OMIT_PROPERTY?: number; }';
 const ask={workspace,action:'symbol',symbol:'Contract'};
 const boundaries=(leaf)=>[
  [leaf,valid,{...ask,path:leaf}],
  [leaf,valid,{...ask,workspace:'elsewhere'}],
  [leaf,valid,{...ask,action:'definition'}],
  [leaf,valid,{...ask,expectedSha256:sha(valid)}],
  [leaf,valid,ask,['src/box.d.ts',leaf]],
  [leaf,valid,ask,null],
  [leaf,valid+' interface Contract { extra: string; }',ask],
  [leaf,valid+' declare const Contract: number;',ask],
  [leaf,valid+' declare function Contract(): number;',ask],
  [leaf,valid+' import { D } from "./elsewhere";',ask],
  [leaf,valid+' namespace D {}',ask],
  [leaf,valid+' /*'+'x'.repeat(8192)+'*/',ask],
  [leaf,valid,{...ask,symbol:'Unknown'}],
 ];
 for(const [label,source,query,grants] of [
  ...boundaries(dts), ...boundaries(ts),
  ['src/.hidden.d.ts',valid,ask],
  ['src/.hidden/sub.d.ts',valid,ask],
  ['src/.hidden.ts',valid,ask],
  ['src/.hidden/sub.ts',valid,ask],
  ['src/refuse.tsx',valid,ask],
  ['src/refuse.mts',valid,ask],
  ['src/refuse.cts',valid,ask],
  ['src/refuse.TS',valid,ask],
  [ts,valid+' export const OMIT_VALUE: number;',ask],
  [ts,valid+' declare const OMIT_AMBIENT: number;',ask],
  [ts,valid+' function OMIT_RUNTIME() { return 1; }',ask],
  [ts,valid+' enum OMIT_RUNTIME { Value }',ask],
  [ts,valid+' type OMIT_MALFORMED =',ask],
 ]){
  const result=rust(label,query,source,grants);
  assert([-32601,-32602].includes(result.error?.code)&&!result.result,JSON.stringify(result));
  boundaryRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedParserProjections:cases.length,stockOrdinary,
  matchedTs,priorDenied,retainedDts,retainedRust,readControls,retainedDtsCatalogs,strictTsCatalogs,mixedTsRefusals,boundaryRefusals,taggedRows,
  scope:'ordinary local visible .d.ts and strict interface/type-only .ts exact one-file grant, declaration positions/identity only'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

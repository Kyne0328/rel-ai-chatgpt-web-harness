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
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-release-crate-header-'));
const workspace='search-fixture';
const cases=[
 ['src/pricing.rs','calibrate','pub(crate) fn calibrate() {',true],
 ['tests/scale.rs','rescale','  pub(crate) fn rescale(amount: u8) -> u8 {',true],
 ['src/marker.rs','verified','pub(crate) fn verified(n: u64) -> bool {',true],
 ['src/private.rs','observe','fn observe() {',false],
 ['tests/public.rs','value','pub fn value(n: u32) -> u32 {',false],
];
const expectedRows=(r,path,query,line,header)=>{
 assert.equal(r?.ok,true);
 assert.equal(r.query,query);
 assert.equal(r.resultCount,1);
 assert.equal(r.results?.length,1);
 const row=r.results[0];
 const exact=row.reasons.find(x=>x===`exact-symbol:${query}`);
 assert(exact);
 const headerRow=row.snippets.find(x=>x.line===line && x.text===header);
 assert(headerRow,JSON.stringify(row.snippets));
 assert.equal(row.path,path);
 assert.equal(row.language,'rust');
 assert.equal(row.test,isTestPath(path));
 return {path:row.path,language:row.language,test:row.test,reason:exact,snippet:headerRow};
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
 async function stockRun(relativePath,source,query,headerLine,header){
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
  for(const opts of [{},{maxResults:1,maxBytes:1000}]){
   client.call(++id,'relai_search',{workspace,action:'semantic',query,pathPrefix:relativePath,language:'rust',...opts});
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
   results.push(expectedRows(body,relativePath,query,headerLine,header));
   stockOrdinary++;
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
   const reply=spawnSync(bin,['--stdio','--config',config],{encoding:'utf8',cwd:project,env,timeout:12000,maxBuffer:1024*1024,input:mcpBody(1,'tools/call',{name:'relai_search',arguments:a})+'\n'});
   assert.equal(reply.status,0,reply.error?.message||reply.stderr);
   assert.equal(sha(fs.readFileSync(absolute)),sha(source));
   const r=JSON.parse(reply.stdout.trim());
   assert(!reply.stdout.includes(sourceMarker));return r;
 }
 for(const [relativePath,query,definition,fresh] of cases){
  const headerLine=2;
  const source='// '+sourceMarker+' 🦀\r\n'+definition+'\r\n    // HIDDEN_BODY_CANARY\r\n    unreachable!()\r\n}\r\n';
  const header=definition.trim();
  const facts=await parseSourceFile({relativePath,source});
  assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const [hit,...rest]=facts.symbols.filter(r=>r.name===query);assert.equal(rest.length,0);
  assert.equal(hit.kind,'function');assert.equal(hit.startLine,headerLine);
  const tagged=await stockRun(relativePath,source,query,headerLine,header);
  for(const [i,opts] of [{},{maxResults:1,maxBytes:1000}].entries()){
   const r=rust(relativePath,{workspace,action:'semantic',query,pathPrefix:relativePath,language:'rust',...opts},source);
   if(!fresh||mode==='candidate'){
    assert.deepEqual(expectedRows(r.result?.structuredContent,relativePath,query,headerLine,header),tagged[i],JSON.stringify(r));
    assert.equal(r.result.structuredContent.sourceBodyReturned,false);
    assert.equal(r.result.structuredContent.semanticResolution,false);
    assert.equal(r.result.structuredContent.results[0].declaration.column,hit.startColumn);
    assert.equal(r.result.structuredContent.results[0].declaration.sourceSha256,sha(source));
    assert(!JSON.stringify(r).includes('HIDDEN_BODY_CANARY'));
    if(!fresh)control++;else matched++;
   }else{assert.equal(r.error?.code,-32602,JSON.stringify(r));denied++;}
  }
 }
 const leaf='src/refusals.rs';
 const query={workspace,action:'semantic',query:'chosen',pathPrefix:leaf,language:'rust'};
 const ordinary='pub(crate) fn chosen() {\n}\n';
 const failures=[
  [leaf,'pub(super) fn chosen() {\n}\n'],
  [leaf,'pub(self) fn chosen() {\n}\n'],
  [leaf,'pub(in crate::area) fn chosen() {\n}\n'],
  [leaf,'pub(crate) fn chosen() { let value = "body"; }\n'],
  [leaf,'pub(crate) fn chosen() { // do not show comment\n}\n'],
  [leaf,'pub(crate) fn chosen(\n) {\n}\n'],
  [leaf,'pub(crate) fn chosen() {\n}\npub(crate) fn chosen() {\n}\n'],
  [leaf,ordinary,{...query,workspace:'outside'}],
  [leaf,ordinary,{...query,pathPrefix:'src'}],
  [leaf,ordinary,{...query,language:'javascript'}],
  [leaf,ordinary,{...query,maxBytes:999}],
  [leaf,ordinary,query,null],
  [leaf,ordinary,query,[leaf,'tests/public.rs']],
  ['src/.private.rs',ordinary,{...query,pathPrefix:'src/.private.rs'}],
 ];
 for(const [fixture,source,argument,grant] of failures){
  const denied=rust(fixture,argument ?? query,source,grant);
  assert([-32601,-32602].includes(denied.error?.code) && !denied.result,JSON.stringify(denied));
  scopeRefusals++;
 }
 assert.equal(sha(fs.readFileSync(config)),configSha);
 console.log(JSON.stringify({stock,candidateSha256:expected,mode,taggedParserProjections:cases.length,stockOrdinary,matched,denied,retained:control,scopeRefusals,scope:'exact stock semantic-search snippet projection for crate-visible ordinary Rust function headers; one explicit grant only'}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}

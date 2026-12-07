// Ordinary tagged qualified Rust Definition → exact Read → declaration Hover → References → call Hover.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const [tag,prepared,bin,digest,mode='candidate']=process.argv.slice(2);
assert(['control','candidate'].includes(mode));
const stock='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const clean={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(...args)=>spawnSync('/usr/bin/git',['-C',tag,...args],{env:clean,maxBuffer:8*1024*1024});
const sha=x=>crypto.createHash('sha256').update(x).digest('hex');
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),stock);
assert.equal(git('status','--porcelain','--untracked-files=all').stdout.toString().trim(),'');
assert.equal(sha(fs.readFileSync(bin)),digest);
for(const file of ['package-lock.json','src/repository/intelligence/treeSitter.js','src/repository/intelligence/languages.js','src/repository/intelligence/inspection.js','src/codeIntelligence/lspManager.js','src/repository/intelligence/queryService.js','src/tools/actionRegistry.js','test/helpers/http-mcp.mjs','test/helpers/mcp-client.mjs','vendor/tree-sitter/rust/tree-sitter-rust.wasm','bin/rel-ai-mcp.js']){
 const tagged=git('show',stock+':'+file);
 assert.equal(tagged.status,0,file);assert.equal(sha(tagged.stdout),sha(fs.readFileSync(path.join(prepared,file))),file);
}
const imp=p=>import(pathToFileURL(path.join(prepared,p)).href);
const {parseSourceFile}=await imp('src/repository/intelligence/treeSitter.js');
const {mcpBody}=await imp('test/helpers/http-mcp.mjs');
const {startMcpClient}=await imp('test/helpers/mcp-client.mjs');
const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-rust-navigation-hover-'));
const workspace='navigation-fixture',anchorFile='src/lib.rs',target='src/pricing.rs',symbol='quote';
const header='pub fn quote() -> u8 {';
const declaration='// PRIVATE_TARGET_COMMENT\r\n'+header+'\r\n    42 // PRIVATE_TARGET_BODY\r\n}\r\n';
const prefix='mod pricing;\r\nfn caller() -> u8 { /* 🐝 */ ';
const suffix='() }\r\n';
const spelling='crate::pricing::quote';
const cleared=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const guard=path.join(tmp,'guard.mjs'),home=path.join(tmp,'home');
const env={HOME:home,TMPDIR:tmp,PATH:'',XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
let client,stockCalls=0,linkedMatches=0,priorRefusals=0,refusals=0;

function fixture(label,source){
 const holder=fs.mkdtempSync(path.join(tmp,label)),work=path.join(holder,'workspace'),state=path.join(holder,'state');
 const config=path.join(holder,'config.json');
 fs.mkdirSync(path.join(work,'src'),{recursive:true,mode:0o700});
 fs.mkdirSync(state,{mode:0o700});
 fs.writeFileSync(path.join(work,anchorFile),source,{mode:0o600});
 fs.writeFileSync(path.join(work,target),declaration,{mode:0o600});
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[workspace]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 const tracked=[config,path.join(work,anchorFile),path.join(work,target)];
 return {work,state,config,unchanged:()=>tracked.map(f=>sha(fs.readFileSync(f)))};
}
function anchor(source,pattern){
 const row=source.split(/\r?\n/)[1],pos=row.indexOf(pattern);
 assert(pos>=0);
 return {workspace,action:'definition',symbol,path:anchorFile,line:2,column:row.slice(0,pos).length+1};
}
function readArgs(definition){
 return {workspace,paths:[definition.path],startLine:definition.line,endLine:definition.line,guidanceMode:'none',maxBytes:1000};
}
function projectDef(body,action='definition'){
 assert.equal(body?.ok,true,JSON.stringify(body));
 assert.equal(body.action,action,JSON.stringify(body));
 assert.equal(body.definitionCount,1,JSON.stringify(body));
 const [{text,provider,confidence,...observed}]=body.definitions;
 return observed;
}
function projectRead(body){
 assert.equal(body?.ok,true,JSON.stringify(body));
 assert.equal(body.items?.length,1);
 const item=body.items[0];
 const {type,path,content,bytes,returnedBytes,lineCount,lineRange,sha256,truncated}=item;
 return {type,path,content,bytes,returnedBytes,lineCount,lineRange,sha256,truncated};
}
function rust(f,step,args,grant=[anchorFile,target]){
 const procEnv={...env, REL_AI_MCP_STATE_DIR:f.state};
 if(grant)Object.assign(procEnv,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const method=step==='tools/list'?step:'tools/call';
 const res=spawnSync(bin,['--stdio','--config',f.config],{encoding:'utf8',cwd:f.work,env:procEnv,timeout:12000,maxBuffer:1024*1024,input:mcpBody(1,method,method==='tools/list'?{}:{name:step,arguments:args})+'\n'});
 assert.equal(res.status,0,res.error?.message||res.stderr);
 assert(!res.stdout.includes('PRIVATE_TARGET_'));
 return JSON.parse(res.stdout.trim());
}
function refusal(r){
 assert([-32601,-32602].includes(r.error?.code) && !r.result,JSON.stringify(r));
}
try {
 fs.mkdirSync(home,{mode:0o700});
 fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`);
 const facts=await parseSourceFile({relativePath:target,source:declaration});
 assert.equal(facts.parser,'tree-sitter');
 assert.equal(facts.parseError,false);
 const [hit,...rest]=facts.symbols.filter(x=>x.name===symbol);
 assert(!rest.length);
 const expected={name:symbol,qualifiedName:symbol,kind:'function',path:target,language:'rust',test:false,line:hit.startLine,column:hit.startColumn,endLine:hit.endLine,endColumn:hit.endColumn,sourceSha256:sha(declaration)};
 assert.equal(expected.line,2);
 const source=prefix+spelling+suffix;
 const s=fixture('stock-',source),f=fixture('linked-',source);
 const initial=s.unchanged(), held=f.unchanged();
 client=startMcpClient({root:prepared,configPath:s.config,env:{...cleared,...env,
    REL_AI_MCP_STATE_DIR:s.state,NODE_OPTIONS:'--import='+guard},timeoutMs:15000});
 let id=1;client.initialize(id);await client.waitFor(id);
 async function tagCall(name,args){
  client.call(++id,name,args);
  const reply=(await client.waitFor(id)).result;
  let body=reply?.structuredContent;
  if(body?.status==='running'){
   const operationId=body.operationId;
   assert.match(operationId,/^fallback_[0-9a-f-]+$/);
   for(let attempt=0;attempt<20;attempt++){
    client.call(++id,'relai_work',{workspace,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
    const observation=(await client.waitFor(id)).result?.structuredContent?.backgroundOperation;
    if(observation?.status!=='running'){body=observation?.result;break;}
   }
  }
  assert.equal(body?.ok,true,JSON.stringify(body));stockCalls++;return body;
 }
 const fieldsFromRead=(read,action)=>({workspace,action,symbol,path:read.path,line:read.lineRange.startLine,column:read.content.indexOf(symbol)+1});
 const references=body=>{
  assert.equal(body?.ok,true);
  assert.equal(body.callCount,1);assert.equal(body.referenceCount,2);
  return body.items.map(({path,line,column,classification,language,test})=>({path,line,column,classification,language,test}));
 };
 const first=anchor(source,'crate');
 const stockDef=projectDef(await tagCall('relai_inspect',first));assert.deepEqual(stockDef,expected);
 const linkedDef=projectDef(rust(f,'relai_inspect',first).result?.structuredContent);
 assert.deepEqual(linkedDef,stockDef);
 const stockRead=projectRead(await tagCall('relai_read',readArgs(stockDef)));
 const linkedRead=projectRead(rust(f,'relai_read',readArgs(linkedDef)).result?.structuredContent);
 assert.equal(stockRead.content,header+'\r\n');assert.deepEqual(linkedRead,stockRead);
 assert.equal(linkedRead.sha256,linkedDef.sourceSha256);
 const afterRead=fieldsFromRead(linkedRead,'hover');
 const back={...afterRead,action:'references'};
 const calledFromStock=references(await tagCall('relai_inspect',back));
 const calledFromLinked=references(rust(f,'relai_inspect',back).result?.structuredContent);
 assert.deepEqual(calledFromLinked,calledFromStock);assert.equal(calledFromLinked.length,2);
 assert.deepEqual(calledFromLinked[0],{path:first.path,line:first.line,column:first.column,classification:'call',language:'rust',test:false});
 const queries=[[afterRead,'declaration'],...calledFromLinked.map(({path,line,column,classification})=>
  [{workspace,action:'hover',symbol,path,line,column},classification])];
 const catalog=rust(f,'tools/list',{}).result.tools.filter(t=>t.name==='relai_inspect');
 assert.equal(catalog.length,1);
 assert.equal(catalog[0].inputSchema.properties.action.enum.includes('hover'),mode==='candidate');
 let observed=[];
 for(const [args,classification] of queries){
  const stockHover=await tagCall('relai_inspect',args);
  const observedStock=projectDef(stockHover,'hover');assert.deepEqual(observedStock,stockDef);
  assert.equal(stockHover.fallbackResultKind,'symbol');
  assert.equal(stockHover.intelligence?.authority,'repository-structural');
  assert.equal(stockHover.intelligence?.fallbackUsed,true);
  assert(!Object.hasOwn(stockHover,'hover'));
  const got=rust(f,'relai_inspect',args);
  if(mode==='control'){refusal(got);priorRefusals++;}else{
   const observation=got.result?.structuredContent;
   assert.equal(got.result?.isError,false,JSON.stringify(got));
   assert.deepEqual(projectDef(observation,'hover'),observedStock);
   assert.equal(observation.fallbackResultKind,'symbol');
   assert.equal(observation.completeRepositoryEvidence,false);
   assert.equal(observation.syntaxOnly,true);
   assert.equal(observation.semanticResolution,false);
   assert.equal(observation.languageServerAttempted,false);
   assert.deepEqual(observation.anchor,{path:args.path,line:args.line,column:args.column,classification});
   assert(!Object.hasOwn(observation,'hover'));assert(!Object.hasOwn(observation,'structuralHover'));
   linkedMatches++;
  }
  observed.push({path:args.path,line:args.line,column:args.column,classification});
 }
 await client.closeGracefully();client=null;
 for(const [args,grant] of [
   [{...afterRead,path:'src/unknown.rs'}],[{...afterRead,column:afterRead.column+1}],[{...afterRead,column:1}],
   [{...afterRead,maxResults:1}],[{...afterRead,symbol:'unknown'}],[{...afterRead,workspace:'other'}],
   [afterRead,null],[afterRead,[anchorFile]],[afterRead,[anchorFile,target,'src/unheld.rs']],
 ]){
  refusal(rust(f,'relai_inspect',args,grant));refusals++;
 }
 assert.deepEqual(s.unchanged(),initial);assert.deepEqual(f.unchanged(),held);
 console.log(JSON.stringify({stock,candidateSha256:digest,mode,stockCalls,linkedMatches,priorRefusals,
  refusals,observed,workflow:'qualified call → definition → exact header read → declaration hover and references → caller hover',
  syntaxOnly:true,providerExecuted:false,completeRepositoryEvidence:false,fixtureUnchanged:true}));
}finally{await client?.close();fs.rmSync(tmp,{recursive:true,force:true});}

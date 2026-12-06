// Exact ordinary tagged Rust definition -> one granted header; synthetic only.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const [tag,prepared,bin,digest,mode='control']=process.argv.slice(2);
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
const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-rust-definition-header-'));
const workspace='navigation-fixture',anchorFile='src/lib.rs',target='src/pricing.rs',symbol='quote';
const header='pub fn quote() -> u8 {';
const declaration='// PRIVATE_TARGET_COMMENT\r\n'+header+'\r\n    42 // PRIVATE_TARGET_BODY\r\n}\r\n';
const prefix='mod pricing;\r\nfn caller() -> u8 { /* 🐝 */ ';
const suffix='() }\r\n';
const spellings=['crate::pricing::quote','crate  :: pricing ::  quote','crate\t::\tpricing:: \tquote'];
const cleared=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const guard=path.join(tmp,'guard.mjs'),home=path.join(tmp,'home');
const env={HOME:home,TMPDIR:tmp,PATH:'',XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
let client,stockDefs=0,stockReads=0,passed=0,denied=0,retained=0,refusals=0;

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
function projectDef(body){
 assert.equal(body?.ok,true,JSON.stringify(body));
 assert.equal(body.action,'definition',JSON.stringify(body));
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
 const res=spawnSync(bin,['--stdio','--config',f.config],{encoding:'utf8',cwd:f.work,env:procEnv,timeout:12000,maxBuffer:1024*1024,input:mcpBody(1,'tools/call',{name:step,arguments:args})+'\n'});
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
 for(const [i,spelling] of spellings.entries()){
  const source=prefix+spelling+suffix;
  const s=fixture('stock-',source),f=fixture('rust-',source);
  const initial=s.unchanged(), rustState=f.unchanged();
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
   return body;
  }
  for(const [selector,classification] of [['crate','call'],[symbol,'usage']]){
   const args=anchor(source,selector);
   const stockResult=await tagCall('relai_inspect',args);
   assert.equal(stockResult?.intelligence?.authority,'repository-structural',JSON.stringify(stockResult));
   const got=projectDef(stockResult);
   assert.deepEqual(got,expected);stockDefs++;
   const read=(await tagCall('relai_read',readArgs(got)));
   const stockRead=projectRead(read);
   assert.equal(stockRead.content,header+'\r\n');stockReads++;
   const rustDef=rust(f,'relai_inspect',args);
   if(i===0||mode==='candidate'){
    const located=projectDef(rustDef.result?.structuredContent);
    assert.deepEqual(located,got);
    assert.equal(rustDef.result.structuredContent.anchor.classification,classification);
    assert.equal(rustDef.result.structuredContent.languageServerAttempted,false);
    const rustRead=rust(f,'relai_read',readArgs(located));
    assert.deepEqual(projectRead(rustRead.result?.structuredContent),stockRead);
    if(i===0)retained++;else passed++;
   }else{
    refusal(rustDef);denied++;
   }
  }
  await client.closeGracefully();client=null;
  assert.deepEqual(s.unchanged(),initial);
  assert.deepEqual(f.unchanged(),rustState);
 }
 // P42 previously refused this scope. P44 intentionally accepts it only
 // from a qualified caller anchor, retaining positive Definition/header paths.
 let spacedReferencesControl=false;
 {
  const source=prefix+'crate  :: pricing :: quote'+suffix;
  const fixtureRoot=fixture('spaced-caller-control-',source);
  const reply=rust(fixtureRoot,'relai_inspect',{...anchor(source,'crate'),action:'references'});
  if(mode==='candidate'){
   const body=reply.result?.structuredContent;
   assert(body?.ok);
   assert.equal(body.referenceCount,2);
   assert.equal(body.items[0].classification,'call');
   assert.equal(body.items[1].classification,'usage');
   spacedReferencesControl=true;
  }else{
   refusal(reply);
   refusals++;
  }
 }
 const wrong=[
  ['crate /* cannot admit */ :: pricing::quote'],
  ['crate ::\n pricing::quote'],
  ['crate::other::quote'],
  ['crate::pricing::quote','definition',{path:target}],
  ['crate::pricing::quote','definition',{column:1}],
  ['crate::pricing::quote','definition',{},[anchorFile]],
  ['crate::pricing::quote','definition',{},null],
 ];
 for(const [spelling,action='definition',extra={},grant] of wrong){
  const source=prefix+spelling+suffix,f=fixture('refused-',source);
  refusal(rust(f,'relai_inspect',{...anchor(source,'crate'),action,...extra},grant));
  refusals++;
 }
 console.log(JSON.stringify({stock,serviceSha256:digest,mode,stockDefinitions:stockDefs,stockTargetedReads:stockReads,spacedReferencesControl,passed,preimageRefusals:denied,retained,scopeRefusals:refusals,unchangedFixture:true}));
}finally{await client?.close();fs.rmSync(tmp,{recursive:true,force:true});}

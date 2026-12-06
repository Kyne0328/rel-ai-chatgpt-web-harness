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
const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-qualified-references-'));
const workspace='navigation-fixture',anchorFile='src/lib.rs',target='src/pricing.rs',viewer='src/viewer.rs',symbol='quote';
const third='pub fn display() -> u8 { crate::pricing::quote() }\r\n';
const header='pub fn quote() -> u8 {';
const declaration='// PRIVATE_TARGET_COMMENT\r\n'+header+'\r\n    42 // PRIVATE_TARGET_BODY\r\n}\r\n';
const prefix='mod pricing; mod viewer;\r\nfn caller() -> u8 { /* 🐝 */ ';
const suffix='() }\r\n';
const spellings=['crate::pricing::quote','crate  :: pricing ::  quote','crate\t::\tpricing:: \tquote'];
const cleared=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const guard=path.join(tmp,'guard.mjs'),home=path.join(tmp,'home');
const env={HOME:home,TMPDIR:tmp,PATH:'',XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
let client,stockComparisons=0,passed=0,denied=0,retained=0,refusals=0,retainedDefinition=0;

function fixture(label,source){
 const holder=fs.mkdtempSync(path.join(tmp,label)),work=path.join(holder,'workspace'),state=path.join(holder,'state');
 const config=path.join(holder,'config.json');
 fs.mkdirSync(path.join(work,'src'),{recursive:true,mode:0o700});
 fs.mkdirSync(state,{mode:0o700});
 fs.writeFileSync(path.join(work,anchorFile),source,{mode:0o600});
 fs.writeFileSync(path.join(work,target),declaration,{mode:0o600});
 fs.writeFileSync(path.join(work,viewer),third,{mode:0o600});
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[workspace]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 const tracked=[config,path.join(work,anchorFile),path.join(work,target),path.join(work,viewer)];
 return {work,state,config,unchanged:()=>tracked.map(f=>sha(fs.readFileSync(f)))};
}
function anchor(source,pattern){
 const row=source.split(/\r?\n/)[1],pos=row.indexOf(pattern);
 assert(pos>=0);
 return {workspace,action:'references',symbol,path:anchorFile,line:2,column:row.slice(0,pos).length+1};
}
function defMetadata(definition){
 const {text,provider,confidence,...facts}=definition;
 return facts;
}
function projectRefs(body){
 assert.equal(body?.ok,true,JSON.stringify(body));
 assert.equal(body.action,'references',JSON.stringify(body));
 const {action,symbol,referenceCount,matchCount,callCount,truncated}=body;
 const definitions=body.definitions?.map(defMetadata);
 const items=body.items?.map(({path,line,column,classification,language,test})=>({path,line,column,classification,language,test}));
 return {action,symbol,referenceCount,matchCount,callCount,truncated,definitions,items};
}
function rust(f,step,args,grant=[anchorFile,target,viewer]){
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
   for(const [j,extra] of [{},{maxResults:1}].entries()){
    const request={...args,...extra};
    const stockResult=projectRefs(await tagCall('relai_inspect',request));
    assert.deepEqual(stockResult.definitions,[expected]);
    assert.deepEqual([stockResult.callCount,stockResult.referenceCount,stockResult.matchCount],[2,4,4]);
    assert.equal(stockResult.truncated,j===1);
    assert.deepEqual(stockResult.items.map(row=>[row.path,row.classification]),
      [[anchorFile,'call'],[viewer,'call'],[anchorFile,'usage'],[viewer,'usage']].slice(0,j===1?1:4));
    stockComparisons++;
    const candidate=rust(f,'relai_inspect',request);
    if(i===0||mode==='candidate'){
     assert.deepEqual(projectRefs(candidate.result?.structuredContent),stockResult);
     assert.deepEqual(candidate.result.structuredContent.anchor,
       {path:anchorFile,line:2,column:args.column,classification});
     assert.equal(candidate.result.structuredContent.languageServerAttempted,false);
     if(i===0)retained++;else passed++;
    }else{
     refusal(candidate);denied++;
    }
   }
   const definition=rust(f,'relai_inspect',{...args,action:'definition'}).result?.structuredContent;
   assert(definition?.ok);
   assert.deepEqual(definition.definitions,[expected]);
   retainedDefinition++;
  }
  const strict={workspace,action:'references',symbol,path:target,line:2,column:8};
  if(i===0){
   const answer=rust(f,'relai_inspect',strict).result?.structuredContent;
   assert(answer?.ok);
   assert.equal(answer.anchor.classification,'declaration');
   assert.deepEqual(answer.definitions,[expected]);
   assert.equal(answer.referenceCount,4);
   const trace=rust(f,'relai_inspect',{workspace,action:'trace',symbol}).result?.structuredContent;
   assert(trace?.ok);
   assert.equal(trace.summary.directCalls,2);
  }else{
   refusal(rust(f,'relai_inspect',strict));refusals++;
   refusal(rust(f,'relai_inspect',{workspace,action:'trace',symbol}));refusals++;
  }
  await client.closeGracefully();client=null;
  assert.deepEqual(s.unchanged(),initial);
  assert.deepEqual(f.unchanged(),rustState);
 }
 const wrong=[
  ['crate /* cannot admit */ :: pricing::quote'],
  ['crate ::\n pricing::quote'],
  ['crate::other::quote'],
  ['crate :: pricing :: quote'],
  ['crate::pricing::quote','references',{path:target}],
  ['crate::pricing::quote','references',{column:1}],
  ['crate::pricing::quote','references',{},[anchorFile]],
  ['crate::pricing::quote','references',{},null],
 ];
 for(const [spelling,action='references',extra={},grant] of wrong){
  const source=prefix+spelling+suffix,f=fixture('refused-',source);
  refusal(rust(f,'relai_inspect',{...anchor(source,'crate'),action,...extra},grant));
  refusals++;
 }
 console.log(JSON.stringify({stock,serviceSha256:digest,mode,stockComparisons,retainedDefinition,passed,preimageRefusals:denied,retained,scopeRefusals:refusals,unchangedFixture:true}));
}finally{await client?.close();fs.rmSync(tmp,{recursive:true,force:true});}

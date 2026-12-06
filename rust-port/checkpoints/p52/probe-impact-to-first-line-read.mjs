// Ordinary Impact -> explicit one-line Read using only a checked existing grant member.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawn,spawnSync} from 'node:child_process';
import {createInterface} from 'node:readline';import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,...other]=process.argv.slice(2);
assert.equal(other.length,0);
assert([tag,prepared,bin].every(path.isAbsolute));
const hash=x=>createHash('sha256').update(x).digest('hex'),sha=p=>hash(fs.readFileSync(p));
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gitEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=args=>spawnSync('/usr/bin/git',args,{env:gitEnv,maxBuffer:18*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),commit);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const rel of ['bin/rel-ai-mcp.js','package-lock.json','src/mcp/results.js','src/tools/actionRegistry.js',
 'src/repository/intelligence/queryService.js','src/repository/intelligence/service.js','src/repository/intelligence/treeSitter.js','src/repository/intelligence/resolvers/javascript.js',
 'test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs','src/localRepoBridge.ts','src/tools/outputSchemas.js']){
 const ref=git(['-C',tag,'show',commit+':'+rel]);assert.equal(ref.status,0,rel);assert.equal(sha(path.join(prepared,rel)),hash(ref.stdout),rel);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const t=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p52-impact-workflow-'));
const home=path.join(t,'home'),stockState=path.join(t,'stock'),state=path.join(t,'rust');
const clean={...gitEnv,HOME:home,TMPDIR:t,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const seed='src/palette.js',neighbor='src/unused.js';
const rows=[
 {alias:'named',importer:'src/drawing.js',header:"import { pigment } from './palette.js';",observation:'firstLineLiteralNamedImport'},
 {alias:'default',importer:'src/renderer.test.js',header:'import localPigment from "./palette.js";',observation:'firstLineLiteralDefaultImport'},
 {alias:'namespace',importer:'src/consumer.test.js',header:"import * as colors from './palette.js';",observation:'firstLineLiteralNamespaceImport'}
];
const stockCfg=path.join(t,'stock.json'),cfg=path.join(t,'config.json');
const bodyMark='SYNTHETIC_BODY_MUST_NOT_RETURN',outsideMark='SYNTHETIC_OUTSIDE_GRANT_MUST_NOT_RETURN';
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(r=>[r.alias,{path:path.join(t,r.alias),commands:{},testCommands:{}}]))});
const grant=r=>[seed,r.importer];
const impactArgs=r=>({workspace:r.alias,action:'impact',paths:[seed],maxDepth:1,maxResults:2});
const pickImpact=r=>({...Object.fromEntries(['ok','workspace','action','seeds','maxDepth','impactedPaths',
 'impactedPathCount','affectedTests','truncated'].map(k=>[k,r[k]])),
 importEdges:Array.from(new Map(r.importEdges.map(edge=>[JSON.stringify(edge),edge])).values())});
function expectInputFromImpact(data,r){
 assert.equal(data.ok,true);assert.equal(data.workspace,r.alias);assert.equal(data.action,'impact');assert.equal(data.maxDepth,1);
 assert.deepEqual(data.seeds,[seed]);assert.equal(data.truncated,false);assert.equal(data.impactedPathCount,2);
 const impact=pickImpact(data);assert.deepEqual(impact.importEdges,[{from:r.importer,to:seed}]);
 assert.deepEqual(impact.impactedPaths,[{path:seed,depth:0,reason:'seed'},
  {path:r.importer,depth:1,reason:`imports:${seed}`}]);
 assert.deepEqual(impact.affectedTests,r.importer.endsWith('.test.js')?[r.importer]:[]);
 // The path is taken from the response, not parsed or looked up from source;
 // refuse any surprise label before forming the independent bounded Read.
 const importer=impact.importEdges[0].from;
 assert(grant(r).includes(importer)&&importer!==seed);
 return {workspace:data.workspace,ranges:[{path:importer,startLine:1,endLine:1}],maxBytes:1000,guidanceMode:'none'};
}
function safeWire(wire){
 const text=JSON.stringify(wire);
 assert(!text.includes(bodyMark)&&!text.includes(outsideMark)&&!text.includes(t));
}
function success(wire){
 safeWire(wire);assert.equal(wire.result?.isError,false);
 const s=wire.result.structuredContent;assert.equal(s?.ok,true);return s;
}
function exactPreview(data,r){
 assert.equal(data.workspace,r.alias);assert.equal(data.requestedCount,1);assert.equal(data.returnedCount,1);
 assert.deepEqual(data.skipped,[]);assert.equal(data.items.length,1);
 const i=data.items[0],lineRange=i.lineRange;
 const picked={path:i.path,type:i.type,content:i.content,returnedBytes:i.returnedBytes,sha256:i.sha256,truncated:i.truncated,
    startLine:lineRange?.startLine,endLine:lineRange?.endLine};
 const line=r.header+'\n';
 assert.deepEqual(picked,{path:r.importer,type:'file',content:line,returnedBytes:Buffer.byteLength(line),
  sha256:sha(path.join(t,r.alias,r.importer)),truncated:false,startLine:1,endLine:1});
 return picked;
}
async function bounded(task,label){
 let timer;const timeout=new Promise((_,reject)=>{timer=setTimeout(()=>reject(new Error('timeout: '+label)),12000);});
 try{return await Promise.race([task,timeout]);}finally{clearTimeout(timer);}
}
async function useCandidate(row,check){
 const cwd=path.join(t,row.alias),profile=path.join(state,row.alias);
 fs.mkdirSync(profile,{mode:0o700});
 const env={...clean,PATH:'',REL_AI_MCP_STATE_DIR:profile,REL_AI_MCP_READ_WORKSPACE:row.alias,REL_AI_MCP_READ_PATHS:JSON.stringify(grant(row))};
 const child=spawn(bin,['--stdio','--config',cfg],{cwd,env,stdio:['pipe','pipe','pipe']});
 let error='';child.stderr.on('data',x=>{if(error.length<4096)error+=x.toString().slice(0,4096-error.length);});
 const exited=new Promise(resolve=>{child.once('close',(code,signal)=>resolve({code,signal}));
  child.once('error',reason=>resolve({reason:reason.message}));});
 const stdout=createInterface({input:child.stdout,crlfDelay:Infinity});const iterator=stdout[Symbol.asyncIterator]();
 let id=0;
 try{
  const exchange=async(method,params)=>{
   const current=++id;child.stdin.write(mcpBody(current,method,params)+'\n');
   const result=await bounded(iterator.next(),method);assert(!result.done,error);
   const wire=JSON.parse(result.value);assert.equal(wire.id,current);return wire;
  };
  const call=(name,args)=>exchange('tools/call',{name,arguments:args});
  const out=await check(exchange,call);
  child.stdin.end();const closed=await bounded(exited,'candidate clean EOF');
  assert.deepEqual(closed,{code:0,signal:null},error);
  const extra=await bounded(iterator.next(),'no extra response');assert(extra.done);
  return {...out,replies:id,cleanEof:true};
 }finally{
  if(child.exitCode===null&&child.signalCode===null)child.kill('SIGKILL');
  stdout.close();await exited;
 }
}
let stock,stockCalls=0;const summaries=[];
try{
 for(const d of [home,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const r of rows){
  const project=path.join(t,r.alias),dir=path.join(project,'src');
  fs.mkdirSync(project,{mode:0o700});fs.mkdirSync(dir,{mode:0o700});
  const exportMode=r.alias==='default'?'default ':'';
  fs.writeFileSync(path.join(project,seed),`export ${exportMode}function pigment(shade) {\n  return shade; // ${bodyMark}\n}\n`,{mode:0o600});
  fs.writeFileSync(path.join(project,r.importer),`${r.header}\nexport function placeholder(level) {\n  return level; // ${bodyMark}\n}\n`,{mode:0o600});
  fs.writeFileSync(path.join(project,neighbor),`export const unrelated = '${outsideMark}';\n`,{mode:0o600});
 }
 fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});fs.writeFileSync(cfg,config(state),{mode:0o600});
 const tracked=[cfg,stockCfg,...rows.flatMap(r=>[seed,r.importer,neighbor].map(f=>path.join(t,r.alias,f)))];
 const stamp=tracked.map(sha);
 stock=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:30000});
 let next=1;stock.initialize(next);await stock.waitFor(next);
 for(const row of rows){
  stock.call(++next,'relai_inspect',impactArgs(row));let oldImpact=success(await stock.waitFor(next));stockCalls++;
  if(oldImpact.status==='running'){
   const operationId=oldImpact.operationId;assert.equal(typeof operationId,'string');
   for(let attempt=0;attempt<50;attempt++){
    stock.call(++next,'relai_work',{workspace:row.alias,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
    const wire=await stock.waitFor(next);safeWire(wire);const operation=wire.result?.structuredContent?.backgroundOperation;
    assert(operation,'The result request must identify the same tagged Impact fixture operation.');
    if(operation.status!=='running'){oldImpact=operation.result;break;}
   }
  }
  const readArgs=expectInputFromImpact(oldImpact,row);
  stock.call(++next,'relai_read',readArgs);const oldPreview=exactPreview(success(await stock.waitFor(next)),row);stockCalls++;
  const summary=await useCandidate(row,async(exchange,call)=>{
   const discovered=(await exchange('server/discover',{})).result;
   assert(discovered?.supportedVersions?.includes('2026-07-28'));
   const listed=(await exchange('tools/list',{})).result.tools;
   const inspect=listed.find(x=>x.name==='relai_inspect'),read=listed.find(x=>x.name==='relai_read');
   assert(inspect?.inputSchema?.properties?.action?.enum?.includes('impact'));
   assert(inspect.annotations.readOnlyHint===true&&read?.annotations?.readOnlyHint===true);
   const newImpact=success(await call('relai_inspect',impactArgs(row)));
   assert.equal(newImpact.coverage,'exactGrantedSiblingPair');assert.equal(newImpact.observation,row.observation);
   assert([newImpact.sourceReturned,newImpact.semanticResolution,newImpact.transitiveTraversal,newImpact.completeRepositoryEvidence].every(x=>x===false));
   assert(!Object.hasOwn(newImpact,'source')&&!Object.hasOwn(newImpact,'snippets'));
   const followup=expectInputFromImpact(newImpact,row);
   assert.deepEqual(pickImpact(newImpact),pickImpact(oldImpact));assert.deepEqual(newImpact.importEdges,pickImpact(oldImpact).importEdges);
   assert.deepEqual(followup,readArgs);
   const preview=exactPreview(success(await call('relai_read',followup)),row);
   assert.deepEqual(preview,oldPreview);
   const denied=await call('relai_read',{...followup,ranges:[{path:neighbor,startLine:1,endLine:1}]});
   safeWire(denied);assert(denied.error&&[-32601,-32602].includes(denied.error.code)&&!denied.result);
   return {form:row.alias,observation:row.observation,stockRawEdgeCount:oldImpact.importEdges.length,
    exactHeaderBytes:preview.returnedBytes,previewLine:preview.startLine,fileShaMatched:true,ungrantedNeighborRefused:true};
  });
  summaries.push(summary);
 }
 await stock.closeGracefully();stock=null;
 assert.deepEqual(tracked.map(sha),stamp);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({commit,binarySha256:binHash,workflow:'relai_inspect:impact -> relai_read:exact first importer line',
  chainCount:summaries.length,ordinaryStockCalls:stockCalls,selectedPathCameFromCheckedDistinctEdge:true,
  sameCandidateProcessPerChain:true,sourceBodyNotReturned:true,fixtureAndBinaryUnchanged:true,summaries,productPatch:false}));
}finally{await stock?.close();fs.rmSync(t,{recursive:true,force:true});}

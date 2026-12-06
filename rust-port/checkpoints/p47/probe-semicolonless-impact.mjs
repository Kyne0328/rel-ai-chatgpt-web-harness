// Actual ordinary tagged Impact and no-body first-line ASI custody boundaries.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';import {pathToFileURL} from 'node:url';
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
 'test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['-C',tag,'show',commit+':'+rel]);assert.equal(ref.status,0,rel);assert.equal(sha(path.join(prepared,rel)),hash(ref.stdout),rel);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const t=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p47-asi-impact-'));
const home=path.join(t,'home'),stockState=path.join(t,'stock'),state=path.join(t,'rust');
const clean={...gitEnv,HOME:home,TMPDIR:t,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const seed='src/palette.js',plainView='src/drawing.js',testView='src/renderer.test.js';
const simple='import { pigment } from \'./palette.js\'';
const renamed='import { pigment as localPigment } from "./palette.js"';
const remark='// NO_SOURCE_BODY_MARKER';
const body=`export function preview(shade) {\n  return shade; ${remark}\n}\n`;
const rows=[
 {alias:'eof',importer:plainView,source:simple},
 {alias:'newline',importer:plainView,source:simple+'\n'+body},
 {alias:'attribute',importer:plainView,source:simple+"\nwith { type: 'json' };\n"+body},
 {alias:'aliascrlf',importer:testView,source:(renamed+'\n'+body).replaceAll('\n','\r\n')},
 {alias:'plain',importer:plainView,source:simple+';\n'+body,retained:true},
 {alias:'alias',importer:testView,source:renamed+';\n'+body,retained:true}
];
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(r=>[r.alias,{path:path.join(t,r.alias),commands:{},testCommands:{}}]))});
const stockCfg=path.join(t,'stock.json'),cfg=path.join(t,'config.json');
const uniqueEdges=edges=>Array.from(new Map(edges.map(edge=>[JSON.stringify(edge),edge])).values());
const pick=r=>({...Object.fromEntries(['ok','workspace','action','seeds','maxDepth','impactedPaths',
 'impactedPathCount','affectedTests','truncated'].map(k=>[k,r[k]])),importEdges:uniqueEdges(r.importEdges)});
const denied=wire=>{assert(wire.error&&[-32601,-32602].includes(wire.error.code)&&!wire.result,JSON.stringify(wire));};
const req=r=>({workspace:r.alias,action:'impact',paths:[seed],maxDepth:1,maxResults:2});
function rpc(row,args,grant=[seed,row.importer],method='tools/call'){
 const params=method==='tools/call'?{name:'relai_inspect',arguments:args}:{};
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:row.alias,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const p=spawnSync(bin,['--stdio','--config',cfg],{cwd:path.join(t,row.alias),env,input:mcpBody(1,method,params)+'\n',encoding:'utf8',timeout:12000,maxBuffer:1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('NO_SOURCE_BODY_MARKER'));
 const wire=JSON.parse(p.stdout.trim());assert.equal(wire.id,1);return wire;
}
function headerSeenByImpact(s){
 const data=Buffer.from(s),prefix=data.subarray(0,512),lf=prefix.indexOf(10);
 if(lf<0)return prefix.toString('utf8');
 return prefix.subarray(0,lf>0&&prefix[lf-1]===13?lf-1:lf).toString('utf8');
}
const firstHeaders=Object.fromEntries(rows.map(r=>[r.alias,headerSeenByImpact(r.source)]));
assert.equal(firstHeaders.eof,firstHeaders.newline);assert.equal(firstHeaders.eof,firstHeaders.attribute);
assert.notEqual(rows[0].source,rows[1].source);assert.notEqual(rows[1].source,rows[2].source);
let client,publicCalls=0,boundaryRefusals=0,retained=0;const stockEdgeCounts={};
try{
 for(const d of [home,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const row of rows){
   const project=path.join(t,row.alias),d=path.join(project,'src');
   fs.mkdirSync(project,{mode:0o700});fs.mkdirSync(d,{mode:0o700});
   fs.writeFileSync(path.join(project,seed),`export function pigment(shade) {\n  return shade; ${remark}\n}\n`,{mode:0o600});
   fs.writeFileSync(path.join(project,row.importer),row.source,{mode:0o600});
 }
 fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});fs.writeFileSync(cfg,config(state),{mode:0o600});
 const tracked=[cfg,stockCfg,...rows.flatMap(r=>[path.join(t,r.alias,seed),path.join(t,r.alias,r.importer)])],stamp=tracked.map(sha);
 const expected=[];
 client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:30000});
 let next=1;client.initialize(next);await client.waitFor(next);
 for(const row of rows){
   client.call(++next,'relai_inspect',req(row));const wire=await client.waitFor(next);publicCalls++;
   assert.equal(wire.result?.isError,false,JSON.stringify(wire));
   let data=wire.result.structuredContent;
   if(data?.status==='running'){
    const operationId=data.operationId;assert.equal(typeof operationId,'string');
    for(let attempt=0;attempt<50;attempt++){
     client.call(++next,'relai_work',{workspace:row.alias,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
     const retrieved=(await client.waitFor(next)).result?.structuredContent?.backgroundOperation;
     assert(retrieved,'Result must refer to the same ordinary tagged fixture operation.');
     if(retrieved.status!=='running'){data=retrieved.result;break;}
    }
   }
   assert.equal(data?.ok,true,JSON.stringify(data)??'No tagged impact result');assert.equal(data.action,'impact');
   stockEdgeCounts[row.alias]=data.importEdges.length;
   assert.deepEqual(uniqueEdges(data.importEdges),[{from:row.importer,to:seed}]);
   assert.deepEqual(data.impactedPaths,[{path:seed,depth:0,reason:'seed'},{path:row.importer,depth:1,reason:`imports:${seed}`}]);
   assert.deepEqual(data.affectedTests,row.importer===testView?[testView]:[]);
   expected.push(pick(data));
 }
 await client.close();client=null;
 for(const [i,row] of rows.entries()){
  const wire=rpc(row,req(row));
  if(!row.retained){denied(wire);boundaryRefusals++;continue;}
  assert.equal(wire.result?.isError,false,JSON.stringify(wire));const data=wire.result.structuredContent;
  assert.deepEqual(pick(data),expected[i]);
  assert.equal(data.coverage,'exactGrantedSiblingPair');assert.equal(data.observation,'firstLineLiteralNamedImport');
  assert.equal(data.affectedTestsBasis,'importerFilenameOnly');
  assert([data.sourceReturned,data.semanticResolution,data.transitiveTraversal,data.completeRepositoryEvidence].every(x=>x===false));
  assert(!Object.hasOwn(data,'source')&&!Object.hasOwn(data,'snippets'));
  assert.deepEqual(wire.result.content,[{type:'text',text:'One direct literal import in the exact granted file pair. Use this as a review hint, not full project impact.'}]);
  retained++;
 }
 const prior=rows[4],args=req(prior);
 denied(rpc(prior,args,null));denied(rpc(prior,args,[seed]));
 denied(rpc(prior,{...args,maxDepth:2}));denied(rpc(prior,{...args,paths:[seed,prior.importer]}));
 denied(rpc(prior,{...args,paths:['src/not-granted.js']}));
 const listing=rpc(prior,null,[seed,prior.importer],'tools/list').result.tools.find(t=>t.name==='relai_inspect');
 assert(listing.inputSchema.properties.action.enum.includes('impact'));
 assert.deepEqual(tracked.map(sha),stamp);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({commit,binarySha256:binHash,publicCalls,ordinaryAsiCases:3,attributeContinuationControl:1,
  retainedExactPositives:retained,firstLineBoundaryRefusals:boundaryRefusals,additionalRefusals:5,stockEdgeCounts,
  firstLineIndistinguishable:['eof','newline','attribute'],oldImportRepliesAndFixtureUnchanged:true,
  sourceReturned:false,scope:'synthetic exact sibling named imports; distinct tagged edge projection only; no product patch'}));
}finally{await client?.close();fs.rmSync(t,{recursive:true,force:true});}

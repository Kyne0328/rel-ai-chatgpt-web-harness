// Actual public MCP impact comparison on disposable fixture JavaScript only.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode,...other]=process.argv.slice(2);
assert.equal(other.length,0);assert(['control','focused','candidate'].includes(mode));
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
const t=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p48-default-impact-'));
const home=path.join(t,'home'),stockState=path.join(t,'stock'),state=path.join(t,'rust');
const clean={...gitEnv,HOME:home,TMPDIR:t,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const seed='src/palette.js',plainView='src/drawing.js',testView='src/renderer.test.js';
const rows=[
 {alias:'one',source:'pigment',local:'colorForPreview',importer:testView,defaultImport:true},
 {alias:'two',source:'adjust',local:'AdjustForPreview',importer:plainView,quote:'"',defaultImport:true},
 {alias:'three',source:'shape',local:'_shapeForPreview',importer:plainView,space:'\t',defaultImport:true,nl:'\r\n'},
 {alias:'four',source:'calibrate',local:'calibrateForPreview',importer:testView,indent:'  ',defaultImport:true},
 {alias:'plain',source:'stroke',local:null,importer:plainView},
 {alias:'importalias',source:'polish',local:'polishLocal',importer:testView},
 {alias:'reexport',source:'blend',local:'blendLocal',importer:testView,reexport:true}
];
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(r=>[r.alias,{path:path.join(t,r.alias),commands:{},testCommands:{}}]))});
const stockCfg=path.join(t,'stock.json'),cfg=path.join(t,'config.json');
const uniqueEdges=edges=>Array.from(new Map(edges.map(edge=>[JSON.stringify(edge),edge])).values());
const pick=r=>({...Object.fromEntries(['ok','workspace','action','seeds','maxDepth','impactedPaths',
 'impactedPathCount','affectedTests','truncated'].map(k=>[k,r[k]])),importEdges:uniqueEdges(r.importEdges)});
const denied=wire=>{assert(wire.error&&[-32601,-32602].includes(wire.error.code)&&!wire.result,JSON.stringify(wire));};
const req=r=>({workspace:r.alias,action:'impact',paths:[seed],maxDepth:1,maxResults:2});
function line(r){
 const q=r.quote??"'",s=r.space??' ',padding=r.indent??'';
 if(r.defaultImport)return `${padding}import${s}${r.local}${s}from${s}${q}./palette.js${q};`;
 const spec=r.local===null?r.source:`${r.source}${s}as${s}${r.local}`;
 return `${padding}${r.reexport?'export':'import'} { ${spec} } from ${q}./palette.js${q};`;
}
function rpc(row,args,grant=[seed,row.importer],method='tools/call',connector=false){
 const params=method==='tools/call'?{name:'relai_inspect',arguments:args}:{};
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:row.alias,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const focused=mode==='focused';
 const input=focused?JSON.stringify({method,params,workspace:row.alias,grant,project:path.join(t,row.alias),connector}):mcpBody(1,method,params);
 const p=spawnSync(bin,focused?[]:['--stdio','--config',cfg],{cwd:path.join(t,row.alias),env,input:input+'\n',encoding:'utf8',timeout:12000,maxBuffer:1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('NO_SOURCE_BODY_MARKER'));
 return JSON.parse(p.stdout.trim());
}
let client,realCalls=0,positives=0,failClosed=0,previousDefaultRefusals=0;const stockEdgeCounts={};
try{
 for(const d of [home,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const row of rows){
   const project=path.join(t,row.alias),d=path.join(project,'src');
   fs.mkdirSync(project,{mode:0o700});fs.mkdirSync(d,{mode:0o700});
   const nl=row.nl??'\n';
   fs.writeFileSync(path.join(project,seed),[`export ${row.defaultImport?'default ':''}function ${row.source}(shade) {`,'  return shade; // NO_SOURCE_BODY_MARKER','}',''].join(nl));
   const value=row.reexport?'shade':`${row.local??row.source}(shade)`;
   fs.writeFileSync(path.join(project,row.importer),[line(row),'export function paint(shade) {',`  return ${value}; // NO_SOURCE_BODY_MARKER`,'}',''].join(nl));
 }
 fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});fs.writeFileSync(cfg,config(state),{mode:0o600});
 const expected=[];
 client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:30000});
 let next=1;client.initialize(next);await client.waitFor(next);
 for(const row of rows){
   const args=req(row);
   client.call(++next,'relai_inspect',args);
   const wire=await client.waitFor(next);realCalls++;
   assert.equal(wire.result?.isError,false,JSON.stringify(wire));
   let data=wire.result.structuredContent;
   if(data?.status==='running'){
    const operationId=data.operationId;assert.equal(typeof operationId,'string');
    for(let attempt=0;attempt<50;attempt++){
     client.call(++next,'relai_work',{workspace:row.alias,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
     const retrieved=(await client.waitFor(next)).result?.structuredContent?.backgroundOperation;
     assert(retrieved,'Read-only operation result must refer to the same stock impact task.');
     if(retrieved.status!=='running'){data=retrieved.result;break;}
    }
   }
   assert.equal(data?.ok,true,JSON.stringify(data)??'No tagged impact result');
   assert.equal(data.action,'impact',JSON.stringify(data).slice(0,5000));
   stockEdgeCounts[row.alias]=data.importEdges.length;
   assert.deepEqual(uniqueEdges(data.importEdges),[{from:row.importer,to:seed}]);
   assert.deepEqual(data.impactedPaths,[{path:seed,depth:0,reason:'seed'},{path:row.importer,depth:1,reason:`imports:${seed}`}]);
   assert.deepEqual(data.affectedTests,row.importer===testView?[testView]:[]);
   expected.push(pick(data));
 }
 await client.close();client=null;
 const paths=[cfg,stockCfg,...rows.flatMap(r=>[path.join(t,r.alias,seed),path.join(t,r.alias,r.importer)])];
 const before=paths.map(sha);
 for(const [index,row] of rows.entries()){
   const reply=rpc(row,req(row));
   if(row.defaultImport&&mode==='control'){denied(reply);previousDefaultRefusals++;}
   else{
    assert.equal(reply.result?.isError,false,JSON.stringify(reply));
    const data=reply.result.structuredContent;
    assert.deepEqual(pick(data),expected[index]);
    assert.equal(data.coverage,'exactGrantedSiblingPair');
    assert.equal(data.sourceReturned,false);assert.equal(data.semanticResolution,false);assert.equal(data.transitiveTraversal,false);
    assert.equal(data.completeRepositoryEvidence,false);
    const kind=row.defaultImport?'default import':row.reexport?'re-export':'import';
    assert.deepEqual(reply.result.content,[{type:'text',text:`One direct literal ${kind} in the exact granted file pair. Use this as a review hint, not full project impact.`}]);
    assert.equal(data.next,`Review the shown direct ${kind}. No other files or runtime relationships were inspected.`);
    assert(!Object.hasOwn(data,'source')&&!Object.hasOwn(data,'snippets'));
    assert.equal(data.observation,row.defaultImport?'firstLineLiteralDefaultImport':row.reexport?'firstLineLiteralNamedReexport':'firstLineLiteralNamedImport');
    assert.equal(data.affectedTestsBasis,row.reexport?'reexporterFilenameOnly':'importerFilenameOnly');
    if(row.defaultImport)positives++;
   }
   if(row.local)assert(!JSON.stringify(reply).includes(row.local));
   if(row.defaultImport) {
    const related=rpc(row,{workspace:row.alias,action:'related',symbol:row.source});
    denied(related);failClosed++;
   }
 }
 const row=rows[0],args=req(row),importFile=path.join(t,row.alias,row.importer),saved=fs.readFileSync(importFile);
 const extras=[
   "import colorForPreview, { tint } from './palette.js';",
   "import colorForPreview, * as rest from './palette.js';",
   "import * as colorForPreview from './palette.js';",
   "import colorForPreview as tint from './palette.js';",
   "import colorForPreview from './different.js';",
   "import colorForPreview from './palette';",
   "import return from './palette.js';",
   "import colorForPreview /* note */ from './palette.js';",
   "import colorForPreview from './palette.js'",
   "import colorForPreview from './palette.js' with { type: 'json' };",
   "import './palette.js';",
   "// comment\r\nimport colorForPreview from './palette.js';"
 ];
 let namespacePreviouslyDeniedNowVerified=0,sideEffectPreviouslyDeniedNowVerified=0;
 for(const text of extras){
   fs.writeFileSync(importFile,text);
   const reply=rpc(row,args);
   if(mode==='candidate' && text==="import * as colorForPreview from './palette.js';"){
     assert.equal(reply.result?.isError,false,JSON.stringify(reply));
     const data=reply.result.structuredContent;
     assert.deepEqual(pick(data),expected[0]);
     assert.equal(data.observation,'firstLineLiteralNamespaceImport');
     assert.equal(data.coverage,'exactGrantedSiblingPair');
     assert.equal(data.sourceReturned,false);
     assert.equal(data.semanticResolution,false);
     assert.equal(data.transitiveTraversal,false);
     assert(!JSON.stringify(reply).includes('colorForPreview'));
     namespacePreviouslyDeniedNowVerified++;
   }else if(mode==='candidate' && text==="import './palette.js';"){
     assert.equal(reply.result?.isError,false,JSON.stringify(reply));
     const data=reply.result.structuredContent;
     assert.deepEqual(pick(data),expected[0]);
     assert.equal(data.observation,'firstLineLiteralSideEffectImport');
     assert.equal(data.coverage,'exactGrantedSiblingPair');
     assert.equal(data.sourceReturned,false);
     assert.equal(data.semanticResolution,false);
     assert.equal(data.transitiveTraversal,false);
     assert.equal(data.completeRepositoryEvidence,false);
     assert.equal(data.affectedTestsBasis,'importerFilenameOnly');
     assert(!Object.hasOwn(data,'source')&&!Object.hasOwn(data,'snippets'));
     sideEffectPreviouslyDeniedNowVerified++;
   }else{denied(reply);failClosed++;}
 }
 fs.writeFileSync(importFile,saved);
 for(const bad of [{...args,maxDepth:2},{...args,paths:[row.importer]},{...args,paths:[seed,row.importer]},
  {...args,paths:['src/not-granted.js']},{...args,workspace:'foreign'},{...args,symbol:'pigment'}]){denied(rpc(row,bad));failClosed++;}
 if(mode==='focused')denied(rpc(row,args,[seed,row.importer],'tools/call',true));else denied(rpc(row,args,null));failClosed++;
 assert.deepEqual(paths.map(sha),before);assert.equal(sha(bin),binHash);
 const tools=rpc(row,null,[seed,row.importer],'tools/list').result.tools;
 const inspect=tools.find(t=>t.name==='relai_inspect');assert(inspect);
 assert(inspect.description.includes('impact: report one direct first-line named ESM import (one binding, optionally renamed with as) from the exact pregranted sibling JavaScript file. Supply one granted seed in paths and maxDepth:1. No transitive resolution, graph, execution, or source excerpts.'));
 assert(inspect.description.includes('Also recognizes one explicit first-line named re-export (one binding, optionally renamed with as) of the same exact pregranted sibling.'));
 assert.equal(inspect.description.includes('single first-line default import'),mode!=='control');
 console.log(JSON.stringify({mode,commit,binarySha256:binHash,actualTaggedImpactCalls:realCalls,matchedDefaultImportMetadata:positives,
  previousDefaultRefusals,retainedDependencyControls:3,failClosed,namespacePreviouslyDeniedNowVerified,sideEffectPreviouslyDeniedNowVerified,fixtureAndBinaryUnchanged:true,
  scope:'one semicolon-terminated first-line default import from a pregranted exact sibling; distinct direct file edge metadata only; named imports, re-export and Related unchanged',
  stockEdgeCounts,rawWireParityNotClaimed:true,
  parity:'exact seed/depth/path/test/truncation fields and the distinct edge set. Stock may report duplicate observations of an edge; Rust yields one lexical observation.'}));
}finally{await client?.close();fs.rmSync(t,{recursive:true,force:true});}

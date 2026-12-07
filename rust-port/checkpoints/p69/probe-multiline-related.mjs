// Actual ordinary Related multiline/header-only boundary test with synthetic JS files.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode="candidate"]=process.argv.slice(2);
assert(["candidate","control","focused"].includes(mode));
assert([tag,prepared,bin].every(path.isAbsolute));
const hash=x=>createHash('sha256').update(x).digest('hex'),sha=p=>hash(fs.readFileSync(p));
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gitEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=args=>spawnSync('/usr/bin/git',args,{env:gitEnv,maxBuffer:18*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),commit);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const rel of ['bin/rel-ai-mcp.js','package-lock.json','src/mcp/results.js','src/tools/actionRegistry.js',
 'src/repository/intelligence/queryService.js','src/repository/intelligence/service.js','src/repository/intelligence/treeSitter.js',
 'test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['-C',tag,'show',commit+':'+rel]);assert.equal(ref.status,0,rel);assert.equal(sha(path.join(prepared,rel)),hash(ref.stdout),rel);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const t=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p69-multiline-'));
const home=path.join(t,'home'),stockState=path.join(t,'stock'),state=path.join(t,'rust');
const clean={...gitEnv,HOME:home,TMPDIR:t,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const sameExport=['export function adjust(shade) {'];
const sameImport=['import {','  adjust as localAdjust',"} from './zpalette.js';"];
const rows=[
 {id:'exportlines',original:'calibrate',exporter:'src/palette.js',importer:'src/renderer.test.js',
  exportHeader:['export function calibrate(','  shade,','  other',') {'],importHeader:["import { calibrate } from './palette.js';"],importLine:1},
 {id:'importlines',original:'adjust',local:'localAdjust',exporter:'src/zpalette.js',importer:'src/drawing.js',
  exportHeader:sameExport,importHeader:sameImport,importLine:2},
 {id:'bothlines',original:'restore',local:'paint',exporter:'src/palette.js',importer:'src/drawing.js',
  exportHeader:['export async function restore(','  shade',') {'],importHeader:['import {','  restore as paint',"} from './palette.js';"],importLine:2,nl:'\r\n'},
 {id:'otherliteral',original:'adjust',local:'localAdjust',exporter:'src/zpalette.js',importer:'src/drawing.js',
  exportHeader:sameExport,importHeader:[sameImport[0],sameImport[1],"} from './different.js';"],importLine:2},
 {id:'plain',original:'stroke',exporter:'src/palette.js',importer:'src/drawing.js',
  exportHeader:['export function stroke(shade) {'],importHeader:["import { stroke } from './palette.js';"],importLine:1,retained:true},
 {id:'asyncalias',original:'smooth',local:'polished',exporter:'src/zpalette.js',importer:'src/renderer.test.js',
  exportHeader:['export async function smooth(shade) {'],importHeader:["import { smooth as polished } from './zpalette.js';"],importLine:1,retained:true,nl:'\r\n'}
];
const cfg=path.join(t,'rust.json'),stockCfg=path.join(t,'stock.json'),guard=path.join(t,'deny-process-and-network.mjs');
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(r=>[r.id,{path:path.join(t,r.id),commands:{},testCommands:{}}]))});
const normal=r=>({workspace:r.id,action:'related',symbol:r.original,maxResults:2});
const denied=wire=>{assert(wire.error&&[-32601,-32602].includes(wire.error.code)&&!wire.result,JSON.stringify(wire));};
function rpc(row,args,grant=[row.exporter,row.importer],method='tools/call'){
 const params=method==='tools/call'?{name:'relai_inspect',arguments:args}:{};
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:row.id,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const focused=mode==='focused',project=path.join(t,row.id);
 if(focused)assert(grant,'Focused verifier requires an explicit grant');
 const packet=focused?JSON.stringify({method,params,workspace:row.id,grant,project}):mcpBody(1,method,params);
 const p=spawnSync(bin,focused?[]:['--stdio','--config',cfg],{cwd:project,env,input:packet+'\n',encoding:'utf8',timeout:12000,maxBuffer:1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('SYNTHETIC_NON_HEADER_BODY'));
 const wire=JSON.parse(p.stdout.trim());if(!focused)assert.equal(wire.id,1);return wire;
}
const locations=r=>({[r.exporter]:1,[r.importer]:r.importLine});
const order=(a,b)=>a.path.localeCompare(b.path,'en');
const shape=(data,r)=>({workspace:data.workspace,action:data.action,query:data.query,matchCount:data.matchCount,truncated:data.truncated,
 files:data.files.map(f=>({path:f.path,language:f.language,test:f.test,
  snippets:f.snippets.filter(s=>s.line===locations(r)[f.path])})).sort(order)});
const expected=r=>({workspace:r.id,action:'related',query:r.original,matchCount:2,truncated:false,
 files:[r.exporter,r.importer].map((file,i)=>({path:file,language:'javascript',test:file.endsWith('.test.js'),
  snippets:[{line:locations(r)[file],text:(i===0?r.exportHeader[0]:r.importHeader[r.importLine-1]).trim()}]})).sort(order)});
let client,stockCalls=0,retained=0,multilineRefused=0,multilineMatched=0,extraRefusals=0;const stockProfiles=[];
try{
 for(const d of [home,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const r of rows){
  const project=path.join(t,r.id),d=path.join(project,'src'),nl=r.nl??'\n';
  fs.mkdirSync(project,{mode:0o700});fs.mkdirSync(d,{mode:0o700});
  fs.writeFileSync(path.join(project,r.exporter),[...r.exportHeader,'  return 1; // SYNTHETIC_NON_HEADER_BODY','}',''].join(nl),{mode:0o600});
  fs.writeFileSync(path.join(project,r.importer),[...r.importHeader,'export function preview(shade) {',
      `  return ${r.local??r.original}(shade); // SYNTHETIC_NON_HEADER_BODY`,'}',''].join(nl),{mode:0o600});
 }
 fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});fs.writeFileSync(cfg,config(state),{mode:0o600});
 const tracked=[cfg,stockCfg,...rows.flatMap(r=>[path.join(t,r.id,r.exporter),path.join(t,r.id,r.importer)])],before=tracked.map(sha);
 fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
 client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState,NODE_OPTIONS:'--import='+guard},timeoutMs:30000});
 let next=1;client.initialize(next);await client.waitFor(next);
 for(const r of rows){
  client.call(++next,'relai_inspect',normal(r));const wire=await client.waitFor(next);stockCalls++;
  assert.equal(wire.result?.isError,false,JSON.stringify(wire));
  let data=wire.result.structuredContent;
  if(data?.status==='running'){
   const operationId=data.operationId;assert.equal(typeof operationId,'string');
   for(let attempt=0;attempt<50;attempt++){
    client.call(++next,'relai_work',{workspace:r.id,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
    const operation=(await client.waitFor(next)).result?.structuredContent?.backgroundOperation;
    assert(operation,'Result must be scoped to the same tagged Related fixture operation.');
    if(operation.status!=='running'){data=operation.result;break;}
   }
  }
  assert.equal(data?.ok,true,JSON.stringify(data)??'No tagged result');
  assert.deepEqual(shape(data,r),expected(r),r.id+' stock projected positions');
  stockProfiles.push({id:r.id,headerRows:shape(data,r).files,nonSelectedStockSnippetCount:data.files.flatMap(f=>f.snippets).length-2});
 }
 await client.close();client=null;
 for(const r of rows){
  const wire=rpc(r,normal(r));
  if(r.id==='otherliteral'||(mode==='control'&&['exportlines','bothlines'].includes(r.id))){denied(wire);multilineRefused++;continue;}
  if(['importlines','exportlines','bothlines'].includes(r.id)){
   assert.equal(wire.result?.isError,false,JSON.stringify(wire));
   const result=wire.result.structuredContent, projected=expected(r);
   const actualFiles=result.files.map(({path,language,test,line})=>({path,language,test,line})).sort(order);
   const stockFiles=projected.files.map(({path,language,test,snippets})=>({path,language,test,line:snippets[0].line}));
   assert.deepEqual(actualFiles,stockFiles);
   for(const key of ['workspace','action','query','matchCount','truncated'])assert.deepEqual(result[key],projected[key]);
   assert.deepEqual(result.relation,{symbol:r.original,exportedFrom:r.exporter,importedBy:r.importer,exportLine:1,importLine:r.importLine,observation:r.id==='importlines'?'lexicalJavaScriptMultilineImportLocations':'lexicalJavaScriptMultilineExportLocations'});
   assert(result.files.every(f=>!Object.hasOwn(f,'snippets')&&!Object.hasOwn(f,'source')));
   assert.equal(result.sourceReturned,false);assert.equal(result.sourceBodyReturned,false);
   assert.equal(result.semanticResolution,false);assert.equal(result.coverage,'exactGrantedSiblingPair');
   for(const text of [...r.exportHeader,...r.importHeader])if(text.trim().length>4)assert(!JSON.stringify(wire).includes(text.trim()));
   multilineMatched++;continue;
  }
  assert.equal(wire.result?.isError,false,JSON.stringify(wire));
  const data=wire.result.structuredContent;
  assert.deepEqual(shape(data,r),expected(r));
  assert.deepEqual(data.relation,{symbol:r.original,exportedFrom:r.exporter,importedBy:r.importer,exportLine:1,importLine:1,observation:'lexicalDeclarationHeaders'});
  assert(data.files.every(f=>f.snippets.length===1));
  assert.equal(data.coverage,'exactGrantedSiblingPair');
  assert([data.rankingPerformed,data.semanticResolution,data.completeRepositoryEvidence,data.sourceBodyReturned].every(x=>x===false));
  retained++;
 }
 const valid=rows[1],wrong=rows[3];
 assert.equal(valid.original,wrong.original);
 assert.equal(valid.exportHeader[0],wrong.exportHeader[0]);
 assert.deepEqual(valid.importHeader.slice(0,2),wrong.importHeader.slice(0,2));
 assert.notEqual(valid.importHeader[2],wrong.importHeader[2]);
 assert.deepEqual(stockProfiles[1].headerRows,stockProfiles[3].headerRows);
 const r=rows[5],args=normal(r);
 if(mode!=='focused'){denied(rpc(r,args,null));extraRefusals++;}
 denied(rpc(r,args,[r.exporter]));denied(rpc(r,{...args,symbol:'polished'}));
 denied(rpc(r,{...args,workspace:'another'}));denied(rpc(r,{...args,paths:[r.exporter]}));
 extraRefusals+=4;
 const fpath=path.join(t,valid.id,valid.importer), initial=fs.readFileSync(fpath);
 for(const text of [
  "import {\n  adjust, shade\n} from './zpalette.js';",
  "import {\n  adjust as localAdjust\n} from '../zpalette.js';",
  "import {\n  adjust as localAdjust\n} from './zpalette.js'",
  "import {\n  adjust as localAdjust\n} from './zpalette.js'; run();",
  "import {\n  adjust as localAdjust\n"+' '.repeat(512)+"} from './zpalette.js';",
  "import {\n\n  adjust as localAdjust\n} from './zpalette.js';"
 ]){fs.writeFileSync(fpath,text+'\n');denied(rpc(valid,normal(valid)));extraRefusals++;}
 fs.writeFileSync(fpath,initial);
 const ext=rows[0], ep=path.join(t,ext.id,ext.exporter), saved=fs.readFileSync(ep);
 for(const text of [
  "export function calibrate(\n  shade = 1\n) {",
  "export function calibrate(\n  shade,\n  shade\n) {",
  "export function calibrate(\n  shade\n) { run();",
  "export function calibrate(\n  "+' '.repeat(512)+"shade\n) {"
 ]){fs.writeFileSync(ep,text+'\n');denied(rpc(ext,normal(ext)));extraRefusals++;}
 fs.writeFileSync(ep,saved);
 for(const grant of [[valid.exporter],[valid.exporter,valid.importer,'src/private.js']]){
  denied(rpc(valid,normal(valid),grant));extraRefusals++;
 }
 if(mode!=='focused'){denied(rpc(valid,normal(valid),null));extraRefusals++;}
 const listing=rpc(r,null,[r.exporter,r.importer],'tools/list').result.tools.find(x=>x.name==='relai_inspect');
 assert(listing.inputSchema.properties.action.enum.includes('related'));assert(listing.description.includes('synchronous or async'));
 assert.deepEqual(tracked.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({commit,binarySha256:binHash,stockCalls,retainedExactPositives:retained,multilineRefused,multilineMatched,additionalRefusals:extraRefusals,
  identicalHeaderPrefixesDifferentLiteralTarget:true,stockIsLexicalNotEdgeProof:true,stockProfiles,
  fixtureAndBinaryUnchanged:true,mode}));
}finally{await client?.close();fs.rmSync(t,{recursive:true,force:true});}

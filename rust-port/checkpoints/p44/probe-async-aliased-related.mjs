// Related-first-line comparison only; real tagged MCP and synthetic sibling files.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode,...other]=process.argv.slice(2);
assert.equal(other.length,0);assert(['control','candidate','focused'].includes(mode));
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
const t=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p44-related-'));
const home=path.join(t,'home'),stockState=path.join(t,'stock'),state=path.join(t,'rust');
const clean={...gitEnv,HOME:home,TMPDIR:t,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const rows=[
 {id:'one',asynchronous:true,original:'pigment',local:'localPigment',exporter:'src/palette.js',importer:'src/renderer.test.js',args:'shade'},
 {id:'two',asynchronous:true,original:'adjust',local:'reframe',exporter:'src/zpalette.js',importer:'src/drawing.js',quote:'"',args:''},
 {id:'three',asynchronous:true,original:'restore',local:'paint',space:'\t',exporter:'src/palette.js',importer:'src/drawing.js',args:'shade, amount',indent:'  '},
 {id:'four',asynchronous:true,original:'calibrate',local:'apply',exporter:'src/palette.js',importer:'src/renderer.test.js',args:'shade, a, b, c',ending:'\r\n'},
 {id:'asyncplain',asynchronous:true,original:'smooth',local:null,exporter:'src/palette.js',importer:'src/drawing.js',args:'shade'},
 {id:'plain',asynchronous:false,original:'stroke',local:null,exporter:'src/palette.js',importer:'src/drawing.js',args:'shade'},
 {id:'alias',asynchronous:false,original:'polish',local:'localPolish',exporter:'src/zpalette.js',importer:'src/drawing.js',args:'shade'}
];
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(r=>[r.id,{path:path.join(t,r.id),commands:{},testCommands:{}}]))});
const stockCfg=path.join(t,'stock.json'),cfg=path.join(t,'config.json');
const normal=r=>({workspace:r.id,action:'related',symbol:r.original,maxResults:2});
const headers=r=>{
 const q=r.quote??"'",s=r.space??' ',indent=r.indent??'';
 const spec=r.local===null?r.original:`${r.original}${s}as${s}${r.local}`;
 return [`${indent}export ${r.asynchronous?'async ':''}function ${r.original}(${r.args}) {`, `${indent}import { ${spec} } from ${q}./${path.basename(r.exporter)}${q};`];
};
const denied=wire=>{assert(wire.error&&[-32601,-32602].includes(wire.error.code)&&!wire.result,JSON.stringify(wire));};
function rpc(row,args,grant=[row.exporter,row.importer],method='tools/call',connector=false){
 const params=method==='tools/call'?{name:'relai_inspect',arguments:args}:{};
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:row.id,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const focused=mode==='focused';
 const input=focused?JSON.stringify({method,params,workspace:row.id,grant,project:path.join(t,row.id),connector}):mcpBody(1,method,params);
 const p=spawnSync(bin,focused?[]:['--stdio','--config',cfg],{cwd:path.join(t,row.id),env,input:input+'\n',encoding:'utf8',timeout:12000,maxBuffer:1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('SYNTHETIC_NON_HEADER_BODY'));
 return JSON.parse(p.stdout.trim());
}
const shape=r=>({workspace:r.workspace,action:r.action,query:r.query,matchCount:r.matchCount,truncated:r.truncated,
 files:r.files.map(x=>({path:x.path,language:x.language,test:x.test,snippets:x.snippets.filter(y=>y.line===1)})).sort((a,b)=>a.path.localeCompare(b.path,'en'))});
const expected=row=>({workspace:row.id,action:'related',query:row.original,matchCount:2,truncated:false,
 files:[row.exporter,row.importer].map((p,i)=>({path:p,language:'javascript',test:p.endsWith('.test.js'),snippets:[{line:1,text:headers(row)[i].trim()}]})).sort((a,b)=>a.path.localeCompare(b.path,'en'))});
let client,stockCalls=0,asyncAliasMatches=0,negative=0,previousAsyncAliasRefusals=0;const stockProfiles=[];
try{
 for(const d of [home,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const r of rows){
   const project=path.join(t,r.id),d=path.join(project,'src');
   fs.mkdirSync(project,{mode:0o700});fs.mkdirSync(d,{mode:0o700});
   const [e,i]=headers(r),nl=r.ending??'\n';
   fs.writeFileSync(path.join(project,r.exporter),[e,'  return 1; // SYNTHETIC_NON_HEADER_BODY','}', ''].join(nl));
   fs.writeFileSync(path.join(project,r.importer),[i,'export function paintshade(shade) {',`  return ${r.local??r.original}(shade); // SYNTHETIC_NON_HEADER_BODY`,'}',''].join(nl));
 }
 fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});fs.writeFileSync(cfg,config(state),{mode:0o600});
 const files=[cfg,stockCfg,...rows.flatMap(r=>[path.join(t,r.id,r.exporter),path.join(t,r.id,r.importer)])], before=files.map(sha);
 client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:30000});
 let next=1;client.initialize(next);await client.waitFor(next);
 for(const row of rows){
   client.call(++next,'relai_inspect',normal(row));
   const wire=await client.waitFor(next);stockCalls++;
   assert.equal(wire.result?.isError,false,JSON.stringify(wire));
   let data=wire.result.structuredContent;
   if(data?.status==='running'){
    const operationId=data.operationId;assert.equal(typeof operationId,'string');
    for(let attempt=0;attempt<50;attempt++){
     client.call(++next,'relai_work',{workspace:row.id,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
     const operation=(await client.waitFor(next)).result?.structuredContent?.backgroundOperation;
     assert(operation,'Read-only operation result must refer to the stock Related task.');
     if(operation.status!=='running'){data=operation.result;break;}
    }
   }
   assert.equal(data?.ok,true,JSON.stringify(data)??'No tagged result');
   assert.deepEqual(shape(data),expected(row),row.id+' stock projection');
   stockProfiles.push({id:row.id,strategy:data.strategy,firstLinePaths:shape(data).files.map(f=>f.path),extraSnippetCount:data.files.flatMap(f=>f.snippets).filter(s=>s.line!==1).length});
 }
 await client.close();client=null;
 for(const row of rows){
   const wire=rpc(row,normal(row));
   if(row.asynchronous&&row.local!==null&&mode==='control'){denied(wire);previousAsyncAliasRefusals++;continue;}
   assert.equal(wire.result?.isError,false,JSON.stringify(wire));
   const data=wire.result.structuredContent;
   assert.deepEqual(shape(data),expected(row),row.id+' Rust projection');
   assert.deepEqual(data.relation,{symbol:row.original,exportedFrom:row.exporter,importedBy:row.importer,exportLine:1,importLine:1,observation:'lexicalDeclarationHeaders'});
   assert.equal(data.coverage,'exactGrantedSiblingPair');
   assert(data.files.every(f=>f.snippets.length===1));
   assert([data.rankingPerformed,data.semanticResolution,data.completeRepositoryEvidence,data.sourceBodyReturned].every(x=>x===false));
   if(row.asynchronous&&row.local!==null)asyncAliasMatches++;
 }
 const row=rows[0],file=path.join(t,row.id,row.importer),saved=fs.readFileSync(file);
 const exportFile=path.join(t,row.id,row.exporter),savedExport=fs.readFileSync(exportFile);
 for(const h of [
   "import { other as pigment } from './palette.js';",
   "import { pigment as named, alternate as another } from './palette.js';",
   "import { pigment as localPigment, other } from './palette.js';",
   "import { pigment as localPigment, } from './palette.js';",
   "import * as localPigment from './palette.js';",
   "import { pigment as localPigment } from './another.js';",
   "import { pigment as localPigment } from './palette';",
   "import { pigment as return } from './palette.js';",
   "import { pigment /* no */ as localPigment } from './palette.js';",
   "import { pigment as localPigment as extra } from './palette.js';",
   "// first line\nimport { pigment as localPigment } from './palette.js';"
 ]){fs.writeFileSync(file,h);denied(rpc(row,normal(row)));negative++;}
 fs.writeFileSync(file,saved);
 for(const h of [
   'export default async function pigment(shade) {',
   'export async function* pigment(shade) {',
   'export async function pigment(shade=0) {',
   'export async function pigment(shade, shade) {',
   'export async function pigment(shade) { return 1; }',
   'export async\nfunction pigment(shade) {',
   'export async function pigment({shade}) {',
   'export async function pigment(await) {'
 ]){fs.writeFileSync(exportFile,h);denied(rpc(row,normal(row)));negative++;}
 fs.writeFileSync(exportFile,savedExport);
 for(const args of [{...normal(row),symbol:'localpigment'},{...normal(row),symbol:'different'},
  {...normal(row),query:row.original},{...normal(row),workspace:'other'},{...normal(row),maxResults:1}]){denied(rpc(row,args));negative++;}
 denied(rpc(row,normal(row),[row.exporter]));negative++;
 if(mode==='focused')denied(rpc(row,normal(row),[row.exporter,row.importer],'tools/call',true));else denied(rpc(row,normal(row),null));negative++;
 assert.deepEqual(files.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,commit,binarySha256:binHash,stockCalls,asyncAliasMatches,previousAsyncAliasRefusals,keptPriorShapes:3,refusals:negative,stockProfiles,
  fixtureAndBinaryUnchanged:true,scope:'exact first-line text and path/language/test locations for one named async JS export and a first-line single as import of its original name; no ranking, broader index, execution, or semantic parity'}));
}finally{await client?.close();fs.rmSync(t,{recursive:true,force:true});}

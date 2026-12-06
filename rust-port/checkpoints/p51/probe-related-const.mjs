// Actual ordinary tagged Related on synthetic scalar exports; evidence does not log initializer values.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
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
 'src/repository/intelligence/queryService.js','src/repository/intelligence/service.js','src/repository/intelligence/treeSitter.js',
 'test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['-C',tag,'show',commit+':'+rel]);assert.equal(ref.status,0,rel);assert.equal(sha(path.join(prepared,rel)),hash(ref.stdout),rel);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const t=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p51-const-related-'));
const home=path.join(t,'home'),stockState=path.join(t,'stock'),state=path.join(t,'rust');
const clean={...gitEnv,HOME:home,TMPDIR:t,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const sameExport=['export function adjust(shade) {'];
const sameImport=['import {','  adjust as localAdjust',"} from './zpalette.js';"];
const hidden='SYNTHETIC_INITIALIZER_WITHHELD';
const bodyMark='SYNTHETIC_NON_HEADER_BODY';
const rows=[
 {id:'number',symbol:'pigment',initial:'17',exporter:'src/palette.js',importer:'src/renderer.test.js'},
 {id:'boolean',symbol:'adjust',initial:'true',exporter:'src/zpalette.js',importer:'src/drawing.js',quote:'"'},
 {id:'nullval',symbol:'restore',initial:'null',exporter:'src/palette.js',importer:'src/drawing.js',nl:'\r\n'},
 {id:'string',symbol:'calibrate',initial:`'${hidden}'`,exporter:'src/palette.js',importer:'src/renderer.test.js'},
 {id:'plain',symbol:'stroke',exporter:'src/palette.js',importer:'src/drawing.js'},
 {id:'asyncalias',symbol:'smooth',local:'polished',exporter:'src/zpalette.js',importer:'src/renderer.test.js',nl:'\r\n',asynchronous:true}
];
const cfg=path.join(t,'rust.json'),stockCfg=path.join(t,'stock.json');
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(r=>[r.id,{path:path.join(t,r.id),commands:{},testCommands:{}}]))});
const normal=r=>({workspace:r.id,action:'related',symbol:r.symbol,maxResults:2});
function declarations(r){
 const decl=r.initial!==undefined?`export const ${r.symbol} = ${r.initial};`:`export ${r.asynchronous?'async ':''}function ${r.symbol}(shade) {`;
 const q=r.quote??"'", name=r.local?`${r.symbol} as ${r.local}`:r.symbol;
 return [decl,`import { ${name} } from ${q}./${path.basename(r.exporter)}${q};`];
}
const denied=wire=>{assert(wire.error&&[-32601,-32602].includes(wire.error.code)&&!wire.result,JSON.stringify(wire));};
function rpc(row,args,grant=[row.exporter,row.importer],method='tools/call'){
 const params=method==='tools/call'?{name:'relai_inspect',arguments:args}:{};
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:row.id,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const p=spawnSync(bin,['--stdio','--config',cfg],{cwd:path.join(t,row.id),env,input:mcpBody(1,method,params)+'\n',encoding:'utf8',timeout:12000,maxBuffer:1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes(bodyMark));assert(!p.stdout.includes(hidden));
 const wire=JSON.parse(p.stdout.trim());assert.equal(wire.id,1);return wire;
}
const lex=(a,b)=>a.path.localeCompare(b.path,'en');
function meta(data){
 return {workspace:data.workspace,action:data.action,query:data.query,matchCount:data.matchCount,truncated:data.truncated,
  files:data.files.map(f=>({path:f.path,language:f.language,test:f.test,hasLineOne:f.snippets.some(s=>s.line===1)})).sort(lex)};
}
const expected=r=>({workspace:r.id,action:'related',query:r.symbol,matchCount:2,truncated:false,
 files:[r.exporter,r.importer].map(file=>({path:file,language:'javascript',test:file.endsWith('.test.js'),hasLineOne:true})).sort(lex)});
let client,stockCalls=0,retained=0,constRefusals=0;const profiles=[];
try{
 for(const d of [home,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const r of rows){
  const project=path.join(t,r.id),d=path.join(project,'src'),nl=r.nl??'\n';
  fs.mkdirSync(project,{mode:0o700});fs.mkdirSync(d,{mode:0o700});
  const [e,i]=declarations(r),constant=r.initial!==undefined;
  fs.writeFileSync(path.join(project,r.exporter),(constant?[e,`// ${bodyMark}`,'']:[e,`  return shade; // ${bodyMark}`,'}','']).join(nl),{mode:0o600});
  const value=constant?r.symbol:`${r.local??r.symbol}(shade)`;
  fs.writeFileSync(path.join(project,r.importer),[i,'export function preview(shade) {',
      `  return ${value}; // ${bodyMark}`,'}',''].join(nl),{mode:0o600});
 }
 fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});fs.writeFileSync(cfg,config(state),{mode:0o600});
 const included=[cfg,stockCfg,...rows.flatMap(r=>[path.join(t,r.id,r.exporter),path.join(t,r.id,r.importer)])],before=included.map(sha);
 client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:30000});
 let next=1;client.initialize(next);await client.waitFor(next);
 for(const r of rows){
  client.call(++next,'relai_inspect',normal(r));const wire=await client.waitFor(next);stockCalls++;
  assert.equal(wire.result?.isError,false,'tagged ordinary reply '+r.id);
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
  assert.equal(data?.ok,true,'tagged ordinary result '+r.id);assert.deepEqual(meta(data),expected(r));
  const e=data.files.find(f=>f.path===r.exporter),i=data.files.find(f=>f.path===r.importer), originals=declarations(r);
  assert(e.snippets.some(s=>s.line===1&&s.text===originals[0]),'exact stock declaration preview '+r.id);
  assert(i.snippets.some(s=>s.line===1&&s.text===originals[1]),'exact stock import preview '+r.id);
  if(r.id==='string')assert(e.snippets.some(s=>s.text.includes(hidden)),'tagged string preview includes the initializer marker');
  profiles.push({id:r.id,metadata:meta(data),stockIncludesWholeInitializer:r.initial!==undefined,
   stockNonHeaderSnippets:data.files.flatMap(f=>f.snippets).filter(s=>s.line>1).length});
 }
 await client.close();client=null;
 for(const r of rows){
  const wire=rpc(r,normal(r));
  if(r.initial!==undefined){denied(wire);constRefusals++;continue;}
  assert.equal(wire.result?.isError,false);const data=wire.result.structuredContent;
  assert.deepEqual(meta(data),expected(r));
  assert.deepEqual(data.relation,{symbol:r.symbol,exportedFrom:r.exporter,importedBy:r.importer,exportLine:1,importLine:1,observation:'lexicalDeclarationHeaders'});
  for(const [i,file] of data.files.entries())assert.deepEqual(file.snippets,[{line:1,text:declarations(r)[i]}]);
  assert.equal(data.coverage,'exactGrantedSiblingPair');assert.equal(data.sourceBodyReturned,false);retained++;
 }
 const r=rows[5],args=normal(r);
 denied(rpc(r,args,null));denied(rpc(r,args,[r.exporter]));denied(rpc(r,{...args,symbol:'polished'}));
 denied(rpc(r,{...args,workspace:'another'}));denied(rpc(r,{...args,paths:[r.exporter]}));
 const listing=rpc(r,null,[r.exporter,r.importer],'tools/list').result.tools.find(x=>x.name==='relai_inspect');
 assert(listing.inputSchema.properties.action.enum.includes('related'));assert(listing.description.includes('synchronous or async'));
 assert.deepEqual(included.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({commit,binarySha256:binHash,stockCalls,stockConstMetadataPositives:profiles.filter(p=>p.stockIncludesWholeInitializer).length,
  retainedExactFunctionPositives:retained,constRefusals,additionalRefusals:5,fixtureAndBinaryUnchanged:true,profiles,
  initializerValuesInThisReceipt:false,productPatch:false}));
}finally{await client?.close();fs.rmSync(t,{recursive:true,force:true});}

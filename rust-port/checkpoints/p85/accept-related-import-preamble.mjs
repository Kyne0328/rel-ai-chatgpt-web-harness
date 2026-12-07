// Ordinary stock and Rust MCP comparison for inert exact sibling modules.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
const [tag, stock, service, pin, mode='candidate'] = process.argv.slice(2);
assert([tag,stock,service].every(path.isAbsolute));
assert(['control','focused','candidate'].includes(mode));
const hash = x => createHash('sha256').update(x).digest('hex');
const sha = p => hash(fs.readFileSync(p));
const tagPin = 'd3fe775b8f61d858c6e205fba970bc4a21f43376';
const gitEnv = { PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0' };
const git = args => spawnSync('/usr/bin/git',args,{env:gitEnv,maxBuffer:4*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(service),pin);
assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),tagPin);
for (const p of ['bin/rel-ai-mcp.js','package-lock.json','src/tools/actionRegistry.js','src/repository/intelligence/queryService.js',
 'src/repository/intelligence/service.js','src/repository/intelligence/treeSitter.js','src/repository/intelligence/resolvers/javascript.js',
 'test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']) {
 const blob=git(['-C',tag,'show',tagPin+':'+p]);assert.equal(blob.status,0,p);
 assert.equal(sha(path.join(stock,p)),hash(blob.stdout),p);
}
const {mcpBody}=await import(pathToFileURL(path.join(stock,'test/helpers/http-mcp.mjs')));
const {startMcpClient}=await import(pathToFileURL(path.join(stock,'test/helpers/mcp-client.mjs')));
const dir=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p85-related-import-preamble-'));
const [home, stockState, currentState]=['home','stock','candidate'].map(p=>path.join(dir,p));
const env={...gitEnv,HOME:home,TMPDIR:dir,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clean=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const guard=path.join(dir,'deny-process-and-network.mjs');
const signatureMarker='paramhidden';
const declarationsMarker='SYNTHETIC_BODY_SHOULD_NEVER_APPEAR_IN_IMPACT';
const rows=[
 {alias:'jsafterlib',symbol:'format',seed:'src/palette.js',file:'src/drawing.js',header:"import { format } from './palette.js';",skips:["import namehidden from './modulehidden.js';"]},
 {alias:'jsaftersetup',symbol:'pigment',seed:'src/palette.js',file:'src/drawing.test.js',header:'import { pigment } from "./palette.js";',skips:["import './modulehidden.js';",'',"import { brandhidden } from './helpershidden.js';"],async:true,isTest:true,nl:'\r\n'},
 {alias:'tslatecamel',symbol:'renderSwatch',seed:'src/item.ts',file:'src/x.spec.ts',header:"import { renderSwatch } from './item.ts';",skips:["import idhidden from './modulehidden.ts';","import { markerhidden } from './helpershidden.ts';"],ts:true,isTest:true},
 {alias:'tsaftersiblings',symbol:'paint',seed:'src/item.ts',file:'src/x.ts',header:"import { paint } from './item.ts';",skips:["import './modulehidden.ts';","","import aHidden from './helpershidden.ts';","import { marquehidden } from './easelhidden.ts';"],ts:true},
 {alias:'jssingle',symbol:'pigment',seed:'src/palette.js',file:'src/renderer.js',header:"import { pigment as local } from './palette.js';",local:'local',control:true},
 {alias:'jsdefault',symbol:'makeSwatch',seed:'src/palette.js',file:'src/view.js',header:'import makeSwatch from "./palette.js";',def:true},
 {alias:'tssingle',symbol:'paint',seed:'src/item.ts',file:'src/x.ts',header:"import { paint } from './item.ts';",ts:true},
];
const stockConfig=path.join(dir,'stock.json'), config=path.join(dir,'candidate.json');
const cfg=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(row=>[row.alias,{path:path.join(dir,row.alias),commands:{},testCommands:{}}]))});
const req=row=>({workspace:row.alias,action:'related',symbol:row.symbol??'pigment',maxResults:2});
const grant=row=>[row.seed,row.file];
const lineOrder=(a,b)=>a.path.localeCompare(b.path,'en');
const location=(row,file)=>file===row.file?1+(row.skips?.length??0):1;
function project(r,row) {
 return {ok:r.ok,workspace:r.workspace,action:r.action,query:r.query,matchCount:r.matchCount,truncated:r.truncated,
  files:r.files.map(f=>({path:f.path,language:f.language,test:f.test,lineMatch:f.line===location(row,f.path)||f.snippets?.some(s=>s.line===location(row,f.path))})).sort(lineOrder)};
}
const decline=r=>assert.ok(r.error&&[-32601,-32602].includes(r.error.code)&&!r.result,JSON.stringify(r));
function rpc(row,args,paths=grant(row),method='tools/call',connector=false) {
 const state={...env,REL_AI_MCP_STATE_DIR:currentState};
 if(paths)Object.assign(state,{REL_AI_MCP_READ_WORKSPACE:row.alias,REL_AI_MCP_READ_PATHS:JSON.stringify(paths)});
 const params=method==='tools/call'?{name:'relai_inspect',arguments:args}:{};
 const focused=mode==='focused', project=path.join(dir,row.alias);
 const packet=focused?JSON.stringify({method,params,workspace:row.alias,grant:paths,project,connector}):mcpBody(1,method,params);
 const p=spawnSync(service,focused?[]:['--stdio','--config',config],{env:state,cwd:project,input:packet+'\n',encoding:'utf8',timeout:12000});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes(declarationsMarker));
 if(!row.control) assert(!p.stdout.includes(signatureMarker)&&!p.stdout.includes(row.header));
 return JSON.parse(p.stdout.trim());
}
let rawStockCalls=0, previousRefusals=0, matched=0, retained=0, refusals=0;
const tracked=[config,stockConfig]; const stockResults=[];
let client;
try {
 for(const folder of [home,stockState,currentState])fs.mkdirSync(folder,{mode:0o700});
 for(const row of rows) {
  const dirRow=path.join(dir,row.alias), src=path.join(dirRow,'src');
  fs.mkdirSync(src,{recursive:true,mode:0o700});const nl=row.nl??'\n';
  const param=row.control?'amount':signatureMarker;
  const decl=`export ${row.def?'default ':''}${row.async?'async ':''}function ${row.symbol}(${param}${row.ts?': number':''})${row.ts?': number':''} {`;
  fs.writeFileSync(path.join(dirRow,row.seed),[decl,`  return ${param}; // ${declarationsMarker}`,'}',...['amber','tan','teal'].map(n=>`export const ${n} = 1;`),''].join(nl),{mode:0o600});
  fs.writeFileSync(path.join(dirRow,row.file),[...(row.skips??[]),...row.header.split('\n'),`export const preview = ${row.local??row.symbol}(2); // ${declarationsMarker}`,''].join(nl),{mode:0o600});

  tracked.push(path.join(dirRow,row.seed),path.join(dirRow,row.file));
 }
 fs.writeFileSync(stockConfig,cfg(stockState),{mode:0o600});fs.writeFileSync(config,cfg(currentState),{mode:0o600});
 fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
 const before=tracked.map(sha);
 client=startMcpClient({root:stock,configPath:stockConfig,env:{...clean,...env,REL_AI_MCP_STATE_DIR:stockState,NODE_OPTIONS:'--import='+guard},timeoutMs:30000});
 let id=1;client.initialize(id);await client.waitFor(id);
 for(const row of rows) {
  client.call(++id,'relai_inspect',req(row)); const wire=await client.waitFor(id);rawStockCalls++;
  assert.equal(wire.result?.isError,false,JSON.stringify(wire));
  let r=wire.result.structuredContent;
  if(r?.status==='running') {
   for(let tries=0,operationId=r.operationId;tries<50;tries++) {
    client.call(++id,'relai_work',{workspace:row.alias,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
    const operation=(await client.waitFor(id)).result?.structuredContent?.backgroundOperation;
    assert(operation);
    if(operation.status!=='running'){r=operation.result;break;}
   }
  }
  const result=project(r,row);
  assert.deepEqual(result,{ok:true,workspace:row.alias,action:'related',query:row.symbol??'pigment',matchCount:2,truncated:false,
   files:[{path:row.seed,language:row.ts?'typescript':'javascript',test:false,lineMatch:true},
    {path:row.file,language:row.ts?'typescript':'javascript',test:!!row.isTest,lineMatch:true}].sort(lineOrder)});
  stockResults.push(result);
 }
 await client.close();client=null;
 for (const [i,row] of rows.entries()) {
  const wire=rpc(row,req(row));
  const inspect=rpc(row,null,grant(row),'tools/list').result.tools.find(row=>row.name==='relai_inspect');
  if(mode==='control'&&row.skips) {
    decline(wire);assert(inspect?.inputSchema?.properties?.action?.enum?.includes('related'));previousRefusals++;
  } else {
    assert.equal(wire.result?.isError,false,JSON.stringify(wire));
    const r=wire.result.structuredContent;assert.deepEqual(project(r,row),stockResults[i]);
    assert.equal(r.coverage,'exactGrantedSiblingPair');assert.equal(r.sourceBodyReturned,false);
    assert.equal(r.semanticResolution,false);assert.equal(r.completeRepositoryEvidence,false);
    assert(inspect.inputSchema.properties.action.enum.includes('impact'));
    assert(inspect.inputSchema.properties.action.enum.includes('related'));
    if(row.control){
      assert.equal(r.relation.observation,'lexicalDeclarationHeaders');retained++;
    }else {
      assert.deepEqual(r.relation,{symbol:row.symbol??'pigment',exportedFrom:row.seed,importedBy:row.file,
        exportLine:1,importLine:location(row,row.file),
        observation:row.ts?'lexicalTypeScriptLocations':row.def?'lexicalJavaScriptDefaultFunctionLocations':'lexicalJavaScriptImportPreludeLocations'});
      assert.equal(r.sourceReturned,false);
      assert.equal(r.strategy,row.ts?'explicit-typescript-named-export-import-locations':
        row.def?'explicit-javascript-default-function-locations':'explicit-javascript-named-import-prelude-locations');
      assert.deepEqual(r.files.map(f=>[f.path,f.line]),[[row.seed,1],[row.file,location(row,row.file)]]);
      assert(r.files.every(f=>!Object.hasOwn(f,'source')&&!Object.hasOwn(f,'signature')&&!Object.hasOwn(f,'snippets')));
      if(row.skips) {
        assert(inspect.description.includes('contiguous bounded static import prelude'));
        assert(!/hidden/i.test(JSON.stringify(wire)));
        matched++;
      } else retained++;
    }
  }
 }
 const row=rows[0], sourcePath=path.join(dir,row.alias,row.file), seedPath=path.join(dir,row.alias,row.seed);
 const copied=fs.readFileSync(sourcePath), original=fs.readFileSync(seedPath);
 for (const h of [
   "let hidden = 1;\n"+row.header, "/* hidden\n"+row.header+"\n*/",
   'const f = `\n'+row.header+'\n`;', "'use client';\n"+row.header,
   "export { tan } from './modulehidden.js';\n"+row.header,
   "import format from './modulehidden.js';\n"+row.header,
   "import id from './modulehidden.js';\nimport { id } from './helpershidden.js';\n"+row.header,
   "import id, { other } from './modulehidden.js';\n"+row.header,
   "import { a, b } from './modulehidden.js';\n"+row.header,
   "import { x as y } from './modulehidden.js';\n"+row.header,
   "import * as lib from './modulehidden.js';\n"+row.header,
   "import id from '../modulehidden.js';\n"+row.header,
   "import id from './modulehidden.js' with {};\n"+row.header,
   "import id from './modulehidden.js'; extra();\n"+row.header,
   "import id from './modulehidden.js';\nimport { format as local } from './palette.js';",
   "import id from './modulehidden.js';\nimport { format } from '../palette.js';",
   "import id from './modulehidden.js';\n\n\n\n\n"+row.header,
   "import id from './modulehidden.js';\n"+" ".repeat(513)+row.header,
 ]) {fs.writeFileSync(sourcePath,h+'\n');decline(rpc(row,req(row)));refusals++;}
 fs.writeFileSync(sourcePath,copied);
 for (const h of [
   "function format(input) {", "export function Format(input) {", "export function formatted(input) {",
   "export function format(input, input) {", "export function format(input) { return input; }",
   "export { format } from './other.js';", "export default function format(input) {", "export class format {",
   "export const format = 3;"," ".repeat(513)+"export function format(input) {",
   "export function format(input) {\n//"+'x'.repeat(16*1024),
 ]) {fs.writeFileSync(seedPath,h+'\n');decline(rpc(row,req(row)));refusals++;}
 fs.writeFileSync(seedPath,original);
 for(const value of [{...req(row),maxDepth:2},{...req(row),paths:[row.file]},{...req(row),paths:[row.seed,row.file]},
  {...req(row),symbol:'formatted'},{...req(row),symbol:'Format'},{...req(row),symbol:'local'},{...req(row),symbol:'for_mat'},
  {...req(row),maxResults:1},{...req(row),workspace:'foreign'}]) {decline(rpc(row,value));refusals++;}
 for(const set of [[row.seed],[row.seed,row.file,'src/ungranted.js'],['src/palette.d.ts',row.file],['src/palette.ts',row.file],
  ['src/palette.jsx',row.file],['other/palette.js',row.file]]) {decline(rpc(row,req(row),set));refusals++;}
 if(mode==='focused'){decline(rpc(row,req(row),grant(row),'tools/call',true));refusals++;}
 if(mode!=='focused'){decline(rpc(row,req(row),null));refusals++;}
 assert.deepEqual(tracked.map(sha),before);assert.equal(sha(service),pin);
 console.log(JSON.stringify({mode,stockTag:tagPin,serviceSha256:pin,rawStockCalls,previousRefusals,matched,retained,refusals,
 scope:'existing same-directory plain JS/TS pair; exact first-line named function and exact literal named import after bounded ordinary static prelude; locations only and no prelude file reads or resolution'}));
} finally {await client?.close();fs.rmSync(dir,{recursive:true,force:true});}

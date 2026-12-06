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
const dir=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p66-typescript-default-and-namespace-import-'));
const [home, stockState, currentState]=['home','stock','candidate'].map(p=>path.join(dir,p));
const env={...gitEnv,HOME:home,TMPDIR:dir,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clean=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const guard=path.join(dir,'deny-process-and-network.mjs');
const declarationsMarker='SYNTHETIC_BODY_SHOULD_NEVER_APPEAR_IN_IMPACT';
const rows=[
 {alias:'typescriptdefault',seed:'src/palette.ts',file:'src/drawing.ts',header:"import pigment, * as colors from './palette.ts';",mode:'mixedns',onlyHeader:true,legacyDefault:true},
 {alias:'mixedaliascrlf',seed:'src/palette.ts',file:'src/renderer.test.ts',header:'  import\tpalette , *\tas shadowAlias from "./palette.ts" ;',mode:'mixedns',isTest:true,nl:'\r\n'},
 {alias:'mixedaliasspec',seed:'src/palette.ts',file:'src/palette-view.spec.ts',header:"import Color, * as Colors from './palette.ts';",mode:'mixedns',isTest:true},
 {alias:'typescriptdefaultretained',seed:'src/palette.ts',file:'src/drawing.ts',header:"import hue from './palette.ts';",local:'hue',mode:'default',retained:true},
 {alias:'groupimportretained',seed:'src/palette.ts',file:'src/importer.ts',header:"import { pigment, shade } from './palette.ts';",mode:'group',retained:true},
 {alias:'groupexportretained',seed:'src/palette.ts',file:'src/barrel.ts',header:"export { pigment as hue, shade } from './palette.ts';",mode:'groupexport',retained:true},
 {alias:'mixednamedretained',seed:'src/palette.ts',file:'src/importer.ts',header:"import pigment, { color } from './palette.ts';",mode:'mixed',onlyHeader:true,legacyDefault:true,retained:true},
 {alias:'javascriptretained',seed:'src/palette.js',file:'src/renderer.test.js',header:"import { pigment as local } from './palette.js';",local:'local',isTest:true,retained:true,control:true}
];
const stockConfig=path.join(dir,'stock.json'), config=path.join(dir,'candidate.json');
const cfg=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(row=>[row.alias,{path:path.join(dir,row.alias),commands:{},testCommands:{}}]))});
const req=row=>({workspace:row.alias,action:'impact',paths:[row.seed],maxDepth:1,maxResults:2});
const grant=row=>[row.seed,row.file];
const plainImpact=r=>({...Object.fromEntries(['ok','workspace','action','seeds','maxDepth','impactedPaths','impactedPathCount','affectedTests','truncated'].map(k=>[k,r[k]])),
 importEdges:Array.from(new Map(r.importEdges.map(x=>[JSON.stringify(x),x])).values())});
const decline=r=>assert.ok(r.error&&[-32601,-32602].includes(r.error.code)&&!r.result,JSON.stringify(r));
function rpc(row,args,paths=grant(row),method='tools/call',connector=false) {
 const state={...env,REL_AI_MCP_STATE_DIR:currentState};
 if(paths)Object.assign(state,{REL_AI_MCP_READ_WORKSPACE:row.alias,REL_AI_MCP_READ_PATHS:JSON.stringify(paths)});
 const params=method==='tools/call'?{name:'relai_inspect',arguments:args}:{};
 const focused=mode==='focused', project=path.join(dir,row.alias);
 const packet=focused?JSON.stringify({method,params,workspace:row.alias,grant:paths,project,connector}):mcpBody(1,method,params);
 const p=spawnSync(service,focused?[]:['--stdio','--config',config],{env:state,cwd:project,input:packet+'\n',encoding:'utf8',timeout:12000});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes(declarationsMarker));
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
  const type=row.control?'':': number';
  fs.writeFileSync(path.join(dirRow,row.seed),[...(['group','groupexport'].includes(row.mode)?[
   "throw new Error('SYNTHETIC_BODY_SHOULD_NEVER_APPEAR_IN_IMPACT');"
  ]:[]),...(['group','groupexport','mixed','mixedns'].includes(row.mode)&&!row.legacyDefault?[
   'export const shade: number = 2;', 'export const tint: number = 3;', 'export const level: number = 4;',
   ...(['mixed','mixedns'].includes(row.mode)?['export default function brush(): void {}']:[])
  ]:[]),`export ${row.mode==='default'||row.legacyDefault?'default ':''}function pigment(amount${type})${type} {`,`  return amount; // ${declarationsMarker}`,'}',''].join(nl),{mode:0o600});
  fs.writeFileSync(path.join(dirRow,row.file),(row.onlyHeader?[row.header,'']:[row.header,`export const swatch${type} = ${row.local?row.local+'(2)':'2'}; // ${declarationsMarker}`,'']).join(nl),{mode:0o600});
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
  assert(!JSON.stringify(r).includes(declarationsMarker));
  const result=plainImpact(r);assert.equal(result.ok,true,JSON.stringify(r));
  assert.deepEqual(result,{ok:true,workspace:row.alias,action:'impact',seeds:[row.seed],maxDepth:1,impactedPaths:[
   {path:row.seed,depth:0,reason:'seed'},{path:row.file,depth:1,reason:`imports:${row.seed}`}],
   impactedPathCount:2,affectedTests:row.isTest?[row.file]:[],truncated:false,importEdges:[{from:row.file,to:row.seed}]});
  stockResults.push(result);
 }
 await client.close();client=null;
 for (const [i,row] of rows.entries()) {
  const wire=rpc(row,req(row));
  const inspect=rpc(row,null,grant(row),'tools/list').result.tools.find(row=>row.name==='relai_inspect');
  if(mode==='control'&&!row.retained) {
    decline(wire);assert(inspect?.inputSchema?.properties?.action?.enum?.includes('impact'));previousRefusals++;
  } else {
    assert.equal(wire.result?.isError,false,JSON.stringify(wire));
    const r=wire.result.structuredContent;assert.deepEqual(plainImpact(r),stockResults[i]);
    assert.equal(r.coverage,'exactGrantedSiblingPair');assert.equal(r.sourceReturned,false);
    assert.equal(r.semanticResolution,false);assert.equal(r.transitiveTraversal,false);assert.equal(r.completeRepositoryEvidence,false);
    assert(!Object.hasOwn(r,'source')&&!Object.hasOwn(r,'snippets'));
    assert(inspect.inputSchema.properties.action.enum.includes('impact'));
    assert(inspect.inputSchema.properties.action.enum.includes('related'));
    const expected=row.control?'firstLineLiteralNamedImport':row.mode==='default'
      ?'firstLineLiteralTypeScriptDefaultImport':row.mode==='namespace'
      ?'firstLineLiteralTypeScriptNamespaceImport':row.mode==='star'
      ?'firstLineLiteralTypeScriptStarReexport':row.mode==='named'
      ?'firstLineLiteralTypeScriptNamedReexport':row.mode==='group'
      ?'firstLineLiteralTypeScriptGroupedNamedImport':row.mode==='groupexport'
      ?'firstLineLiteralTypeScriptGroupedNamedReexport':row.mode==='mixed'
      ?'firstLineLiteralTypeScriptDefaultAndNamedImport':'firstLineLiteralTypeScriptDefaultAndNamespaceImport';
    assert.equal(r.observation,expected);
    assert.equal(r.affectedTestsBasis,['star','named','groupexport'].includes(row.mode)?'reexporterFilenameOnly':'importerFilenameOnly');
    if(row.retained) retained++;
    else {
      assert(inspect.description.includes('A mixed default-and-namespace import accepts two distinct local bindings'));
      assert(!Object.hasOwn(r,'aliases')&&!Object.hasOwn(r,'members'));
      assert(!JSON.stringify(wire).includes(row.header)&&!JSON.stringify(wire).includes('paletteAlias')&&!JSON.stringify(wire).includes('shadowAlias'));
      matched++;
    }
  }
  if(!row.retained){decline(rpc(row,{workspace:row.alias,action:'related',symbol:'pigment'}));refusals++;}
 }
 const row=rows[0], sourcePath=path.join(dir,row.alias,row.file);
 const copied=fs.readFileSync(sourcePath);
 for(const h of [
  "import './palette.ts'", "import './palette.js';", "import '../palette.ts';", "import './palette';",
  "import './palette.ts' with {};", "import './palette.ts'; import './hidden.ts';",
  "import 'palette.ts';", "import('./palette.ts');", "import type * as pigment from './palette.ts';",
  "import './PALETTE.ts';", "export type * from './palette.ts';", "export * as colors from './palette.ts'",
  "export * from './palette';", "export * from '../palette.ts';", "export { pigment } from './palette.ts'", "export * from './palette.ts'; import './palette.ts';",
  "export type { Pigment } from './palette.ts';", "export { type Pigment } from './palette.ts';",
  "export { type as colour } from './palette.ts';", "export { pigment, type Shade } from './palette.ts';",
  "export { pigment } from './palette.js';", "export { pigment } from '../palette.ts';",
  "export { pigment as colour } from './palette.ts' with {};", "// comment\nexport { pigment } from './palette.ts';",
  "// comment\nimport './palette.ts';",
  "import { pigment, } from './palette.ts';", "import { pigment, type Shade } from './palette.ts';",
  "import { pigment, type as shade } from './palette.ts';", "import type { Pigment, Shade } from './palette.ts';",
  "import { pigment, pigment as shade } from './palette.ts';", "import { pigment as shade, tint as shade } from './palette.ts';",
  "import { pigment,, shade } from './palette.ts';", "import { pigment, shade, tint, level, width } from './palette.ts';",
  "import { pigment, shade } from './palette.ts'", "import { pigment,\n shade } from './palette.ts';",
  "export type { Pigment, Shade } from './palette.ts';", "export { pigment as shadow, shade as shadow } from './palette.ts';",
  "export { pigment, shade, tint, level, width } from './palette.ts';", "export { pigment, shade } from '../palette.ts';",
  "export { pigment, shade } from './palette.ts'", "export { pigment,\n shade } from './palette.ts';",
  "import pigment, { type Color } from './palette.ts';", "import type pigment, { Color } from './palette.ts';",
  "import pigment, * as pigment from './palette.ts';", "import pigment, { shade as pigment } from './palette.ts';",
  "import pigment, { shade, tint, level, width } from './palette.ts';", "import pigment, { shade } from './palette.ts'",
  "import pigment, { shade } from '../palette.ts';",
  "import pigment, * as colors from './palette.ts'", "import pigment, * as colors from '../palette.ts';",
  "import type pigment, * as colors from './palette.ts';", "import pigment, * as colors from './palette.ts' with {};"
 ]) { fs.writeFileSync(sourcePath,h+'\n'); decline(rpc(row,req(row)));refusals++; }
 const seedPath=path.join(dir,row.alias,row.seed),seedBody=fs.readFileSync(seedPath);
 for(const [file,oversize,prior] of [
  [sourcePath, ' '.repeat(513)+row.header+'\n', copied],
  [sourcePath, row.header+'\n//'+'x'.repeat(16*1024)+'\n', copied],
  [seedPath, '\n//'+'x'.repeat(16*1024)+'\n', seedBody]
 ]) {
  fs.writeFileSync(file,oversize);decline(rpc(row,req(row)));refusals++;fs.writeFileSync(file,prior);
 }
 for(const value of [{...req(row),maxDepth:2},{...req(row),paths:[row.file]},{...req(row),paths:[row.seed,row.file]},
  {...req(row),paths:['src/private.ts']},{...req(row),workspace:'foreign'},{workspace:row.alias,action:'related',symbol:'absent'}]) {
  decline(rpc(row,value));refusals++;
 }
 for(const set of [[row.seed],[row.seed,row.file,'src/ungranted.ts'],['src/palette.d.ts',row.file],['src/palette.js',row.file],
  ['src/palette.tsx',row.file],['other/palette.ts',row.file]]) {decline(rpc(row,req(row),set));refusals++;}
 if(mode==='focused'){decline(rpc(row,req(row),grant(row),'tools/call',true));refusals++;}
 if(mode!=='focused'){decline(rpc(row,req(row),null));refusals++;}
 assert.deepEqual(tracked.map(sha),before);assert.equal(sha(service),pin);
 console.log(JSON.stringify({mode,stockTag:tagPin,serviceSha256:pin,rawStockCalls,previousRefusals,matched,retained,refusals,
 scope:'ordinary exact same-directory plain .ts pair; literal terminated first-line mixed default-plus-namespace import file edge only; no evaluation, loader, transitive resolution or new scope'}));
} finally {await client?.close();fs.rmSync(dir,{recursive:true,force:true});}

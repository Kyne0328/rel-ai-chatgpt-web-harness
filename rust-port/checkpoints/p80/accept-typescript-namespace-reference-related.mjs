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
const dir=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p80-typescript-namespace-reference-related-'));
const [home, stockState, currentState]=['home','stock','candidate'].map(p=>path.join(dir,p));
const env={...gitEnv,HOME:home,TMPDIR:dir,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clean=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const guard=path.join(dir,'deny-process-and-network.mjs');
const signatureMarker='paramhidden';
const declarationsMarker='SYNTHETIC_BODY_SHOULD_NEVER_APPEAR_IN_IMPACT';
const rows=[
 {alias:'tsnamespacevalue',declaration:"export const pigment: number = 17;",namespace:true,line:2,seed:'src/palette.ts',file:'src/drawing.ts',header:"import * as palette from './palette.ts';\nexport const swatch = palette.pigment;",local:'palette'},
 {alias:'tsnamespacefunction',declaration:`export function pigment(${signatureMarker}: number): number {`,namespace:true,functionHeader:true,line:2,seed:'src/palette.ts',file:'src/renderer.test.ts',header:"import * as Palette from './palette.ts';\nconst swatch = Palette.pigment;",local:'Palette',isTest:true},
 {alias:'tsnamespacecrlf',declaration:`  export async function pigment(${signatureMarker}: number): Promise<number> {`,namespace:true,functionHeader:true,line:2,seed:'src/palette.ts',file:'src/color-tools.spec.ts',header:'  import\t*\tas\tPalette\tfrom "./palette.ts" ;\n  export const swatch = Palette.pigment;',local:'Palette',isTest:true,nl:'\r\n'},
 {alias:'tsnamespacecrlfNamedRetained',declaration:`  export async function pigment(${signatureMarker}: number): Promise<number> {`,retained:true,onlyNamed:true,functionHeader:true,seed:'src/palette.ts',file:'src/color-tools.spec.ts',header:"import { pigment } from './palette.ts';",local:'pigment',isTest:true,nl:'\r\n'},
 {alias:'tsdefaultretained',declaration:`export default function pigment(${signatureMarker}: number): number {`,defaultFunction:true,seed:'src/palette.ts',file:'src/alias.ts',header:"import pigment from './palette.ts';",local:'pigment',retained:true},
 {alias:'tsretained',seed:'src/palette.ts',file:'src/single.ts',header:"import { pigment as local } from './palette.ts';",local:'local',retained:true},
 {alias:'javascriptretained',seed:'src/palette.js',file:'src/renderer.test.js',header:"import { pigment as local } from './palette.js';",local:'local',isTest:true,control:true}
];
const stockConfig=path.join(dir,'stock.json'), config=path.join(dir,'candidate.json');
const cfg=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:Object.fromEntries(rows.map(row=>[row.alias,{path:path.join(dir,row.alias),commands:{},testCommands:{}}]))});
const req=row=>({workspace:row.alias,action:'related',symbol:row.symbol??'pigment',maxResults:2});
const grant=row=>[row.seed,row.file];
const lineOrder=(a,b)=>a.path.localeCompare(b.path,'en');
const location=(row,file)=>file===row.file?(row.line??1):1;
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
let rawStockCalls=0, previousRefusals=0, matched=0, retained=0, refusals=0, retainedMutation=0;
const tracked=[config,stockConfig]; const stockResults=[];
let client;
try {
 for(const folder of [home,stockState,currentState])fs.mkdirSync(folder,{mode:0o700});
 for(const row of rows) {
  const dirRow=path.join(dir,row.alias), src=path.join(dirRow,'src');
  fs.mkdirSync(src,{recursive:true,mode:0o700});const nl=row.nl??'\n';
  const param=row.control?'amount':signatureMarker;
  const type=row.control?'':': number';
  fs.writeFileSync(path.join(dirRow,row.seed),(row.declaration?row.defaultFunction||row.functionHeader?[row.declaration,`  return ${param}; // ${declarationsMarker}`,'}','']:[row.declaration,`// ${declarationsMarker}`,'']:[`export function pigment(${param}${type})${type} {`,`  return ${param}; // ${declarationsMarker}`,'}','']).join(nl),{mode:0o600});
  fs.writeFileSync(path.join(dirRow,row.file),row.onlyNamed?row.header+'\n':[...row.header.split("\n"),row.namespace?`// ${declarationsMarker}`:row.defaultFunction?`export const swatch = ${row.local}(${row.alias==='tsdefaultcrlf'?'2, true':'2'}); // ${declarationsMarker}`:row.declaration?`export type preview = ${row.local}; // ${declarationsMarker}`:`export const swatch${type} = ${row.local}(2); // ${declarationsMarker}`,''].join(nl),{mode:0o600});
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
   files:[{path:row.seed,language:row.control?'javascript':'typescript',test:false,lineMatch:true},
    {path:row.file,language:row.control?'javascript':'typescript',test:!!row.isTest,lineMatch:true}].sort(lineOrder)});
  stockResults.push(result);
 }
 await client.close();client=null;
 for (const [i,row] of rows.entries()) {
  const wire=rpc(row,req(row));
  const inspect=rpc(row,null,grant(row),'tools/list').result.tools.find(row=>row.name==='relai_inspect');
  if(mode==='control'&&row.declaration&&!row.retained) {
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
        exportLine:1,importLine:row.line??1,observation:'lexicalTypeScriptLocations'});
      assert.equal(r.sourceReturned,false);
      assert.deepEqual(r.files.map(f=>[f.path,f.line]),[[row.seed,1],[row.file,row.line??1]]);
      assert(r.files.every(f=>!Object.hasOwn(f,'source')&&!Object.hasOwn(f,'signature')&&!Object.hasOwn(f,'snippets')));
      if(row.declaration)assert(!JSON.stringify(wire).includes(row.declaration.trim())&&!JSON.stringify(wire).includes(row.header.trim()));
      if(row.inline) {
        assert(!JSON.stringify(wire).includes('"makeColor"')&&!JSON.stringify(wire).includes('"Shade"'));
        if(row.local!==(row.symbol??'pigment'))assert(!JSON.stringify(wire).includes(JSON.stringify(row.local)));
      }
      assert(inspect.description.includes('without signatures, snippets'));if(row.retained)retained++;else matched++;
    }
  }
 }
 const row=rows[2], sourcePath=path.join(dir,row.alias,row.file);
 const copied=fs.readFileSync(sourcePath);
 for(const h of [
  "import type { Pigment } from './palette.ts';", "import { type Pigment } from './palette.ts';",
  "import { type as alias } from './palette.ts';", "import { pigment } from './palette';",
  "import { pigment } from './palette.js';", "import { pigment } from '../palette.ts';",
  "import color from './palette.ts';", "import * as pigment from './palette.ts';",
  "import type pigment from './palette.ts';", "import pigment2 from './palette.ts';",
  "import pigment, { shade } from './palette.ts';", "import pigment from './other.ts';",
  "import pigment from './palette.ts'", "import pigment from '../palette.ts';",
  "import pigment from './palette.ts' with {};",
  "export { pigment } from './palette.ts';", "import { pigment } from './palette.ts'",
  "import { tint as pigment } from './palette.ts';",
  "import { pigment } from './palette.ts' with {};", "// comment\nimport { pigment } from './palette.ts';",
  "import {\n  pigment as local\n} from './other.ts';",
  "import {\n  pigment as local\n} from '../palette.ts';",
  "import {\n  type pigment\n} from './palette.ts';",
  "import {\n  pigment, other\n} from './palette.ts';",
  "import {\n  pigment\n} from './palette.ts'",
  "import {\n  pigment\n} from './palette.ts'; run();",
  "import {\n  pigment\n"+' '.repeat(512)+"} from './palette.ts';",
  "import type { pigment } from './other.ts';",
  "import type { pigment } from '../palette.ts';",
  "import type { shade as pigment } from './palette.ts';",
  "import type { pigment, other } from './palette.ts';",
  "import type { pigment } from './palette.ts'",
  "import { pigment, type Shade } from './palette.ts';",
  "import { type pigment, makeColor as pigment } from './palette.ts';",
  "import { pigment as value, type pigment as Local } from './palette.ts';",
  "import { type as pigment } from './palette.ts';",
  "import { type pigment, a, b, c, d } from './palette.ts';",
  "import { type pigment } from './palette.ts'",
  "import { type pigment } from '../palette.ts';",
  "import * as palette from './palette.ts';\nconst swatch = palette.other;",
  "import * as palette from './palette.ts';\nconst swatch = palette['pigment'];",
  "import * as palette from './palette.ts';\nconst swatch = palette?.pigment;",
  "import * as palette from './palette.ts';\nconst swatch = palette.pigment();",
  "import * as palette from './palette.ts';\nconst swatch = other.pigment;",
  "import type * as palette from './palette.ts';\nconst swatch = palette.pigment;",
  "import * as palette from './palette.ts';\nconst palette = palette.pigment;",
  "import * as palette from './palette.ts';\nconst swatch = palette.pigment",
  "import * as palette from './other.ts';\nconst swatch = palette.pigment;"
 ]) { fs.writeFileSync(sourcePath,h+'\n'); decline(rpc(row,req(row)));refusals++; }
 // Exact accepted mutation from the old negative loop. The tagged row uses
 // identical source and import bytes in a fresh independent workspace.
 const sameNamed=rows.find(r=>r.onlyNamed);
 fs.writeFileSync(sourcePath,sameNamed.header+'\n');
 const sameSymbol=rpc(row,req(row));
 assert.equal(sameSymbol.result?.isError,false,JSON.stringify(sameSymbol));
 const sameResult=sameSymbol.result.structuredContent;
 const oldNamedTag=stockResults[rows.indexOf(sameNamed)];
 assert.deepEqual(project(sameResult,{...row,line:1}),{...oldNamedTag,workspace:row.alias});
 assert.deepEqual(sameResult.relation,{symbol:'pigment',exportedFrom:row.seed,importedBy:row.file,
  exportLine:1,importLine:1,observation:'lexicalTypeScriptLocations'});
 retainedMutation++;
 const seedPath=path.join(dir,row.alias,row.seed),seedBody=fs.readFileSync(seedPath);
 for(const [file,oversize,prior] of [
  [sourcePath, ' '.repeat(513)+row.header+'\n', copied],
  [sourcePath, row.header+'\n//'+'x'.repeat(16*1024)+'\n', copied],
  [seedPath, '\n//'+'x'.repeat(16*1024)+'\n', seedBody],
  [seedPath, 'export function pigment(n: number): number { return n; }\n', seedBody],
  [seedPath, 'export function pigment(n: number = 2): number {\n', seedBody],
  [seedPath, 'export function pigment(n: Color): Color {\n', seedBody],
  [seedPath, 'export const pigment = 3;\n', seedBody],
  [seedPath, 'export default function(n: number): number {\n', seedBody],
  [seedPath, 'export default function pigment(n: number): number { return n; }\n', seedBody],
  [seedPath, 'export default async function pigment(n: number): number {\n', seedBody],
  [seedPath, 'export default function pigment(n: Other): number {\n', seedBody],
  [seedPath, 'export type pigment = Other;\n', seedBody],
  [seedPath, 'export type pigment = number | number;\n', seedBody],
  [seedPath, 'export type pigment = number | string | boolean | bigint | null;\n', seedBody],
  [seedPath, 'export type pigment = typeof value;\n', seedBody],
  [seedPath, 'export type pigment = string |;\n', seedBody],
  [seedPath, 'export type pigment = string; other();\n', seedBody],
  [seedPath, 'export interface pigment extends Other { shade: string; }\n', seedBody],
  [seedPath, 'export interface pigment<T> { shade: string; }\n', seedBody],
  [seedPath, 'export interface pigment { shade: Other; }\n', seedBody],
  [seedPath, 'export interface pigment { shade: string; shade: number; }\n', seedBody],
  [seedPath, 'export interface pigment { run(): void; }\n', seedBody],
  [seedPath, 'export interface pigment { shade: string; } other();\n', seedBody],
  [seedPath, 'export interface pigment { shade: string;\n', seedBody],
  [seedPath, 'export const pigment = (n: number) => {\n', seedBody],
  [seedPath, 'export const pigment = (n: number = 2): number => {\n', seedBody],
  [seedPath, 'export const pigment = (n: number): number => n;\n', seedBody],
  [seedPath, 'export const pigment = (n: number): number => { return n; }\n', seedBody],
  [seedPath, 'export const pigment = async (n: number): Promise<Unknown> => {\n', seedBody],
  [seedPath, 'export const pigment = async (n: number): number => {\n', seedBody],
  [seedPath, 'export const pigment = (n: number): number | string => {\n', seedBody],
  [seedPath, 'export function pigment(\n  n: number = 2\n): number {\n', seedBody],
  [seedPath, 'export function pigment(\n  n: number\n): number { run(); }\n', seedBody],
  [seedPath, 'export function pigment(\n  n: number\n  later: number\n): number {\n', seedBody],
  [seedPath, 'export function pigment(\n  n: number, later: number\n): number {\n', seedBody],
  [seedPath, 'export async function pigment(\n  n: number\n): Promise<Unknown> {\n', seedBody],
  [seedPath, 'export function pigment(\n'+' '.repeat(512)+'n: number\n): number {\n', seedBody]
 ]) {
  fs.writeFileSync(file,oversize);decline(rpc(row,req(row)));refusals++;fs.writeFileSync(file,prior);
 }
 for(const value of [{...req(row),maxDepth:2},{...req(row),paths:[row.file]},{...req(row),paths:[row.seed,row.file]},
  {...req(row),symbol:'absent'},{...req(row),maxResults:1},{...req(row),workspace:'foreign'}]) {
  decline(rpc(row,value));refusals++;
 }
 for(const set of [[row.seed],[row.seed,row.file,'src/ungranted.ts'],['src/palette.d.ts',row.file],['src/palette.js',row.file],
  ['src/palette.tsx',row.file],['other/palette.ts',row.file]]) {decline(rpc(row,req(row),set));refusals++;}
 if(mode==='focused'){decline(rpc(row,req(row),grant(row),'tools/call',true));refusals++;}
 if(mode!=='focused'){decline(rpc(row,req(row),null));refusals++;}
 assert.deepEqual(tracked.map(sha),before);assert.equal(sha(service),pin);
 console.log(JSON.stringify({mode,stockTag:tagPin,serviceSha256:pin,rawStockCalls,previousRefusals,matched,retained,retainedMutation,refusals,
 scope:'ordinary exact same-directory plain .ts pair; exact namespace import and one explicit bounded member reference locations only; no signatures, snippets, loader, transitive resolution or new scope'}));
} finally {await client?.close();fs.rmSync(dir,{recursive:true,force:true});}

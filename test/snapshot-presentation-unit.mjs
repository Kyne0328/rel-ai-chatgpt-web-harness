// Public-reply projection and fail-closed checks using only synthetic inputs.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {snapshotManifestCatalog,snapshotHints} from '../src/bridge/snapshotProjection.js';
import {compactForConnector} from '../src/tools/connector.js';
import {OPERATION_IDS as OP} from '../src/tools/operationIds.js';
import {startMcpClient,structuredContentOf} from './helpers/mcp-client.mjs';

import {createHttpMcpSession} from './helpers/http-mcp.mjs';
import {startHttpTestServer,stopHttpTestServer} from './helpers/http-test-server.mjs';

const labels=['package.json','pnpm-lock.yaml','yarn.lock','package-lock.json','pyproject.toml','requirements.txt','Cargo.toml','go.mod','pubspec.yaml','Makefile'];
const rules=[[0,'Node/JavaScript/TypeScript project'],[4,'Python project'],[6,'Rust project'],[7,'Go project'],[8,'Flutter/Dart project']];
assert.deepEqual(snapshotManifestCatalog(new Set(labels)),labels);
assert.throws(()=>snapshotManifestCatalog(new Set(['.unlisted',...labels.slice(1)])),/Snapshot presentation unavailable/);
for(let mask=0;mask<1024;mask++){
  const observed=labels.filter((_,i)=>(mask & (1<<i))!==0);
  const want=rules.filter(([i])=>(mask & (1<<i))!==0 || i===4 && (mask & (1<<5))!==0).map(([,v])=>v);
  assert.deepEqual(snapshotHints(observed),want);
}
for(const files of [undefined,[],[''],['a'.repeat(4092),'later'],['a'.repeat(4093),'fits-alone'],Array(2400).fill(''),
  Array(800).fill('é'),Array(750).fill('\ud800'),Array(500).fill('雪"\\\u0000')]){
  const keep=[];
  for(const name of files||[]){
    if(Buffer.byteLength(JSON.stringify([...keep,name]))>4096)break;
    keep.push(name);
  }
  for(const prior of [false,true]){
    const output=compactForConnector(OP.SNAPSHOT,{ok:true,files,truncated:prior});
    assert.deepEqual(output.files,keep.length?keep:undefined);
    assert.equal(output.returnedFileCount,files?keep.length:undefined);
    assert.equal(output.omittedFiles,files?files.length-keep.length:0);
    assert.equal(output.truncated,prior||Boolean(output.omittedFiles));
  }
}
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-stock-snapshot-'));
let client,server;
try{
  const src=path.join(temp,'src','bridge'), assets=path.join(temp,'bin','relai-native','snapshot');
  fs.mkdirSync(src,{recursive:true});fs.mkdirSync(assets,{recursive:true});
  fs.writeFileSync(path.join(temp,'package.json'),'{"type":"module"}');
  for(const name of ['snapshotProjection','packagedProjection']){
    fs.copyFileSync(new URL('../src/bridge/'+name+'.js',import.meta.url),path.join(src,name+'.js'));
  }
  const isolated=await import(pathToFileURL(path.join(src,'snapshotProjection.js')));
  for(const bytes of [null,Buffer.from('not a wasm')]){
    if(bytes)fs.writeFileSync(path.join(assets,'project.wasm'),bytes);
    assert.throws(()=>isolated.snapshotHints(['go.mod']),/Snapshot presentation unavailable/);
    assert.throws(()=>isolated.snapshotFilePage([],false),/Snapshot presentation unavailable/);
  }
  const workspace=path.join(temp,'project');fs.mkdirSync(workspace);
  const expected={'pnpm-lock.yaml':'# synthetic lock\n','Cargo.toml':'# synthetic cargo\n','go.mod':'// synthetic go\n',Makefile:'# synthetic marker\n'};
  for(const [name,content] of Object.entries(expected))fs.writeFileSync(path.join(workspace,name),content);
  const configPath=path.join(temp,'config.json');
  fs.writeFileSync(configPath,JSON.stringify({version:7,stateDir:path.join(temp,'state'),telemetry:{usageReportingEnabled:false,diagnosticsEnabled:false,endpoint:''},workspaces:{fixture:{path:workspace,commands:{},testCommands:{}}}}));
  client=startMcpClient({root:path.join(import.meta.dirname,'..'),configPath,timeoutMs:20000,env:{HOME:temp,USERPROFILE:temp}});
  client.initialize(1);await client.waitFor(1);
  client.call(2,'relai_snapshot',{workspace:'fixture',includeFiles:true});
  const raw=await client.waitFor(2);assert.notEqual(raw.result?.isError,true,JSON.stringify(raw));
  const result=structuredContentOf(raw);
  assert.deepEqual(result.manifests,Object.keys(expected));assert.deepEqual(result.hints,['Rust project','Go project']);
  assert.deepEqual(result.manifestContents,expected);
  assert.equal(result.fileCount,result.files.length);
  // Exercise the actual HTTP launcher and authenticated tools/call. Populate
  // enough short physical names to exhaust the 4 KiB list independently of
  // the stock tree limit. No external endpoints or user workspace are used.
  for(let i=0;i<100;i++){
    fs.writeFileSync(path.join(workspace,String(i).padStart(3,'0')+'-'+'x'.repeat(50)+'.txt'),'fixture\n');
  }
  const token='synthetic-local-snapshot-token';
  server=await startHttpTestServer({root:path.join(import.meta.dirname,'..'),configPath,token,
    stateDir:path.join(temp,'http-state'),env:{HOME:temp,USERPROFILE:temp}});
  const http=await createHttpMcpSession(server.base,{token});
  const response=await http.request('tools/call',{name:'relai_snapshot',arguments:{workspace:'fixture',includeFiles:true}});
  assert.equal(response.response.status,200);
  assert.equal(response.body.result?.isError,false,JSON.stringify(response.body));
  const compact=response.body.result.structuredContent;
  assert.deepEqual(compact.manifests,Object.keys(expected));assert.deepEqual(compact.hints,['Rust project','Go project']);
  assert.equal(compact.manifestContents,undefined);
  assert.equal(compact.truncated,true);
  assert(compact.omittedFiles>0);
  assert.equal(compact.fileCount,compact.returnedFileCount+compact.omittedFiles);
  assert.equal(compact.files.length,compact.returnedFileCount);
  assert(Buffer.byteLength(JSON.stringify(compact.files))<=4096);
}finally{
  await stopHttpTestServer(server?.child);
  await client?.closeGracefully();
  fs.rmSync(temp,{recursive:true,force:true});
}
console.log('Stock public stdio + authenticated loopback HTTP Snapshot, 1,024 manifest classifications, connector byte-boundary parity, and fail-closed modules passed.');

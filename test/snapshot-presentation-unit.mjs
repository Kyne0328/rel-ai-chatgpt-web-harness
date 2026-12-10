// Public-reply projection and fail-closed checks using only synthetic inputs.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {readSnapshotManifests} from '../src/bridge/snapshotManifests.js';
import {finishStockSnapshot,planStockSnapshot,snapshotManifestBody,snapshotManifestCatalog} from '../src/bridge/snapshotProjection.js';
import {compactForConnector} from '../src/tools/connector.js';
import {OPERATION_IDS as OP} from '../src/tools/operationIds.js';
import {startMcpClient,structuredContentOf} from './helpers/mcp-client.mjs';

import {createHttpMcpSession} from './helpers/http-mcp.mjs';
import {startHttpTestServer,stopHttpTestServer} from './helpers/http-test-server.mjs';

const labels=['package.json','pnpm-lock.yaml','yarn.lock','package-lock.json','pyproject.toml','requirements.txt','Cargo.toml','go.mod','pubspec.yaml','Makefile'];
const rules=[[0,'Node/JavaScript/TypeScript project'],[4,'Python project'],[6,'Rust project'],[7,'Go project'],[8,'Flutter/Dart project']];
assert.deepEqual(snapshotManifestCatalog(new Set(labels)),labels);
assert.throws(()=>snapshotManifestCatalog(new Set(['.unlisted',...labels.slice(1)])),/Snapshot presentation unavailable/);
const normalPlan = planStockSnapshot(undefined, undefined, false, {});
assert.equal(normalPlan.maxEntries, 3000);
assert.equal(normalPlan.budgetMultiplied, false);
assert.deepEqual(planStockSnapshot('20000', undefined, true, { trustedBudgetMultiplier: '3' }), {
  ...normalPlan, maxEntries: 60000, budgetMultiplied: true
});
assert.equal(planStockSnapshot('20000', 1.5, true, { trustedBudgetMultiplier: '3' }).maxEntries, 1.5);
for(let mask=0;mask<1024;mask++){
  const observed=labels.filter((_,i)=>(mask & (1<<i))!==0);
  const want=rules.filter(([i])=>(mask & (1<<i))!==0 || i===4 && (mask & (1<<5))!==0).map(([,v])=>v);
  const stock = finishStockSnapshot(normalPlan, false, false, {
    manifestContents: Object.fromEntries(observed.map(name => [name, ''])),
    files: [], skipped: []
  });
  assert.deepEqual(stock.manifests, observed);
  assert.deepEqual(stock.hints, want);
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
// Boundary parity is defined in UTF-16 code units, not Unicode scalars.
// Do not normalize BOMs, invalid UTF-8, NULs, or a final unpaired surrogate.
const manifestCases=[
  Buffer.from([0xef,0xbb,0xbf,0,0xf0,0x9f]),Buffer.from('雪'.repeat(19999)+'😀after'),
  Buffer.from('😀'.repeat(9999)+'x😀'),Buffer.from([0xf4,0x90,0x80,0x80]),
  Buffer.from([0xed,0xa0,0x80]),Buffer.from([0xe0,0xa0]),Buffer.alloc(70000,0xff)
];
for(let i=0;i<256;i++)manifestCases.push(Buffer.from([0xc2,i,0xf0,0x9f,i,0xe2,i]));
for(const bytes of manifestCases){
  const text=snapshotManifestBody(raw=>{const n=Math.min(raw.length,bytes.length);raw.set(bytes.subarray(0,n));return n;});
  assert.equal(text,bytes.toString('utf8').slice(0,20000));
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
    assert.throws(()=>isolated.planStockSnapshot(5, undefined, false, {}),/Snapshot presentation unavailable/);
    assert.throws(()=>isolated.compactSnapshot({ files: [] }),/Snapshot presentation unavailable/);
  }
  const workspace=path.join(temp,'project');fs.mkdirSync(workspace);
  const expected={'pnpm-lock.yaml':'# synthetic lock\n','Cargo.toml':'# synthetic cargo\n','go.mod':'// synthetic go\n',Makefile:'# synthetic marker\n'};
  for(const [name,content] of Object.entries(expected))fs.writeFileSync(path.join(workspace,name),content);
  // A sparse 16 MiB synthetic lockfile must not be loaded wholesale. Count
  // the bytes on its exact descriptor, independent of unrelated FS traffic.
  const large=path.join(fs.realpathSync(workspace),'pnpm-lock.yaml');
  fs.writeFileSync(large,Buffer.from('雪'.repeat(19999)+'😀suffix'));
  fs.truncateSync(large,16*1024*1024);
  const originalOpen=fs.openSync, originalRead=fs.readSync, originalStat=fs.fstatSync;
  let watched, physicallyRead=0;
  try {
    fs.openSync=function(name,...rest){const fd=originalOpen.call(this,name,...rest);watched=name===large?fd:undefined;return fd;};
    fs.readSync=function(fd,...rest){const n=originalRead.call(this,fd,...rest);if(fd===watched)physicallyRead+=n;return n;};
    const sampled=readSnapshotManifests(workspace);
    assert.equal(sampled['pnpm-lock.yaml'],'雪'.repeat(19999)+'\ud83d');
    assert(physicallyRead<=60003 && physicallyRead>=60001);
    // Inject a synthetic stale stat receipt, not a filesystem race.
    let generation=0;
    fs.fstatSync=function(fd,...rest){
      const stat=originalStat.call(this,fd,...rest);
      if(fd===watched && ++generation===2)Object.defineProperty(stat,'mtimeNs',{value:stat.mtimeNs+1n});
      return stat;
    };
    assert.equal(Object.hasOwn(readSnapshotManifests(workspace),'pnpm-lock.yaml'),false);
  }finally {fs.openSync=originalOpen;fs.readSync=originalRead;fs.fstatSync=originalStat;}
  if(process.platform!=='win32'){
    const nested=path.join(workspace,'locks');
    fs.mkdirSync(nested);fs.writeFileSync(path.join(nested,'lock.yaml'),'scoped lock');
    fs.symlinkSync('locks/lock.yaml',path.join(workspace,'yarn.lock'));
    assert.equal(readSnapshotManifests(workspace)['yarn.lock'],'scoped lock');
    // A configured symlinked primary root itself is still usable.
    const alias=path.join(temp,'symlinked-root');fs.symlinkSync(workspace,alias);
    assert.equal(readSnapshotManifests(alias)['yarn.lock'],'scoped lock');
    fs.unlinkSync(path.join(workspace,'yarn.lock'));
    const privateName=path.join(workspace,'.env');fs.writeFileSync(privateName,'synthetic only');
    fs.symlinkSync('.env',path.join(workspace,'yarn.lock'));
    assert.equal(Object.hasOwn(readSnapshotManifests(workspace),'yarn.lock'),false);
    fs.unlinkSync(path.join(workspace,'yarn.lock'));
    const other=path.join(temp,'synthetic-manifest-target');
    fs.writeFileSync(other,'opaque synthetic fixture');
    fs.symlinkSync(other,path.join(workspace,'package.json'));
    assert.equal(Object.hasOwn(readSnapshotManifests(workspace),'package.json'),false);
    fs.unlinkSync(path.join(workspace,'package.json'));
    fs.linkSync(other,path.join(workspace,'yarn.lock'));
    assert.equal(Object.hasOwn(readSnapshotManifests(workspace),'yarn.lock'),false);
    fs.unlinkSync(path.join(workspace,'yarn.lock'));
  }
  fs.writeFileSync(large,expected['pnpm-lock.yaml']);
  const secondary = path.join(temp, 'secondary');
  const tertiary = path.join(temp, 'tertiary');
  fs.mkdirSync(secondary);
  fs.mkdirSync(tertiary);
  const secondaryBody = 'secondary fixture';
  fs.writeFileSync(path.join(workspace, 'secondary.txt'), 'different primary fixture');
  fs.writeFileSync(path.join(secondary, 'secondary.txt'), secondaryBody);
  fs.writeFileSync(path.join(tertiary, 'tertiary.txt'), 'tertiary fixture');
  // An alias deliberately gives the configured primary a different spelling
  // from the admitted real path, even on hosts with a canonical temp path.
  const configuredPrimary = path.join(temp, 'configured-primary');
  const configuredSecondary = path.join(temp, 'configured-secondary');
  const linkType = process.platform === 'win32' ? 'junction' : 'dir';
  fs.symlinkSync(workspace, configuredPrimary, linkType);
  fs.symlinkSync(secondary, configuredSecondary, linkType);
  assert.equal(fs.realpathSync.native(configuredPrimary), fs.realpathSync.native(workspace));
  assert.notEqual(configuredPrimary, fs.realpathSync.native(configuredPrimary));
  const sourceFiles = ['source:2/secondary.txt', 'source:3/tertiary.txt'];
  fs.writeFileSync(path.join(workspace, '.relaiignore'), 'ignored.txt\n');
  fs.writeFileSync(path.join(workspace, 'ignored.txt'), 'must not be inventoried');
  fs.writeFileSync(path.join(workspace, '.env'), 'fixture only');
  const configPath=path.join(temp,'config.json');
  fs.writeFileSync(configPath,JSON.stringify({version:7,stateDir:path.join(temp,'state'),telemetry:{usageReportingEnabled:false,diagnosticsEnabled:false,endpoint:''},workspaces:{fixture:{path:configuredPrimary,sourcePaths:[configuredPrimary,configuredSecondary,tertiary],context:{snapshotMaxFiles:90},commands:{},testCommands:{}}}}));
  client=startMcpClient({root:path.join(import.meta.dirname,'..'),configPath,timeoutMs:20000,env:{HOME:temp,USERPROFILE:temp}});
  client.initialize(1);await client.waitFor(1);
  client.call(2,'relai_snapshot',{workspace:'fixture',includeFiles:true});
  const raw=await client.waitFor(2);assert.notEqual(raw.result?.isError,true,JSON.stringify(raw));
  const result=structuredContentOf(raw);
  assert.deepEqual(result.manifests,Object.keys(expected));assert.deepEqual(result.hints,['Rust project','Go project']);
  assert.deepEqual(result.manifestContents,expected);
  assert.equal(result.fileCount,result.files.length);
  assert.equal(result.effectiveMaxEntries, 90);
  assert.equal(result.budgetMultiplied, false);
  assert.deepEqual(result.files.filter(file => file.startsWith('source:')), sourceFiles,
    'a canonicalized primary must not consume the configured secondary source number');
  assert.ok(!result.files.includes('ignored.txt') && !result.files.includes('.env'));
  assert.ok(result.skipped.some(row => row.path === 'ignored.txt' && row.reason === 'excluded by context policy'));
  assert.ok(result.skipped.some(row => row.path === '.env' && row.reason === 'blocked sensitive path'));
  // The normal launcher must preserve the exact JS slice when a scalar crosses
  // the response boundary. JSON's escaped lone surrogate round-trips intact.
  fs.writeFileSync(large,Buffer.from('x'.repeat(19999)+'😀after'));
  fs.truncateSync(large,16*1024*1024);
  client.call(3,'relai_snapshot',{workspace:'fixture',includeFiles:false});
  const big=structuredContentOf(await client.waitFor(3));
  assert.equal(big.manifestContents['pnpm-lock.yaml'],'x'.repeat(19999)+'\ud83d');
  assert.equal(big.files, undefined);
  assert.equal(big.fileCount, result.fileCount);
  client.call(4,'relai_snapshot',{workspace:'fixture',includeFiles:true,maxEntries:1.5});
  const limited=structuredContentOf(await client.waitFor(4));
  assert.equal(limited.effectiveMaxEntries, 1.5);
  assert.equal(limited.fileCount, 2);
  assert.deepEqual(limited.files, result.files.slice(0, 2));
  assert.equal(limited.truncated, true);
  fs.writeFileSync(large,expected['pnpm-lock.yaml']);
  // Snapshot's qualified label must round-trip through the authenticated Read
  // path to the configured secondary, not the duplicate-named primary file.
  const token='synthetic-local-snapshot-token';
  server=await startHttpTestServer({root:path.join(import.meta.dirname,'..'),configPath,token,
    stateDir:path.join(temp,'http-state'),env:{HOME:temp,USERPROFILE:temp}});
  const http=await createHttpMcpSession(server.base,{token});
  const connectorSnapshot=await http.request('tools/call',{name:'relai_snapshot',arguments:{workspace:'fixture',includeFiles:true}});
  assert.equal(connectorSnapshot.response.status,200);
  assert.equal(connectorSnapshot.body.result?.isError,false,JSON.stringify(connectorSnapshot.body));
  const returnedSources = connectorSnapshot.body.result.structuredContent.files.filter(file => file.startsWith('source:'));
  assert.deepEqual(returnedSources, sourceFiles);
  const sourceRead=await http.request('tools/call',{name:'relai_read',arguments:{workspace:'fixture',paths:[returnedSources[0]],guidanceMode:'compact'}});
  assert.equal(sourceRead.response.status,200);
  assert.equal(sourceRead.body.result?.isError,false,JSON.stringify(sourceRead.body));
  const {items, skipped}=sourceRead.body.result.structuredContent;
  assert.deepEqual(skipped ?? [], []);
  assert.equal(items.length,1);
  assert.equal(items[0].path,sourceFiles[0]);
  assert.equal(items[0].content,secondaryBody);
  assert.match(items[0].writeHint,/read-only context/i);

  // Exhaust the 4 KiB list independently of the tree limit using fixture files.
  for(let i=0;i<100;i++){
    fs.writeFileSync(path.join(workspace,String(i).padStart(3,'0')+'-'+'x'.repeat(50)+'.txt'),'fixture\n');
  }
  const response=await http.request('tools/call',{name:'relai_snapshot',arguments:{workspace:'fixture',includeFiles:true}});
  assert.equal(response.response.status,200);
  assert.equal(response.body.result?.isError,false,JSON.stringify(response.body));
  const compact=response.body.result.structuredContent;
  assert.deepEqual(compact.manifests,Object.keys(expected));assert.deepEqual(compact.hints,['Rust project','Go project']);
  assert.equal(compact.manifestContents,undefined);
  assert.equal(compact.root, undefined);
  assert.equal(compact.operationJournal, undefined);
  assert.equal(compact.budgetMultiplied, undefined);
  assert.equal(compact.fileCount, 90);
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

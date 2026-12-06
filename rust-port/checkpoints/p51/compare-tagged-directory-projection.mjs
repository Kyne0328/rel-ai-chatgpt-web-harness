/** Compare precisely shared output with exact tagged pure projectors. No stock repository discovery runs. */
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {readFileSync} from 'node:fs';
import {posix,dirname,join,resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const [tag,service,digest,...extra]=process.argv.slice(2);
assert.equal(extra.length,0);assert(tag&&service&&/^[a-f0-9]{64}$/.test(digest));
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
assert.equal(hash(readFileSync(process.execPath)),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
const tagSha='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const git=args=>{
 const result=spawnSync('/usr/bin/git',['-C',resolve(tag),...args],{
  encoding:'utf8',env:{PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'},
  maxBuffer:2*1024*1024});
 assert.equal(result.status,0,result.stderr);
 return result.stdout;
};
assert.equal(git(['rev-parse','HEAD']).trim(),tagSha);
const bridge=git(['show',tagSha+':src/localRepoBridge.ts']);
const safety=git(['show',tagSha+':src/safety.js']);
const limits=git(['show',tagSha+':src/bridge/limits.js']);
const slice=(s,a,b)=>{
 const start=s.indexOf(a),end=s.indexOf(b,start+1);
 assert(start>=0&&end>start);
 return s.slice(start,end).trimEnd();
};
const clamp=new Function(slice(limits,'function clampNumber(','export {')+'\nreturn clampNumber;')();
const predicate=safety.match(/^  const truncated = context\.files\.length >= context\.maxEntries;$/m)?.[0];
assert(predicate,'expected pinned tree cap predicate');
const stockTruncated=new Function('context',predicate+'\nreturn truncated;');
const ALIAS='snapshot-directory-fixture';
const workspace={alias:ALIAS,path:'/synthetic-no-io'};
const LABELS=['docs/quick.txt','docs/reference/card.txt'];
const known=new Map([
 [workspace.path,LABELS],
 ['/synthetic-no-io/docs',['quick.txt','reference/card.txt']],
 ['/synthetic-no-io/docs/reference',['card.txt']],
]);
const readKnownLabels=(dir,options)=>{
 assert(known.has(dir),'unexpected synthetic source request');
 const files=known.get(dir).slice(0,Math.ceil(options.maxEntries));
 return {files,skipped:[],truncated:stockTruncated({files,maxEntries:options.maxEntries})};
};
let directoryCode=slice(bridge,'function readDirectory(','function readManifests(');
directoryCode=directoryCode.replace(
 'function readDirectory(workspace: BridgeWorkspace, safe: BridgeRecord, args: BridgeArgs): BridgeRecord',
 'function readDirectory(workspace, safe, args)'
).replaceAll('(item: string)','(item)').replaceAll('(item: BridgeRecord)','(item)');
const stockDirectory=new Function('path','clampNumber','collectTextFiles','collectOptionsFromWorkspace',
 directoryCode+'\nreturn readDirectory;'
)(posix,clamp,readKnownLabels,(_workspace,options)=>options);
const readCode=slice(bridge,'function collectReadResults(','async function mapWithConcurrency(')
 .replace('function collectReadResults(workspace: BridgeWorkspace, results: BridgeRecord[])','function collectReadResults(workspace, results)');
const stockReadResult=new Function(readCode+'\nreturn collectReadResults;')();
const snapshotCode=slice(bridge,'async function repoSnapshot(','// One bounded git status');
const snapshotReceipt=slice(snapshotCode,'  return {','\n}');
const stockSnapshot=new Function('workspace','manifests','topology','discoveredCommands','projectInstructions',
 'skills','skillDiscovery','tree','maxEntries','includeFiles','effectiveDefault','configuredDefault','projectHints','git',
 'workspaceWriteGuidance','summarizeOperations','config','args',snapshotReceipt);
const snapshotReference=stockSnapshot(workspace,{},null,[],[],[],{},readKnownLabels(workspace.path,{maxEntries:4}),
 4,true,3000,3000,()=>[],null,()=>null,()=>null,{},{});

const script=join(dirname(fileURLToPath(import.meta.url)),'backend-snapshot-directory-workflow-smoke.py');
const stdout=spawnSync('/usr/bin/python3',['-B',script,resolve(service),'--sha256',digest],{
 encoding:'utf8',timeout:30000,maxBuffer:256*1024});
assert.equal(stdout.status,0,stdout.stderr||stdout.error?.message);
const result=JSON.parse(stdout.stdout);
assert.equal(result.status,'pass');
const sharedSnapshotKeys=['ok','workspace','fileCount','effectiveMaxEntries','files','manifests','hints','skipped','truncated'];
const pick=(obj,keys)=>Object.fromEntries(keys.filter(k=>Object.hasOwn(obj,k)).map(k=>[k,obj[k]]));
assert.deepEqual(pick(result.snapshot,sharedSnapshotKeys),pick(snapshotReference,sharedSnapshotKeys));

const sharedKeys=['ok','workspace','requestedCount','returnedCount','skipped','partial','truncated'];
const itemKeys=['type','path','files','fileCount','skipped','truncated'];
const withoutCapFlags=({items,...reply})=>({
 ...pick(reply,sharedKeys.filter(k=>k!=='truncated')),
 items:items.map(item=>pick(item,itemKeys.filter(k=>k!=='truncated'))),
});
const comparisons=[];
for(const {maxEntries,reply} of result.directory_reads){
 const nested='docs/reference',parent='docs';
 const expected=stockReadResult(workspace,[nested,parent].map(relativePath=>({item:stockDirectory(workspace,{
  sourceRoot:workspace.path,sourceRelativePath:relativePath,relativePath,
 },{maxEntries})})));
 assert.deepEqual(withoutCapFlags(reply),withoutCapFlags(expected));
 const actualFlags=reply.items.map(item=>item.truncated);
 const stockFlags=expected.items.map(item=>item.truncated);
 const wanted={
  3:{actual:[false,false],stock:[false,false],actualAggregate:undefined,stockAggregate:undefined},
  2:{actual:[false,false],stock:[false,true],actualAggregate:undefined,stockAggregate:true},
  1:{actual:[false,true],stock:[true,true],actualAggregate:true,stockAggregate:true},
 }[maxEntries];
 assert.deepEqual(actualFlags,wanted.actual);assert.deepEqual(stockFlags,wanted.stock);
 assert.equal(reply.truncated,wanted.actualAggregate);assert.equal(expected.truncated,wanted.stockAggregate);
 comparisons.push({maxEntries,actualFlags,stockFlags,actualAggregate:reply.truncated??false,stockAggregate:expected.truncated??false});
}
assert.equal(result.matched_exact_utf8_range_bytes,28);
assert.equal(result.fixture_unchanged,true);assert(result.clean_eof&&result.five_replies_same_process);
console.log(JSON.stringify({tagSha,serviceSha256:result.service_sha256,compareMode:'exact tagged pure projectors over injected known labels; no stock scan',
 snapshotSharedFieldsMatched:sharedSnapshotKeys.length,directoryReadComparisons:comparisons,
 exactFileReadBytes:result.matched_exact_utf8_range_bytes,oneProcess:true,cleanEof:true,fixtureUnchanged:true}));

import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { verifyInstalledNestedPush } from './helpers/installed-publish-push.mjs';
import {createHash} from 'node:crypto';
import {makeLiveSpawnObserver,nativeLaunchLabel,assertExactNativeLaunchSlice,completeLaunchWitnessRecords,makeInstalledPushLaunchWitness} from './helpers/installed-push-spawn-witness.mjs';

if (process.platform !== 'linux') {
  console.log('Skipping installed Push spawn witness: requires Linux procfs.');
  process.exit(0);
}

const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-push-live-witness-unit-'));
process.once('exit',()=>fs.rmSync(tmp,{recursive:true,force:true}));
const sha256=bytes=>createHash('sha256').update(bytes).digest('hex');
const catProgram=fs.readFileSync('/usr/bin/cat');
assert.deepEqual(catProgram.subarray(0,4),Buffer.from([0x7f,0x45,0x4c,0x46]),'fixture needs a real ELF cat');
function copyExecutable(label,bytes) {
  // Keep the valid applet basename and argv identical on both launches.
  // Do not assume an unrelated system utility accepts this argv or stdin.
  const directory=path.join(tmp,label);
  fs.mkdirSync(directory,{mode:0o700});
  const executable=path.join(directory,'cat');
  fs.writeFileSync(executable,bytes,{flag:'wx',mode:0o500});
  fs.chmodSync(executable,0o500);
  return executable;
}
const cat=copyExecutable('canonical',catProgram);
// An inert trailing byte is outside the ELF load segments: the alternate
// still really execs cat, but is a different executable inode and digest.
const alternateProgram=Buffer.concat([catProgram,Buffer.from([0x01])]);
const alternate=copyExecutable('alternate',alternateProgram);
const sha=sha256(catProgram), alternateSha=sha256(alternateProgram);
assert.notEqual(alternateSha,sha);
const canonicalFile=fs.statSync(cat,{bigint:true}), alternateFile=fs.statSync(alternate,{bigint:true});
assert.notEqual(canonicalFile.ino,alternateFile.ino);
const env={PATH:path.dirname(process.execPath)+':/usr/bin:/bin',LC_ALL:'C'};
const key=fd=>'/proc/'+process.pid+'/fd/'+fd;
assert.equal(nativeLaunchLabel(key(19),['--installed-mcp-action','stdio'],'stdio'),'public');
assert.equal(nativeLaunchLabel(key(19),['--installed-mcp-action','authenticated-http','--exec-stdio'],'authenticated-http'),'private-exec-stdio');
assert.equal(nativeLaunchLabel(cat,['--installed-mcp-action','stdio'],'stdio'),'unexpected-native');
assert.equal(nativeLaunchLabel(key(19),['--installed-mcp-action','stdio','wrong-unit'],'stdio'),'unexpected-native');
assert.equal(nativeLaunchLabel(cat,[], 'stdio'),null);
const observe=(records,delegate=spawn)=>makeLiveSpawnObserver({
  spawn:delegate,canonicalPath:cat,expectedSha256:sha,classify:()=> 'public',onRecord:value=>records.push(value)
});
// The fixture copy does not waive the witness's real permission check.
fs.chmodSync(cat,0o770);
try { assert.throws(()=>observe([]),{code:'ERR_ASSERTION'}); }
finally { fs.chmodSync(cat,0o500); }

function closed(child) {
  return new Promise(resolve=>{
    let error=null;
    child.once('error',e=>{error=e.code;});
    child.once('close',(status,signal)=>resolve({status,signal,error}));
  });
}
async function held(file,run,opts={}) {
  const fd=fs.openSync(file,'r');
  try{
    // Keep argv0 identical and valid even if the runner uses multicall coreutils.
    const child=run(key(fd),[],{argv0:'cat',stdio:['pipe','pipe','pipe'],env,...opts});
    const complete=closed(child);
    child.stdin.on('error',()=>{});
    child.stdout.resume();
    child.stderr.resume();
    child.once('spawn',()=>child.stdin.end());
    return await complete;
  }finally{fs.closeSync(fd);}
}

const successful=[];
let seenBeforeSpawn=false;
const checkedSpawn=(...args)=>{
  assert.deepEqual(successful,[{stage:'intent',label:'public',sequence:1}]);
  // A read between intent and the real spawn cannot count as zero owners.
  assert.throws(()=>completeLaunchWitnessRecords(successful),/pending intent/u);
  seenBeforeSpawn=true;
  return spawn(...args);
};
assert.deepEqual(await held(cat,observe(successful,checkedSpawn)),{status:0,signal:null,error:null});
assert.equal(seenBeforeSpawn,true);
const [good]=completeLaunchWitnessRecords(successful);
assertExactNativeLaunchSlice([good],0,['public']);
let alternateLaunches=0;
const spawnAlternate=(...args)=>{
  const child=spawn(...args);
  child.once('spawn',()=>{
    // This is independent of the pinned-canonical witness reporting false.
    const fd=fs.openSync('/proc/'+child.pid+'/exe','r');
    try {
      const actual=fs.fstatSync(fd,{bigint:true});
      assert.deepEqual([actual.dev,actual.ino],[alternateFile.dev,alternateFile.ino]);
      assert.equal(sha256(fs.readFileSync(fd)),alternateSha);
      alternateLaunches++;
    } finally { fs.closeSync(fd); }
  });
  return child;
};
const wrong=[];
assert.deepEqual(await held(alternate,observe(wrong,spawnAlternate)),{status:0,signal:null,error:null});
assert.equal(alternateLaunches,1);
const [unverified]=completeLaunchWitnessRecords(wrong);
assert.deepEqual(unverified,{label:'public',sequence:1,hashMatch:false});
assert.throws(()=>assertExactNativeLaunchSlice([unverified],0,['public']));
assert.throws(()=>assertExactNativeLaunchSlice([],0,['public']));
assert.throws(()=>assertExactNativeLaunchSlice([good,good],0,['public','public']));
assert.throws(()=>completeLaunchWitnessRecords([successful[1]]),/missing.*terminal/u);
assert.throws(()=>completeLaunchWitnessRecords([successful[0],successful[0]]),/duplicate.*intent/u);
assert.throws(()=>completeLaunchWitnessRecords([...successful,successful[1]]),/duplicate.*terminal/u);
assert.throws(()=>completeLaunchWitnessRecords([...successful,{stage:'intent',label:'git-observation',sequence:2}]),/pending intent/u);
assert.throws(()=>completeLaunchWitnessRecords([{stage:'intent',label:'public',sequence:4097}]),/invalid.*row/u);
const mixed=[good,{label:'git-observation',sequence:2,hashMatch:false}];
assertExactNativeLaunchSlice(mixed,0,['public']);
assert.throws(()=>assertExactNativeLaunchSlice(mixed,0,['public'],{allowGit:false}));
assert.throws(()=>assertExactNativeLaunchSlice([...mixed,{label:'unexpected-native',sequence:3,hashMatch:false}],0,['public']));

const failing=[];
const result=await held(cat,observe(failing),{cwd:path.join(import.meta.dirname,'must-not-exist')});
assert.equal(result.error,'ENOENT');
assert.deepEqual(completeLaunchWitnessRecords(failing),[{label:'public',sequence:1,hashMatch:false}]);
assert.throws(()=>assertExactNativeLaunchSlice(completeLaunchWitnessRecords(failing),0,['public']));

const reuse=[];
let reused=false;
const recycled=(file,args,opts)=>{
  const oldFile=Number(file.slice(file.lastIndexOf('/')+1));
  fs.closeSync(oldFile);
  const newFile=fs.openSync(alternate,'r');
  assert.equal(newFile,oldFile,'fixture must really reuse the exact original fd');
  reused=true;
  return spawnAlternate(file,args,opts);
};
assert.deepEqual(await held(cat,observe(reuse,recycled)),{status:0,signal:null,error:null});
assert(reused && alternateLaunches===2,'test never observed the alternate executable after fd reuse');
assert.deepEqual(completeLaunchWitnessRecords(reuse),[{label:'public',sequence:1,hashMatch:false}]);
assert.throws(()=>assertExactNativeLaunchSlice(completeLaunchWitnessRecords(reuse),0,['public']));

async function checkConventionalEntry() {
  const entry=path.join(tmp,'synthetic-launcher.mjs');
  const binDir=path.join(tmp,'node_modules','.bin');
  fs.mkdirSync(binDir,{recursive:true});
  const normalEntry=path.join(binDir,'rel-ai-mcp');
  fs.writeFileSync(entry,[
    '#!/usr/bin/env node',
    "import {spawn} from 'node:child_process';",
    "if (process.env.NODE_OPTIONS || process.env.RELAI_TEST_PUSH_LIVE_WITNESS) throw new Error('preload leaked into the fixture program');",
    "spawn('/usr/bin/git',['--version'],{stdio:'ignore'});"
  ].join('\n')+'\n',{mode:0o700});
  fs.symlinkSync(entry,normalEntry);
  const witness=makeInstalledPushLaunchWitness(tmp,{binaryPath:cat,serviceSha256:sha},'stdio',normalEntry);
  const child=spawn(normalEntry,[],{env:{...env,...witness.env},stdio:'ignore'});
  assert.deepEqual(await closed(child),{status:0,signal:null,error:null});
  const records=witness.bind(child.pid)();
  assert.deepEqual(records,[{label:'git-observation',sequence:1,hashMatch:false}]);
  assert.throws(()=>witness.bind(child.pid+1)());
  assertExactNativeLaunchSlice(records,0,[]);
  assert.throws(()=>assertExactNativeLaunchSlice(records,0,[],{allowGit:false}));
}
await checkConventionalEntry();
console.log('Live canonical child: normal .bin preload and valid match; pending, missing, duplicate, wrong binary, failed spawn and real descriptor reuse refused.');

// The installed acceptance must follow the original live operation after a
// nonterminal Compose receipt, without confusing retrieval with a producer.
async function nestedTurn(mode, fault = '') {
  const workspace = 'app', work_id = '11111111-1111-4111-8111-111111111111';
  const operationId = 'fallback_22222222-2222-4222-8222-222222222222';
  const transport = 'streamable-http', stage2Frames = [], launches = [], requests = [];
  const stage2Correlations = new Set();
  const evidence = (routedBinding, labels) => {
    stage2Frames.push('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=' + JSON.stringify({
      routedBinding, method:'tools/call', transport, handler:'rust', entrypoint:'installed-production-default',
      usedLegacyFallback:false, implementationCrate:'relai-mcp', correlation:'fixture-' + stage2Frames.length
    }));
    for (const label of labels) launches.push({label,sequence:launches.length + 1,hashMatch:true});
  };
  const bundle = {ok:true,workspace,operationId,unsettledCalls:0,
    calls:[{tool:'relai_publish',action:'push',status:'completed',dispatched:true}],
    outputs:[{type:'text',text:JSON.stringify({ok:true,workspace,push:{exitCode:0}})}]};
  const response = structuredContent => ({isError:false,structuredContent});
  const request = async (name,args) => {
    requests.push(name);
    if (name === 'relai_compose') {
      assert.equal(requests.length,1,'Compose must never be submitted twice');
      assert(args.workspace === workspace && args.work_id === work_id && /dryRun:true/.test(args.code));
      const producer = () => {
        evidence('relai_publish:push',['public','public','private-exec-stdio']);
        evidence('relai_compose:default',[]);
        if (fault === 'extra-producer') evidence('relai_compose:default',['public']);
      };
      if (mode === 'inline') {
        producer();
        return response(fault === 'missing-inline' ? {ok:true,workspace} : bundle);
      }
      // Delay the opaque producer evidence past the real running-response turn.
      setTimeout(producer,0);
      return response({ok:true,status:'running',workspace,work_id,operationId});
    }
    assert.equal(name,'relai_work');
    assert(stage2Correlations.size >= 2,'Result ran before proving the original exact witnesses');
    assert(args.action === 'result' && args.operationId === operationId && args.workspace === workspace
      && args.work_id === work_id && args.waitMs > 0 && args.waitMs <= 5_000 && args.maxResponseBytes === 524288);
    evidence('relai_work:result',fault === 'extra-result' ? ['public','public'] : ['public']);
    const owner = {operationId,work_id,workspace,tool:'relai_compose'};
    if (requests.length === 2 && !fault) return response({ok:true,backgroundOperation:{
      ...owner,status:'running',pollAfterMs:1,resultAvailable:false
    }});
    return response({ok:true,backgroundOperation:{...owner,
      ...(fault === 'wrong-operation' ? {operationId:'fallback_wrong'} : {}),
      status:'completed',resultAvailable:fault !== 'body-unavailable',
      resultTruncated:false,result:bundle}});
  };
  await verifyInstalledNestedPush({workspace,work_id,request,peer:{
    pushLaunches:() => launches,stage2Frames,stage2Correlations
  },transport});
  assert.deepEqual(requests,mode === 'inline' ? ['relai_compose'] : ['relai_compose','relai_work','relai_work']);
  assert.equal(stage2Correlations.size,mode === 'inline' ? 2 : 4);
}
await nestedTurn('inline');
await nestedTurn('deferred');
for (const [fault, expected] of [
  ['extra-producer',/exactly the expected number/],
  ['extra-result',/unexpected number/],
  ['wrong-operation',/same admitted Compose operation/],
  ['body-unavailable',/successful complete Compose body/]
]) await assert.rejects(nestedTurn('deferred',fault),expected);
await assert.rejects(nestedTurn('inline','missing-inline'),/neither calls nor a pending receipt/);

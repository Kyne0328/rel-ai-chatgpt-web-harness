// Local, fixture-only diagnostics. The script has no filesystem, network or
// subprocess capability in its source: it emits known stdout/stderr lines.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

const workspace = 'diagnostics-fixture';
const commands = ['node ./fixture-diagnostics.cjs first','node ./fixture-diagnostics.cjs second'];
const fixtureSource = `'use strict';
const mode = process.argv[2];
if (mode === 'first') {
  console.log('src/first.ts(7,3): warning TS100: first café marker');
  console.log('src/first.ts(7,3): error TS100: first café marker');
  console.error('src/tail.ts(3,8): info TS200: tail marker');
} else if (mode === 'second') {
  console.log('src/second.ts(2,4): error TS300: second marker');
  console.error('src/first.ts(7,3): error TS100: first café marker');
} else {
  process.exitCode = 64;
}
`;
const first = {path:'src/first.ts',line:7,column:3,severity:'warning',code:'TS100',message:'first café marker',source:'command'};
const second = {path:'src/second.ts',line:2,column:4,severity:'error',code:'TS300',message:'second marker',source:'command'};
const tail = {path:'src/tail.ts',line:3,column:8,severity:'info',code:'TS200',message:'tail marker',source:'command'};

async function witnessedDiagnostics(peer, transport, request, units, dispatches) {
  const start = peer.stage2Frames.length, before = peer.launches.length;
  const result = await request();
  assert.equal(result?.isError,false,result?.structuredContent?.error);
  const frame = await waitForInstalledStage2Dispatch(peer.stage2Frames,start,{
    transport,label:'public Diagnostics',routedBinding:'relai_validate:diagnostics',correlations:peer.stage2Correlations
  });
  // Exactly one public interpreter. Each admitted check runs in a separate
  // journalled native process; no command may fall back to the Node shell.
  assert.deepEqual(peer.launches.slice(before),Array(1 + units).fill('canonical'));
  dispatches.push(...frame);
  return result;
}

export async function assertDiagnosticsOwnerUnavailable(peer, request) {
  const before = [peer.launches.length,peer.stage2Frames.length];
  const result = await request({name:'relai_validate',arguments:{workspace,action:'diagnostics',
    command:commands[0],timeoutMs:11000}});
  assert.equal(result?.isError,true);
  assert.equal(result.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
  assert.equal(result.structuredContent?.diagnostics,undefined);
  assert.equal(result.structuredContent?.results,undefined);
  assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
}

export async function checkHttpDiagnostics({session, workspace:alias, work_id, peer}) {
  const dispatches = [];
  // The authenticated live profile is also used for Snapshot; print only,
  // without adding files or affecting its exact one-file inventory.
  const command = "printf '%s\\n' 'src/first.ts(7,3): warning TS100: first café marker'";
  const invoke = async args => {
    const reply = await session.request('tools/call',{name:'relai_validate',arguments:args});
    assert.equal(reply.response.status,200);
    return reply.body.result;
  };
  for (const scope of [{workspace:alias,action:'diagnostics'},{work_id}]) {
    const result = await witnessedDiagnostics(peer,'streamable-http',
      () => invoke({...scope,command,timeoutMs:10000}),1,dispatches);
    const body = result.structuredContent;
    assert.deepEqual([body.workspace,body.ok,body.diagnosticCount,body.completedUnits,body.totalUnits,body.truncated],
      [alias,true,1,1,1,false]);
    assert.deepEqual(body.commands,[command]);
    assert.deepEqual(body.diagnostics,[first]);
  }
  return {dispatches,workAfterRestart:true,verifyLoss:() => assertDiagnosticsOwnerUnavailable(peer,
    () => invoke({workspace:alias,command,timeoutMs:11000}))};
}

export async function installedDiagnostics({ rpc, repo, home, otherLaunches, nativeLaunches, peer }) {
  assert.equal(path.basename(repo),workspace);
  assert.deepEqual(fs.readdirSync(repo),[]);
  const init = spawnSync('/usr/bin/git',['init','--initial-branch=main','--template='],{
    cwd:repo,env:{PATH:'/usr/bin:/bin',LC_ALL:'C',HOME:home,GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null'},
    maxBuffer:65536,timeout:10000});
  assert.equal(init.status,0,'could not initialize the disposable diagnostics fixture');
  const file = path.join(repo,'fixture-diagnostics.cjs');
  fs.writeFileSync(file,fixtureSource,{flag:'wx',mode:0o600});

  let serial = 600;
  const dispatches = [], resultDispatches = [];
  const call = args => rpc(++serial,'tools/call',{name:'relai_validate',arguments:{workspace,...args}});
  const beforeNative = nativeLaunches.length;
  // The dispatch may complete after the original tools/call response grace.
  // Join only that operation, without submitting another validation.
  const completed = async body => {
    if (!peer || body.status !== 'running') return body;
    assert.deepEqual([body.ok,body.workspace,body.work_id],[true,workspace,undefined]);
    const {operationId} = body;
    assert.match(operationId,/^fallback_[A-Za-z0-9_-]{20,160}$/);
    const start = peer.stage2Frames.length, before = peer.launches.length;
    const reply = await rpc(++serial,'tools/call',{name:'relai_work',arguments:{
      action:'result',workspace,operationId,waitMs:5000,maxResponseBytes:524288
    }});
    assert.equal(reply.error,undefined);
    assert.equal(reply.result?.isError,false,reply.result?.structuredContent?.error);
    resultDispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,start,{
      transport:'stdio',label:'retained Diagnostics result',routedBinding:'relai_work:result',correlations:peer.stage2Correlations
    }));
    assert.deepEqual(peer.launches.slice(before),['canonical']);
    const row = reply.result.structuredContent.backgroundOperation;
    assert.deepEqual([row?.workspace,row?.tool,row?.operationId,row?.work_id],[workspace,'relai_validate',operationId,undefined]);
    assert.deepEqual([row.status,row.resultAvailable,row.result?.ok],['completed',true,true]);
    return row.result;
  };
  const good = async (ordered,maxResults,expected,perCommand) => {
    const before = otherLaunches.length;
    const request = async () => (await call({...(maxResults === 10 ? {action:'diagnostics'} : {}),
      commands:[...ordered,ordered[0]],maxResults,timeoutMs:10000})).result;
    const response = peer ? await witnessedDiagnostics(peer,'stdio',request,ordered.length,dispatches) : await request();
    assert.equal(response?.isError,false,response?.structuredContent?.error);
    const result = await completed(response.structuredContent);
    assert.equal(result.ok,true); assert.equal(result.workspace,workspace);
    assert.deepEqual(result.commands,ordered);
    assert.deepEqual(result.diagnostics,expected);
    assert.equal(result.diagnosticCount,5);
    assert.equal(result.truncated,true); // Stock counts pre-deduplication, not just a result cap.
    assert.deepEqual([result.completedUnits,result.totalUnits,result.timedOut,result.cancelled],[2,2,false,false]);
    assert.deepEqual(result.results.map(row=>[row.command,row.diagnostics,row.exitCode]),
      ordered.map((command,i)=>[command,perCommand[i],0]));
    const external = otherLaunches.slice(before);
    assert.deepEqual(external,peer ? [] : ['/bin/sh','/bin/sh'],'exact existing fixture launch count changed');
  };
  await good(commands,10,[first,tail,second],[3,2]);
  await good(commands.toReversed(),2.5,[second,{...first,severity:'error'}],[2,3]);

  const beforeDeny = otherLaunches.length, beforeFrames = peer?.stage2Frames.length;
  const denied = await call({workspace:'not-a-configured-diagnostics-workspace',commands,maxResults:2});
  assert(denied.error || denied.result?.isError === true,'wrong diagnostics workspace was accepted');
  assert.equal(denied.result?.structuredContent?.diagnostics,undefined);
  assert.doesNotMatch(JSON.stringify(denied),/first café marker|second marker|tail marker/);
  assert.deepEqual(otherLaunches.slice(beforeDeny),[],'a wrong workspace reached command execution');
  assert.equal(nativeLaunches.length,beforeNative + (peer ? 6 + resultDispatches.length : 0),'unexpected Diagnostics owner or check launch');
  assert.equal(peer?.stage2Frames.length,beforeFrames,'denied workspace reached Diagnostics');
  assert.equal(fs.readFileSync(file,'utf8'),fixtureSource);
  return {cases:3,...(peer ? {dispatches,resultDispatches,canonicalOwners:6} : {}),stockOrder:true,maxResults:true,preDedupCount:5,scopeDeniedBeforeCommand:true};
}

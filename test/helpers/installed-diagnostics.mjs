// Local, fixture-only diagnostics. The script has no filesystem, network or
// subprocess capability in its source: it emits known stdout/stderr lines.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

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

export async function installedDiagnostics({ rpc, repo, home, otherLaunches, nativeLaunches }) {
  assert.equal(path.basename(repo),workspace);
  assert.deepEqual(fs.readdirSync(repo),[]);
  const init = spawnSync('/usr/bin/git',['init','--initial-branch=main','--template='],{
    cwd:repo,env:{PATH:'/usr/bin:/bin',LC_ALL:'C',HOME:home,GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null'},
    maxBuffer:65536,timeout:10000});
  assert.equal(init.status,0,'could not initialize the disposable diagnostics fixture');
  const file = path.join(repo,'fixture-diagnostics.cjs');
  fs.writeFileSync(file,fixtureSource,{flag:'wx',mode:0o600});

  let serial = 600;
  const call = args => rpc(++serial,'tools/call',{name:'relai_validate',arguments:{action:'diagnostics',workspace,...args}});
  const beforeNative = nativeLaunches.length;
  const good = async (ordered,maxResults,expected,perCommand) => {
    const before = otherLaunches.length;
    const reply = await call({commands:ordered,maxResults,timeoutMs:10000});
    assert.equal(reply.result?.isError,false,
      JSON.stringify(reply.result?.structuredContent?.error ?? reply.error ?? reply));
    const result = reply.result.structuredContent;
    assert.equal(result.ok,true); assert.equal(result.workspace,workspace);
    assert.deepEqual(result.commands,ordered);
    assert.deepEqual(result.diagnostics,expected);
    assert.equal(result.diagnosticCount,5);
    assert.equal(result.truncated,true); // Stock counts pre-deduplication, not just a result cap.
    assert.deepEqual([result.completedUnits,result.totalUnits,result.timedOut,result.cancelled],[2,2,false,false]);
    assert.deepEqual(result.results.map(row=>[row.command,row.diagnostics,row.exitCode]),
      ordered.map((command,i)=>[command,perCommand[i],0]));
    const external = otherLaunches.slice(before);
    assert.deepEqual(external,['/bin/sh','/bin/sh'],'exact existing fixture launch count changed');
  };
  await good(commands,10,[first,tail,second],[3,2]);
  await good(commands.toReversed(),2.5,[second,{...first,severity:'error'}],[2,3]);

  const beforeDeny = otherLaunches.length;
  const denied = await call({workspace:'not-a-configured-diagnostics-workspace',commands,maxResults:2});
  assert(denied.error || denied.result?.isError === true,'wrong diagnostics workspace was accepted');
  assert.equal(denied.result?.structuredContent?.diagnostics,undefined);
  assert.doesNotMatch(JSON.stringify(denied),/first café marker|second marker|tail marker/);
  assert.deepEqual(otherLaunches.slice(beforeDeny),[],'a wrong workspace reached command execution');
  assert.equal(nativeLaunches.length,beforeNative,'aggregation must not start an extra process');
  assert.equal(fs.readFileSync(file,'utf8'),fixtureSource);
  return {cases:3,stockOrder:true,maxResults:true,preDedupCount:5,scopeDeniedBeforeCommand:true};
}

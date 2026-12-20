// The ordinary installed proof must never publish to a user's remote.
// Run on the surrounding Review fixture's newly initialized repository and
// establish the exact local remote separately for each positive/denial turn.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';
import { assertExactNativeLaunchSlice } from './installed-push-spawn-witness.mjs';

const remote = 'origin';
const branch = 'installed-publish-fixture';

export async function withLocalPublishRemote(project, run) {
  const config = path.join(project,'.git','config');
  assert(fs.lstatSync(config).isFile() && !fs.lstatSync(config).isSymbolicLink());
  const original = fs.readFileSync(config);
  const home = fs.mkdtempSync(path.join(path.dirname(project),'push-local-'));
  const bare = path.join(home,'disposable.git');
  const git = (args, { cwd = project, reject = false } = {}) => {
    const result = spawnSync('/usr/bin/git',args,{cwd,encoding:'utf8',timeout:10_000,maxBuffer:65536,
      env:{HOME:home,PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null'}});
    assert(!result.error && !result.signal);
    assert.equal(result.status,reject ? 1 : 0,'unexpected disposable Git fixture state: ' + args[0]);
    return result.stdout.trim();
  };
  const remoteHead = () => git(['for-each-ref','--format=%(objectname) %(refname)','refs/heads'],{cwd:bare});
  try {
    assert.equal(git(['remote']),'');
    git(['init','--bare','--template=',bare]);
    git(['config','--local','protocol.allow','never']);
    git(['config','--local','protocol.file.allow','always']);
    git(['branch',branch]);
    git(['remote','add',remote,bare]);
    assert.equal(git(['remote']),remote);
    assert.equal(git(['remote','get-url','--push','--all',remote]),bare);
    assert.equal(remoteHead(),'');
    const localHead = git(['rev-parse','refs/heads/' + branch]);
    const workingBefore = fs.readFileSync(path.join(project,'.git','index'));
    const upstream = () => git(['config','--local','--get','branch.' + branch + '.remote']);
    const unpushed = () => {
      assert.equal(remoteHead(),'');
      git(['config','--local','--get','branch.' + branch + '.remote'],{reject:true});
      assert.deepEqual(fs.readFileSync(path.join(project,'.git','index')),workingBefore);
    };
    await run({unpushed, remoteHead, upstream, localHead, git, workingBefore, remote, branch});
  } finally {
    try {
      if (git(['remote']) === remote) git(['remote','remove',remote]);
      if (git(['branch','--list',branch])) git(['branch','-D',branch]);
      fs.writeFileSync(config,original);
    } finally { fs.rmSync(home,{recursive:true,force:true}); }
  }
}

export async function verifyInstalledPublishPush({project,workspace,work_id,request,peer,transport,foreign}) {
  const {pushLaunches,stage2Frames,stage2Correlations} = peer;
  assert.equal(typeof pushLaunches,'function','Push requires the installed launcher spawn witness');
  const stdio = transport === 'stdio', dispatches = [], composeDispatches = [], composeCoordinatorDispatches = [];
  const scoped = {action:'push',work_id,remote,branch,setUpstream:true};
  // The fixture serializes these call slices. The live witness has already
  // matched the launch FD and real child executable; NODE_DEBUG may arrive
  // after the short-lived private unit's launch FD closes.
  const assertOwners = (before,compose = false) => assertExactNativeLaunchSlice(pushLaunches(),before,
    compose ? ['public','public','private-exec-stdio'] : ['public','private-exec-stdio']);
  await withLocalPublishRemote(project,async fixture => {
    if (foreign) {
      const start = foreign.pushLaunches().length;
      const denied = await foreign.call('tools/call',{name:'relai_publish',arguments:scoped});
      assert.equal(denied.result?.isError,true);
      assert.equal(denied.result?.structuredContent?.push,undefined);
      assertExactNativeLaunchSlice(foreign.pushLaunches(),start,[],{allowGit:false});
      assert.deepEqual(foreign.stage2Frames,[]);
      fixture.unpushed();
    }
    for (const args of [{...scoped,branch:':'+branch},{...scoped,remote:'not-configured'}]) {
      const start = stage2Frames.length, n = pushLaunches().length;
      const denied = await request('relai_publish',args);
      assert.equal(denied?.isError,true);
      assert.equal(denied.structuredContent?.push,undefined);
      assert.equal(stage2Frames.length,start);
      if (args.remote === 'not-configured') assertOwners(n);
      fixture.unpushed();
    }
    const start = stage2Frames.length, n = pushLaunches().length;
    const composed = await request('relai_compose',{workspace,work_id,
      code:"const value = await tools.relai_publish({action:'push',dryRun:true}); text(value);"});
    const bundle = composed?.structuredContent;
    assert.equal(composed?.isError,false,bundle?.error);
    assert.deepEqual([bundle.ok,bundle.calls.length,bundle.calls[0].tool,bundle.calls[0].action,
      bundle.calls[0].status,bundle.calls[0].dispatched,bundle.unsettledCalls],
    [true,1,'relai_publish','push','completed',true,0]);
    const nested = JSON.parse(bundle.outputs[0].text);
    assert.deepEqual([nested.ok,nested.workspace,nested.push?.exitCode],[true,workspace,0]);
    composeDispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'nested Git Push',routedBinding:'relai_publish:push',correlations:stage2Correlations,composeFrames:composeCoordinatorDispatches
    }));
    assertOwners(n,true);
    fixture.unpushed();
    for (const dryRun of [true,false]) {
      const start = stage2Frames.length, n = pushLaunches().length;
      // The dry run independently checks the stock defaults; the publish
      // checks explicit names with exactly the same configured authority.
      const args = dryRun ? {action:'push',work_id,dryRun,setUpstream:true} : {...scoped,dryRun};
      const result = await request('relai_publish',args);
      const value = result?.structuredContent;
      assert.equal(result?.isError,false,value?.error);
      dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
        transport,label:'public Git Push',routedBinding:'relai_publish:push',correlations:stage2Correlations
      }));
      assertOwners(n);
      assert.deepEqual([value.ok,value.workspace,value.push?.exitCode],[true,workspace,0]);
      if (stdio) assert.deepEqual([value.remote,value.branch,value.dryRun,value.setUpstream,value.work_id],
        [remote,dryRun ? 'main' : branch,dryRun,true,work_id]);
      else {
        for (const key of ['dryRun','setUpstream','work_id',...(dryRun ? [] : ['remote','branch'])]) assert(!Object.hasOwn(value,key));
        if (dryRun) assert.deepEqual([value.remote,value.branch],[remote,'main']);
      }
      if (dryRun) fixture.unpushed();
      else {
        assert.equal(fixture.remoteHead(),fixture.localHead + ' refs/heads/' + branch);
        assert.equal(fixture.upstream(),remote);
        assert.equal(fixture.git(['config','--local','--get','branch.' + branch + '.merge']),'refs/heads/' + branch);
        assert.deepEqual(fs.readFileSync(path.join(project,'.git','index')),fixture.workingBefore);
      }
    }
  });
  const receipt = {dispatches,composeDispatches,composeCoordinatorDispatches,dryRunUnchanged:true,disposableBranchPublished:true,
    exactUpstream:true,refspecDenied:true,unknownRemoteDenied:true,ownerWithheld:false,
    ...(foreign ? {foreignPrincipalDenied:true} : {})};
  return {receipt,assertWithheld:async () => withLocalPublishRemote(project,async fixture => {
    const start = stage2Frames.length, n = pushLaunches().length;
    const denied = await request('relai_publish',{workspace,action:'push',remote,branch,setUpstream:true});
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.equal(denied.structuredContent?.push,undefined);
    assert.equal(stage2Frames.length,start);
    assertExactNativeLaunchSlice(pushLaunches(),n,[],{allowGit:false});
    fixture.unpushed();
    receipt.ownerWithheld = true;
  })};
}


import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { encodeEditPatchTargets, installedEditPatchPhases } from '../src/mcp/installedEditPatch.js';
import { prepareInstalledEditPatch, relaiApplyPatch } from '../src/bridge/patch.js';
import { installedCommitCommandObservation, installedEditApplyObservation, installedPushCommandObservation } from '../src/mcp/installedExec.js';
import { makeProcessEnvironment } from '../src/processEnvironment.js';
import { INSTALLED_ACTION_VERSION as version, bindInstalledStdioPrincipal, installedActionEnvelope } from '../src/mcp/installedActionProtocol.ts';
import { createStdioPrincipal } from '../src/mcp/principal.ts';

const GIT = '/usr/bin/git';
const patch = '--- a/target.txt\n+++ b/target.txt\n@@ -1 +1 @@\n-before\n+after\n';

async function runFixture(run) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(),'relai-unified-native-'));
  const env = {PATH:'/usr/bin:/bin',HOME:home,LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1'};
  const primary = path.join(home,'primary'), linked = path.join(home,'linked');
  const git = (cwd,...args) => execFileSync(GIT,args,{cwd,env,timeout:5000});
  try {
    git(home,'init','--template=',primary);
    fs.writeFileSync(path.join(primary,'target.txt'),'before\n');
    git(primary,'add','target.txt');
    git(primary,'-c','user.name=Fixture','-c','user.email=fixture@example.invalid',
      '-c','commit.gpgSign=false','commit','-m','inert seed');
    git(primary,'worktree','add','-b','linked',linked);
    assert.equal(fs.lstatSync(path.join(linked,'.git')).isFile(),true);
    await run({env,linked,primary,target:path.join(linked,'target.txt')});
  } finally {
    fs.rmSync(home,{recursive:true,force:true});
  }
}

// Exercise the production control parser on the same fd3 socket type as
// the installed owner, without a listener or a real mutation.
async function observeApplySocket(result, {
  go = true, frames = [], observation = installedEditApplyObservation(), live = () => true,
  closeBeforeEnd = false, failGoWrite = false, role = 'stdio'
} = {}) {
  const requestId = '01234567-89ab-cdef-0123-456789abcdef';
  const scope = {workspaceAlias:'fixture',workId:null,workPhase:'independent',clearRevision:null};
  const wire = body => JSON.stringify({version,requestId,...body}) + '\n';
  const child = spawn(process.execPath,['-e',String.raw`
    const assert = require('node:assert/strict');
    const { Socket } = require('node:net');
    const { createInterface } = require('node:readline');
    const { version, requestId, scope, go, frames } = JSON.parse(process.argv[1]);
    const socket = new Socket({fd:3,readable:true,writable:true});
    const lines = createInterface({input:socket,crlfDelay:Infinity});
    const wire = body => JSON.stringify({version,requestId,...body}) + '\n';
    let step = 0;
    lines.on('line', line => {
      const request = JSON.parse(line);
      if (step++ === 0) {
        assert.deepEqual(request,{version,requestId,request:true});
        if (go) return void socket.write(wire({ready:scope}));
      } else {
        assert.equal(step,2);
        assert.equal(go,true);
        assert.deepEqual(request,{version,requestId,runAdmitted:true});
      }
      lines.close();
      socket.end(frames.map(wire).join(''));
    });
  `,JSON.stringify({version,requestId,scope,go,frames})],{stdio:['ignore','ignore','inherit','pipe']});
  const closed = once(child,'close');
  const socket = child.stdio[3];
  const ended = once(socket,closeBeforeEnd ? 'close' : 'end');
  let running = 0, goWrites = 0;
  if (failGoWrite) {
    const write = socket.write.bind(socket);
    socket.write = (data,...args) => {
      if (JSON.parse(data).runAdmitted === true) {
        goWrites++;
        throw new Error('inert Go write failure');
      }
      return write(data,...args);
    };
  }
  try {
    observation.connect(socket,{requestId,role,bytes:wire({request:true})},
      scope,live,() => { running++; });
    assert.deepEqual(await closed,[0,null]);
    await ended;
    assert.equal(goWrites,failGoWrite ? 1 : 0);
    assert.equal(running,frames.some(frame => frame.running === true) ? 1 : 0);
    return observation.outcome(result);
  } finally {
    socket.destroy();
    if (child.exitCode === null && child.signalCode === null) child.kill();
  }
}

test('owned Edit control keeps admitted Go without Running uncertain and trusts only exact pre-effect refusal', {
  skip:process.platform !== 'linux' || !fs.existsSync(GIT),timeout:10000
}, async () => {
  await runFixture(async ({target}) => {
    for (const terminal of [
      {timedOut:true,terminationConfirmed:false,executed:true,exitCode:-1},
      {cancelled:true,terminationConfirmed:false,executed:false,exitCode:-1},
      {timedOut:true,terminationConfirmed:true,executed:true,exitCode:0},
      {terminationConfirmed:true,executed:true,exitCode:0}
    ]) {
      const result = await observeApplySocket(terminal);
      assert.deepEqual(result,{...terminal,executed:true,exitCode:-1,commandSucceeded:false,
        receiptMissing:true,retryable:false});
    }
    const cancelled = {cancelled:true,terminationConfirmed:true,executed:false,exitCode:-1};
    const notAdmitted = await observeApplySocket(cancelled,{go:false});
    assert.deepEqual(notAdmitted,{...cancelled,commandSucceeded:false});
    const drained = {executed:true,exitCode:0,terminationConfirmed:true};
    const frames = [{ok:false,errorCode:'EDIT_PATCH_STALE'}];
    await assert.rejects(observeApplySocket(drained,{frames}),{code:'EDIT_PATCH_STALE',executed:false});
    const unconfirmed = await observeApplySocket({...drained,terminationConfirmed:false},{frames});
    assert.equal(unconfirmed.executed,true);
    assert.equal(unconfirmed.receiptMissing,true);
    const complete = [{running:true},{ok:true,value:{ok:true,executed:true,commandSucceeded:true,exitCode:0,signal:null}}];
    assert.deepEqual(await observeApplySocket(drained,{frames:complete}),{...drained,commandSucceeded:true});
    const spawnFailure = [{running:true},{ok:true,value:{ok:false,executed:false,errorCode:'PROCESS_SPAWN_FAILED'}}];
    assert.equal((await observeApplySocket(drained,{frames:spawnFailure})).executed,false);
    const mismatched = [{running:true},{ok:false,errorCode:'PROCESS_SPAWN_FAILED'}];
    assert.equal((await observeApplySocket(drained,{frames:mismatched})).receiptMissing,true);
    assert.equal(fs.readFileSync(target,'utf8'),'before\n');
  });
});

test('owned Commit distinguishes pre-Go setup or cancellation from an attempted Go write', {
  skip:process.platform !== 'linux',timeout:10000
}, async () => {
  const notOpened = installedCommitCommandObservation();
  const withheld = notOpened.failure(Object.assign(new Error('inert owner withheld'),{code:'NATIVE_ACTION_OWNER_UNAVAILABLE'}));
  assert.deepEqual([withheld.code,withheld.executed,withheld.retryable],['NATIVE_ACTION_OWNER_UNAVAILABLE',false,false]);

  const cancelled = {cancelled:true,terminationConfirmed:true,executed:false,exitCode:-1};
  let readyChecks = 0;
  const preGo = installedCommitCommandObservation();
  assert.deepEqual(await observeApplySocket(cancelled,{observation:preGo,closeBeforeEnd:true,
    live:() => {readyChecks++;return false;}}),{...cancelled,commandSucceeded:false});
  assert.equal(readyChecks,1);
  assert.equal(preGo.failure(new Error('inert drain error')).executed,false);

  let goAttempts = 0;
  const postGo = installedCommitCommandObservation(() => { goAttempts++; });
  const interrupted = {cancelled:true,terminationConfirmed:false,executed:false,exitCode:-1};
  const uncertain = await observeApplySocket(interrupted,{observation:postGo,closeBeforeEnd:true,failGoWrite:true});
  assert.equal(goAttempts,1);
  assert.deepEqual(uncertain,{...interrupted,executed:true,commandSucceeded:false,receiptMissing:true,retryable:false});
  const unknown = postGo.failure(Object.assign(new Error('inert outer I/O error'),{executed:false}));
  assert.deepEqual([unknown.code,unknown.executed,unknown.receiptMissing,unknown.retryable],
    ['PUBLISH_COMMIT_OUTCOME_UNKNOWN',true,true,false]);

  const refused = installedCommitCommandObservation();
  await assert.rejects(observeApplySocket({executed:true,exitCode:0,terminationConfirmed:true},
    {observation:refused,frames:[{ok:false,errorCode:'PUBLISH_COMMIT_STALE'}]}),error => {
    const known = refused.failure(error);
    assert.deepEqual([known.code,known.executed,known.retryable],['PUBLISH_COMMIT_STALE',false,false]);
    return true;
  });
});

test('Push withholds Go on a changed remote or abort and does not replay a lost receipt', {
  skip:process.platform !== 'linux',timeout:10000
}, async () => {
  const interrupted = {cancelled:true,terminationConfirmed:true,executed:false,exitCode:-1};
  let attempted = 0;
  for (const outcome of ['remote-changed','cancelled']) {
    let checked = 0, live = true;
    const observation = installedPushCommandObservation(() => { attempted++; }, async signal => {
      assert(signal instanceof AbortSignal);
      checked++;
      if (outcome === 'remote-changed') throw new Error('inert mismatch');
      live = false;
    });
    assert.deepEqual(await observeApplySocket(interrupted,{
      observation,role:'authenticated-http',live:() => live,closeBeforeEnd:true
    }),{...interrupted,commandSucceeded:false});
    assert.equal(checked,1);
    assert.equal(attempted,0);
  }
  const lost = installedPushCommandObservation(() => {
    assert.equal(attempted,0);
    attempted++;
  }, async () => {});
  assert.deepEqual(await observeApplySocket(interrupted,{
    observation:lost,role:'authenticated-http',closeBeforeEnd:true,failGoWrite:true
  }),{...interrupted,executed:true,commandSucceeded:false,receiptMissing:true,retryable:false});
  assert.equal(attempted,1);
});

test('sealed Edit phases accept the selected linked tree only, and never accept a stale path or receipt', {
  skip:process.platform !== 'linux' || !fs.existsSync(GIT)
}, async () => {
  await runFixture(async ({env,linked,primary,target}) => {
    const calls = [];
    const phases = installedEditPatchPhases(linked,() => {},async (action,input,receipt,targets) => {
      assert.equal(input,patch);
      assert.deepEqual(receipt,{inputBytes:Buffer.byteLength(patch),inputSha256:createHash('sha256').update(patch).digest('hex')});
      calls.push(action);
      const check = action === 'edit-patch-check';
      assert.equal(check,!targets);
      const args = check ? ['apply','--check','--numstat','-z','--summary','--recount','-'] : ['apply','-'];
      const result = spawnSync(GIT,['-c','core.hooksPath=/dev/null','-c','core.fsmonitor=false',...args],{
        env,cwd:linked,input,timeout:5000,encoding:'utf8'});
      return {executed:true,exitCode:result.status, stdout:result.stdout, commandSucceeded:result.status === 0,terminationConfirmed:true};
    });
    const first = phases;
    assert.equal((await first.check(patch,1000,4096)).stdout,'1\t1\ttarget.txt\0');
    assert.equal(fs.readFileSync(target,'utf8'),'before\n');
    await assert.rejects(first.check(patch,1000,4096),{code:'EDIT_PATCH_STALE'});
    const stale = first.prepare(['target.txt']);
    fs.writeFileSync(target,'other!\n');
    await assert.rejects(first.apply(stale,1000),{code:'EDIT_PATCH_STALE',executed:false});
    assert.deepEqual(calls,['edit-patch-check']);
    assert.equal(fs.readFileSync(target,'utf8'),'other!\n');

    fs.writeFileSync(target,'before\n');
    const second = installedEditPatchPhases(linked,() => {},async (action,input,receipt,targets) => {
      calls.push(action);
      const check = action === 'edit-patch-check';
      const args = check ? ['apply','--check','--numstat','-z','--summary','--recount','-'] : ['apply','-'];
      const result = spawnSync(GIT,['-c','core.hooksPath=/dev/null',...args],
        {env,cwd:linked,input,encoding:'utf8',timeout:5000});
      assert.equal(receipt.inputBytes,Buffer.byteLength(input));
      if (!check) assert.equal(targets.paths[0],'target.txt');
      return {executed:true,exitCode:result.status, commandSucceeded:result.status === 0,terminationConfirmed:true};
    });
    await second.check(patch,1000,4096);
    assert.throws(() => second.prepare(['../target.txt']),{code:'EDIT_PATCH_STALE'});
    const targets = second.prepare(['target.txt']);
    await assert.rejects(second.apply({...targets},1000),{code:'EDIT_PATCH_STALE'});
    const applied = await second.apply(targets,1000);
    assert.equal(applied.exitCode,0);
    await assert.rejects(second.apply(targets,1000),{code:'EDIT_PATCH_STALE'});
    assert.equal(fs.readFileSync(target,'utf8'),'after\n');
    assert.equal(fs.readFileSync(path.join(primary,'target.txt'),'utf8'),'before\n');
    assert.deepEqual(calls,['edit-patch-check','edit-patch-check','edit-patch-apply']);
  });
});

test('a lost or cancelled check cannot supply any apply authority', async () => {
  for (const invalid of [
    {exitCode:0,receiptMissing:true},
    {exitCode:0,cancelled:true},
    {exitCode:0,timedOut:true},
    {exitCode:0,stdoutTruncated:true},
    {exitCode:0,terminationConfirmed:false},
    {exitCode:1}
  ]) {
    const phases = installedEditPatchPhases('/unused',() => {},async (action) => {
      assert.equal(action,'edit-patch-check');
      return {executed:true,commandSucceeded:true,terminationConfirmed:true,...invalid};
    });
    await assert.rejects(phases.check(patch,1000,1));
    assert.throws(() => phases.prepare(['must-not-open.txt']),{code:'EDIT_PATCH_STALE'});
  }
});

test('ordinary patch-result bridge never reports a zero-exit unconfirmed dry run as a success', {
  skip:process.platform !== 'linux' || !fs.existsSync(GIT)
}, async () => {
  await runFixture(async ({linked,target}) => {
    const workspace = {alias:'fixture',path:linked};
    const confirmed = {executed:true,exitCode:0,commandSucceeded:true,terminationConfirmed:true,
      stdout:'1\t1\ttarget.txt\0'};
    for (const wrong of [
      {receiptMissing:true}, {terminationConfirmed:false}, {outputFinalizationTimedOut:true},
      {forcedTermination:true}, {cancelled:true}, {timedOut:true}
    ]) {
      const args = {updateText:patch,dryRun:true};
      const handle = prepareInstalledEditPatch(workspace,{},args,patch);
      await assert.rejects(relaiApplyPatch(workspace,{},args,{},handle,() => {},{
        check:async () => ({...confirmed,...wrong}),
        prepare:() => assert.fail('unconfirmed inspection cannot prepare a write')
      }),{code:'EDIT_PATCH_CHECK_UNCONFIRMED',executed:false});
    }
    const args = {updateText:patch,dryRun:true};
    const handle = prepareInstalledEditPatch(workspace,{},args,patch);
    const plan = await relaiApplyPatch(workspace,{},args,{},handle,() => {},{check:async () => confirmed});
    assert.deepEqual([plan.ok,plan.operation,plan.changedFiles,plan.touchedPaths],
      [true,'applyPatch:dryRun',[],['target.txt']]);
    assert.equal(fs.readFileSync(target,'utf8'),'before\n');

    let attempts = 0;
    const writeArgs = {updateText:patch,runChecks:true,returnDiff:true};
    const writeHandle = prepareInstalledEditPatch(workspace,{},writeArgs,patch);
    const uncertain = await relaiApplyPatch(workspace,{},writeArgs,{},writeHandle,() => {},{
      check:async () => confirmed,
      prepare:labels => {assert.deepEqual(labels,['target.txt']);return 'inert-pinned-target';},
      apply:async () => {
        attempts++;
        return observeApplySocket({executed:true,exitCode:-1,timedOut:true,terminationConfirmed:false});
      }
    });
    assert.equal(attempts,1);
    assert.deepEqual([uncertain.ok,uncertain.mutationEffect,uncertain.changedFiles,uncertain.possibleChangedFiles],
      [false,'unknown',[],['target.txt']]);
    assert(!Object.hasOwn(uncertain,'diff') && !Object.hasOwn(uncertain,'verify'));
  });
});

test('trusted stock Git allowlists are opt-in and keep protected Git config plus runtime keys', {
  skip:process.platform !== 'linux' || !fs.existsSync(GIT)
}, async () => {
  await runFixture(async ({env,linked}) => {
    const global = path.join(env.HOME,'explicit.gitconfig'), defaultConfig = path.join(env.HOME,'.gitconfig');
    fs.writeFileSync(global,'[fixture]\n\tvalue = explicitly-allowed\n');
    fs.writeFileSync(defaultConfig,'[fixture]\n\tvalue = default-only\n');
    const source = {...env,GIT_CONFIG_GLOBAL:global,XDG_CONFIG_HOME:path.join(env.HOME,'config'),
      RELAI_TRUSTED_FIXTURE:'permitted',NO_ACCESS_FIXTURE:'not allowed',NODE_OPTIONS:'not inherited',
      GIT_EXEC_PATH:'/usr/lib/git-core',TMPDIR:env.HOME};
    const explicit = makeProcessEnvironment(undefined,{source,allow:['GIT_CONFIG_GLOBAL','RELAI_TRUSTED_FIXTURE','NODE_OPTIONS'],
      pathAppend:[path.join(env.HOME,'trusted-extension-bin')]});
    const stock = makeProcessEnvironment(undefined,{source});
    const value = childEnv => execFileSync(GIT,['config','--global','--get','fixture.value'],
      {cwd:linked,env:childEnv,timeout:5000,encoding:'utf8'}).trim();
    assert.equal(value(explicit),'explicitly-allowed');
    assert.equal(value(stock),'default-only');
    assert.deepEqual([explicit.GIT_EXEC_PATH,explicit.TMPDIR,explicit.REL_AI_MCP,explicit.RELAI_TRUSTED_FIXTURE],
      ['/usr/lib/git-core',env.HOME,'1','permitted']);
    assert(explicit.PATH.endsWith('/trusted-extension-bin'));
    assert(!Object.hasOwn(explicit,'NO_ACCESS_FIXTURE') && !Object.hasOwn(explicit,'NODE_OPTIONS')
      && !Object.hasOwn(explicit,'XDG_CONFIG_HOME') && !Object.hasOwn(stock,'GIT_CONFIG_GLOBAL'));
  });
});

test('many supported long paths use private stdin and do not widen ordinary Edit or Exec frames', {
  skip:process.platform !== 'linux' || !fs.existsSync(GIT)
}, async t => {
  await runFixture(async ({env,linked}) => {
    const paths = Array.from({length:3000},(_,index) =>
      'fixture/' + 'a'.repeat(190) + '/' + 'b'.repeat(180) + '/' + index.toString().padStart(4,'0') + '.txt');
    const input = paths.map(label => 'diff --git a/' + label + ' b/' + label
      + '\nnew file mode 100644\n--- /dev/null\n+++ b/' + label + '\n@@ -0,0 +1 @@\n+fixture\n').join('');
    const proof = spawnSync(GIT,['apply','--check','--numstat','-z','--summary','--recount','-'],
      {cwd:linked,env,input,maxBuffer:8*1024*1024,timeout:8000});
    assert.equal(proof.status,0,proof.stderr.toString().slice(0,512));
    assert(!fs.existsSync(path.join(linked,'fixture')));
    assert(Buffer.byteLength(input) < 50*1024*1024);
    assert(proof.stdout.length < 8*1024*1024);
    const stamp = 'a'.repeat(64), {bytes,descriptor} = encodeEditPatchTargets({paths,stamp});
    assert(Buffer.byteLength(JSON.stringify({paths,stamp})) > 1024*1024);
    assert.equal(Buffer.byteLength(bytes),descriptor.targetBytes);
    assert.deepEqual(bytes.split('\0').slice(0,-1),paths);

    const principal = createStdioPrincipal();
    bindInstalledStdioPrincipal(principal);
    const envelope = args => installedActionEnvelope(principal,{method:'tools/call',tool:'relai_edit',arguments:args});
    const wire = envelope({action:'edit-patch-apply',workspace:'fixture',targets:descriptor,
      inputBytes:Buffer.byteLength(input),inputSha256:createHash('sha256').update(input).digest('hex')});
    assert(wire && wire.bytes.length < 1024);
    t.diagnostic(JSON.stringify({paths:paths.length,patchBytes:Buffer.byteLength(input),
      gitInspectionBytes:proof.stdout.length,formerPathsJsonBytes:Buffer.byteLength(JSON.stringify({paths,stamp})),
      currentTargetStreamBytes:descriptor.targetBytes,currentEnvelopeBytes:wire.bytes.length}));
    assert.equal(envelope({action:'edit-patch-apply',workspace:'fixture',targets:{paths,stamp}}),null);
    assert.equal(envelope({updateText:input,workspace:'fixture'}),null);
    assert.equal(installedActionEnvelope(principal,{method:'tools/call',tool:'relai_exec',
      arguments:{executable:'git',argv:['x'.repeat(33*1024*1024)]}}),null);
  });
});

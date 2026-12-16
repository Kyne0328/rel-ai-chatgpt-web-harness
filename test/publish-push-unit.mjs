// Stock parity for the source-only handler, on an entirely local repository.
// This is not an installed Rust dispatch witness.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { relaiGitPush } from '../src/repo/gitOps.ts';
import { withLocalPublishRemote } from './helpers/installed-publish-push.mjs';

const home = fs.mkdtempSync(path.join(os.tmpdir(),'relai-push-source-'));
const project = path.join(home,'project'), stateDir = path.join(home,'state');
fs.mkdirSync(project);
fs.mkdirSync(stateDir);
const git = (...args) => {
  const result = spawnSync('/usr/bin/git',args,{cwd:project,encoding:'utf8',timeout:10_000,maxBuffer:65536,
    env:{HOME:home,PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_GLOBAL:'/dev/null',GIT_CONFIG_NOSYSTEM:'1'}});
  assert.equal(result.status,0,'could not initialize the disposable Push repository');
};
try {
  git('init','--template=','--initial-branch=main');
  fs.writeFileSync(path.join(project,'fixture.txt'),'Local synthetic Push fixture.\n');
  git('add','fixture.txt');
  git('-c','user.name=Publish Fixture','-c','user.email=fixture@example.invalid',
    'commit','--no-gpg-sign','-m','Fixture');
  await withLocalPublishRemote(project,async fixture => {
    const workspace = {alias:'fixture',path:project}, config = {stateDir};
    const opts = {remote:fixture.remote,branch:fixture.branch,setUpstream:true};
    await assert.rejects(relaiGitPush(workspace,config,{...opts,branch:':main'}),/branch name, not a refspec/);
    await assert.rejects(relaiGitPush(workspace,config,{...opts,remote:'absent'}),/not configured/);
    const signal = AbortSignal.abort(new Error('disposed before publish'));
    await assert.rejects(relaiGitPush(workspace,config,opts,{signal}),/disposed before publish/);
    fixture.unpushed();
    const dry = await relaiGitPush(workspace,config,{dryRun:true,setUpstream:true});
    assert.deepEqual([dry.ok,dry.remote,dry.branch,dry.push.exitCode],[true,'origin','main',0]);
    fixture.unpushed();
    const published = await relaiGitPush(workspace,config,opts);
    assert.deepEqual([published.ok,published.remote,published.branch,published.push.exitCode],
      [true,fixture.remote,fixture.branch,0]);
    assert.equal(fixture.remoteHead(),fixture.localHead + ' refs/heads/' + fixture.branch);
    assert.equal(fixture.upstream(),fixture.remote);
  });
  console.log('Stock Push: bare-local default dry run, explicit branch/upstream, scope/refspec and cancellation passed.');
} finally { fs.rmSync(home,{recursive:true,force:true}); }

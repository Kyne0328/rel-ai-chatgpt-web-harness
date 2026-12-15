// Only writes an explicitly granted synthetic fixture under the throwaway prefix's profile.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

const workspace = 'edit-fixture', file = 'owned-edit.txt';
const source = '🦊 aaaaa\r\n' + 'aa\r\n'.repeat(9);
const updated = '🦊 aaZXa\r\n' + 'aa\r\n'.repeat(9);
const sha = text => createHash('sha256').update(text).digest('hex');

export async function installedExactReplace({ rpc, peer, nativeBegin = false, repo, other, home, otherLaunches, nativeLaunches }) {
  assert.equal(path.basename(repo),workspace);
  assert.deepEqual(fs.readdirSync(repo),[]);
  const init = spawnSync('/usr/bin/git',['init','--initial-branch=main','--template='],{
    cwd:repo,env:{PATH:'/usr/bin:/bin',LC_ALL:'C',HOME:home,GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null'},
    maxBuffer:65536,timeout:10000});
  assert.equal(init.status,0,'could not initialize disposable Edit fixture');
  const target = path.join(repo,file), deniedTarget = path.join(other,file);
  assert(!fs.existsSync(deniedTarget));
  fs.writeFileSync(target,source,{flag:'wx',mode:0o600});
  const bytes = text => assert.deepEqual(fs.readFileSync(target),Buffer.from(text));
  const issuerBefore = nativeLaunches.length;
  let serial = 700;
  const call = (name,args) => rpc(++serial,'tools/call',{name,arguments:{workspace,...args}});
  const result = reply => {
    assert.equal(reply.result?.isError,false,JSON.stringify(reply.result?.structuredContent?.error ?? reply.error ?? reply));
    const body = reply.result.structuredContent;
    assert.equal(body.ok,true);
    return body;
  };
  const launchDeltas = [], dispatches = [];
  const observe = async (name,args) => {
    const before = otherLaunches.length;
    const n = peer?.launches.length, start = peer?.stage2Frames.length;
    const reply = await call(name,args);
    if (peer && name === 'relai_edit') {
      const body = reply.result?.structuredContent;
      assert.deepEqual(peer.launches.slice(n),body?.errorCode === 'TASK_OWNERSHIP_MISMATCH' ? [] : ['canonical']);
      if (reply.result?.isError) assert.equal(peer.stage2Frames.length,start);
      else dispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,start,{
        transport:'stdio',label:'public exact Edit',routedBinding:'relai_edit:default',correlations:peer.stage2Correlations
      }));
    }
    launchDeltas.push(otherLaunches.slice(before));
    return reply;
  };
  const { work_id } = result(await observe('relai_work',{action:'begin',mode:'normal',bootstrap:'none',
    title:'Exact Edit fixture',objective:'Replace the second synthetic marker only.'}));
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  assert.deepEqual(nativeLaunches.slice(issuerBefore),nativeBegin ? [true] : []);
  const nativeBefore = nativeLaunches.length;
  const common = {work_id,path:file,oldText:'aa',newText:'ZX',expectedSha256:sha(source)};
  const ambiguous = await observe('relai_edit',common);
  assert.equal(ambiguous.result?.isError,true);
  const error = ambiguous.result.structuredContent;
  assert.equal(error.errorCode,'EDIT_CONTEXT_MISMATCH');
  const details = error.errorDetails;
  assert.deepEqual(details.matchLines,[1,1,2,3,4,5,6,7]);
  assert.equal(details.candidateCount,11);
  assert.equal(details.currentSha256,sha(source));
  assert.equal(details.candidateContexts.length,8);
  bytes(source);

  const verify = (body,dryRun) => {
    assert.equal(body.work_id,work_id);
    assert.equal(body.workspace,workspace);
    assert.equal(body.path,file);
    assert.equal(body.plannerPath,'replace');
    assert.equal(body.oldSha256,sha(source)); assert.equal(body.newSha256,sha(updated));
    assert.equal(body.changed,true); assert.equal(body.dryRun,dryRun);
    assert.equal(body.mutationEffect,dryRun ? 'none' : 'applied');
    assert.deepEqual(body.changedFiles,dryRun ? [] : [file]);
    assert.deepEqual(body.replacements,[{index:1,matchesBefore:11,occurrence:2,oldBytes:2,newBytes:2,changed:true}]);
    if (!dryRun) assert.equal(body.verified,true);
  };
  verify(result(await observe('relai_edit',{...common,occurrence:2,dryRun:true})),true);
  bytes(source);
  verify(result(await observe('relai_edit',{...common,occurrence:2})),false);
  bytes(updated);

  const denied = await observe('relai_edit',{...common,workspace:'process-other',occurrence:2});
  assert.equal(denied.result?.isError,true);
  assert.equal(denied.result.structuredContent?.errorCode,'TASK_OWNERSHIP_MISMATCH');
  assert(!fs.existsSync(deniedTarget));
  bytes(updated);
  assert.deepEqual(nativeLaunches.slice(nativeBefore),peer ? [true,true,true] : [],
    'only canonical Edit owners may accompany in-process exact replacement');
  assert.equal(dispatches.length,peer ? 2 : 0);
  assert.deepEqual(launchDeltas,[[],Array(3).fill('/usr/bin/git'),[],[],[]],
    'only the original first-edit Git ownership observations may spawn');
  return {dispatches,cases:5,firstEight:true,nonoverlapDryRun:true,ownedWriteVerified:true,wrongWorkspaceDenied:true,
    existingGitLaunches:launchDeltas.map(files=>files.length)};
}

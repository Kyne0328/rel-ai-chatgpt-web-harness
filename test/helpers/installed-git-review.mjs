// Reuse the installed launcher's private fixture, not a user's local repository.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

const workspace = 'review-fixture';
const fakeValue = 'synthetic-redaction-canary';
const short = 'ordinary-review.txt', empty = 'empty-review.txt', binary = 'binary-review.dat';
const marker = limit => `\n[rel-ai-mcp diff truncated at ${limit} bytes]`;
const header = name => `\ndiff --git a/${name} b/${name}\nnew file mode 100644\n`;
const hunk = (name, lines) => `--- /dev/null\n+++ b/${name}\n@@ -0,0 +1,${lines.length} @@\n` + lines.map(line => `+${line}\n`).join('');
const sha = (diff, sensitiveReview) => createHash('sha256').update(diff).update(JSON.stringify(sensitiveReview)).digest('hex');
const gitOnly = (launches, start) => {
  const actual = launches.slice(start);
  assert(actual.length > 0 && actual.every(file => file === '/usr/bin/git'),
    `Git review should spawn only its existing Git observation process: ${JSON.stringify(actual)}`);
};

export async function installedGitReview({ rpc, repo, home, otherLaunches, nativeLaunches, peer }) {
  assert.equal(path.basename(repo),workspace);
  assert.deepEqual(fs.readdirSync(repo),[]);
  const init = spawnSync('/usr/bin/git',['init','--initial-branch=main','--template='],{
    cwd:repo,env:{PATH:'/usr/bin:/bin',LC_ALL:'C',HOME:home,GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null'},
    maxBuffer:65536,timeout:10000});
  assert.equal(init.status,0,'could not initialize disposable Git review fixture');
  const tracks = new Map([
    [short,Buffer.from('café 雪\r\nsecond line\r\n')],
    [empty,Buffer.alloc(0)],[binary,Buffer.from([65,0,66])],
    ['.env',Buffer.from(`API_KEY=${fakeValue}\n`)]
  ]);
  for (const [name,bytes] of tracks) fs.writeFileSync(path.join(repo,name),bytes,{flag:'wx',mode:0o600});

  let serial = 500;
  const call = args => rpc(++serial,'tools/call',{name:'relai_changes',
    arguments:{action:'diff',workspace,scope:'workspace',...args}});
  const nativeBefore = nativeLaunches.length;
  const dispatches = [];
  const good = async args => {
    const before = otherLaunches.length;
    const start = peer?.stage2Frames.length, owner = peer?.launches.length;
    const response = await call(args);
    if (peer) {
      dispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,start,{
        transport:'stdio',label:'public untracked Diff',routedBinding:'relai_changes:diff',
        correlations:peer.stage2Correlations
      }));
      assert.deepEqual(peer.launches.slice(owner),['canonical']);
    }
    assert.equal(response.result?.isError,false,JSON.stringify(response.result?.structuredContent?.error ?? response.error ?? response));
    const body = response.result.structuredContent;
    assert.equal(body.ok,true); assert.equal(body.workspace,workspace);
    assert.equal(body.reviewScope,'workspace');
    assert.equal(body.untrackedReadOmitted,false); assert.equal(body.sensitiveValuesReturned,false);
    assert.doesNotMatch(JSON.stringify(response),new RegExp(fakeValue));
    gitOnly(otherLaunches,before);
    return body;
  };
  const plain = await good({redactSensitive:true});
  // Stock renders sorted paths and preserves the empty hunk's final LF.
  const golden = header(binary) + `Binary files /dev/null and b/${binary} differ\n`
    + header(empty) + hunk(empty,[]) + header(short) + hunk(short,['café 雪','second line']);
  const sensitive = [{path:'.env',classification:'environment',status:'modified',availability:'available',
    beforeAvailability:'absent',afterAvailability:'available',addedKeys:['API_KEY'],removedKeys:[],changedKeys:[],
    malformedLinesBefore:[],malformedLinesAfter:[],valuesReturned:false}];
  assert.deepEqual(plain.reviewedFiles,['.env',binary,empty,short]);
  assert.equal(plain.diff,golden); assert.equal(plain.diffTruncated,false);
  assert.deepEqual(plain.sensitiveReview,sensitive);
  assert.equal(plain.reviewHash,sha(golden,sensitive));

  // A long, admitted path exhausts the prefix budget before file I/O. The
  // inner integer clip still contributes to the historical review hash; final
  // display clips again using the exact public decimal label.
  const long = 'p'.repeat(226) + '/' + 'q'.repeat(226) + '.txt';
  fs.mkdirSync(path.dirname(path.join(repo,long)));
  tracks.set(long,Buffer.from('not returned in the bounded prefix\n'));
  fs.writeFileSync(path.join(repo,long),tracks.get(long),{flag:'wx',mode:0o600});
  const capped = await good({path:long,maxBytes:1000.5});
  const preClip = header(long) + hunk(long,[]) + '[rel-ai-mcp untracked diff truncated: bounded file prefix only]\n';
  const prefix = preClip.slice(0,1000); // All ASCII in this synthetic fixture.
  assert.deepEqual(capped.reviewedFiles,[long]); assert.equal(capped.diffTruncated,true);
  assert.equal(capped.diff,prefix+marker(1000.5));
  assert.deepEqual(capped.sensitiveReview,[]);
  assert.equal(capped.reviewHash,sha(prefix+marker(1000),[]));
  assert.notEqual(capped.reviewHash,sha(capped.diff,[]),'display cap must not change the historical review hash');

  for (const args of [{workspace:'not-a-configured-review-workspace'},{path:'../process-other/escape.txt'},{path:'.env'}]) {
    const start = otherLaunches.length;
    const frames = peer?.stage2Frames.length, owner = peer?.launches.length;
    const denied = await call(args);
    if (peer) {
      assert.equal(peer.stage2Frames.length,frames);
      assert.deepEqual(peer.launches.slice(owner),args.path ? ['canonical'] : []);
    }
    assert(denied.error || denied.result?.isError === true,'a wrong workspace/path/secret scope was accepted');
    assert.equal(denied.result?.structuredContent?.diff,undefined);
    assert.doesNotMatch(JSON.stringify(denied),new RegExp(fakeValue));
    assert.deepEqual(otherLaunches.slice(start),[],'a denied path reached Git');
  }
  assert.equal(nativeLaunches.length,nativeBefore+(peer ? 4 : 0),'unexpected Diff owner dispatch count');
  for (const [name,bytes] of tracks) assert.deepEqual(fs.readFileSync(path.join(repo,name)),bytes);
  return { cases:5, textEmptyBinary:true, redactedValues:true, preDisplayHash:true, scopeDenied:true,
    ...(peer && {dispatches}) };
}

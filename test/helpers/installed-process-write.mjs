// Exercise the existing live process manager only through public tools/call.
// The sole guest is a disposable, shell-free cat; the Work is issued by the
// same installed service and the same principal that owns each request.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

export async function checkInstalledProcessWrite({workspace, work_id, state, peer, transport, request,
  serviceSha256, releaseArtifactSha256}) {
  assert(work_id);
  const launch = await request({workspace,work_id,action:'start',executable:'/usr/bin/cat',kind:'interactive',
    lifecycle:'task',purpose:'Verify live installed process input',startupWaitMs:300,reuseExisting:false});
  assert.equal(launch?.isError,false,launch?.structuredContent?.error);
  const guest = launch.structuredContent;
  const {processId} = guest;
  assert.match(processId,/^proc_[\w-]{20,160}$/);
  const log = path.join(state,'processes',processId,'stdout.log');
  const writes = [], reads = [];
  const receipt = {serviceSha256,releaseArtifactSha256,dispatches:writes,readDispatches:reads};
  const text = ['managed λ\n','second managed line\n'];
  const expected = Buffer.from(text.join(''));
  const observe = async (args,frames) => {
    const before = peer.launches.length, start = peer.stage2Frames.length;
    const reply = await request({processId,...args});
    assert.equal(reply?.isError,false,reply?.structuredContent?.error);
    frames.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,start,{
      transport,label:'live Process ' + args.action,routedBinding:'relai_process:' + args.action,
      correlations:peer.stage2Correlations
    }));
    assert.deepEqual(peer.launches.slice(before),['canonical'],'unexpected live process action owner');
    return reply.structuredContent;
  };
  const close = async () => {
    const reply = await request({workspace,work_id,processId,action:'stop'});
    assert.equal(reply?.isError,false,reply?.structuredContent?.error);
    assert.equal(reply.structuredContent.status,'stopped');
    assert.equal(reply.structuredContent.terminationConfirmed,true);
    // No input was retried or delivered during the withheld-owner request.
    if (receipt.canonicalUnavailable) {
      assert.deepEqual(fs.readFileSync(log),expected);
      receipt.onlyAcknowledgedBytes = true;
    }
  };
  try {
    assert.equal(guest.status,'running');
    assert.equal(guest.workSessionId,work_id);
    for (const [scope,input] of [[{workspace},text[0]],[{work_id},text[1]]]) {
      const written = await observe({action:'write',...scope,input},writes);
      assert.equal(written.ok,true);
      assert.equal(written.processId,processId);
      assert.equal(written.status,'running');
      assert.equal(written.acceptedBytes,Buffer.byteLength(input));
      for (const key of ['input','resized','principalKey','revision','handle','command','stdoutPath'])
        assert(!Object.hasOwn(written,key),'Process Write disclosed ' + key);
    }
    // A pipe acknowledgment is not a consumption receipt. Await the real
    // guest's output, then verify bytes through a separately witnessed Read.
    const end = Date.now() + 5000;
    while ((fs.statSync(log,{throwIfNoEntry:false})?.size ?? 0) < expected.length && Date.now() < end) await delay(10);
    const read = await observe({action:'read',workspace},reads);
    assert.equal(read.stdout.totalBytes,expected.length);
    assert.deepEqual(Buffer.from(read.stdout.text),expected);
    receipt.liveReadback = true;
    const verifyLoss = async () => {
      const before = [peer.launches.length,peer.stage2Frames.length];
      const denied = await request({workspace,processId,action:'write',input:'must not reach cat\n'});
      assert.equal(denied?.isError,true);
      assert.equal(denied.structuredContent.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      assert.equal(denied.structuredContent.acceptedBytes,undefined);
      assert(!JSON.stringify(denied).includes('must not reach cat'));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      receipt.canonicalUnavailable = true;
    };
    return {receipt,verifyLoss,close};
  } catch (error) {
    await close();
    throw error;
  }
}

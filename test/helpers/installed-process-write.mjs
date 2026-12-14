// Exercise the existing live process manager only through public tools/call.
// Both guests are disposable, shell-free cats. The Work is issued by the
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
  // Stop this exact writer before the withheld-binary rename invalidates
  // the service's startup pin. Its duplicate must not invoke termination.
  const stopReceipt = {serviceSha256,releaseArtifactSha256,dispatches:[]};
  const verifyStop = async () => {
    const first = await observe({action:'stop',work_id,graceMs:1000},stopReceipt.dispatches);
    assert.equal(first.duplicate,false);
    const duplicate = await observe({action:'stop',workspace},stopReceipt.dispatches);
    assert.equal(duplicate.duplicate,true);
    for (const stopped of [first,duplicate]) {
      assert.equal(stopped.processId,processId);
      assert.equal(stopped.workspace,workspace);
      assert.equal(stopped.workSessionId,work_id);
      assert.equal(stopped.status,'stopped');
      assert.equal(stopped.terminationConfirmed,true);
      assert.equal(stopped.metadataRevision,first.metadataRevision);
      assert(stopped.metadataRevision);
      for (const key of ['principalKey','revision','handle','stdoutPath','canArchiveRecovery'])
        assert(!Object.hasOwn(stopped,key),'Process Stop disclosed ' + key);
      assert.equal(stopped.stdoutTail,expected.toString());
      assert.equal(stopped.stderrTail,'');
      assert.equal(stopped.stdoutBytes,expected.length);
    }
    assert.deepEqual(fs.readFileSync(log),expected);
    stopReceipt.terminalTail = true;
    stopReceipt.idempotent = true;
  };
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
  await verifyStop();

  // Withholding by rename permanently changes the executable's ctime. A
  // second live guest makes both loss controls meaningful without attempting
  // to re-pin the owner or invoking any more actions after the negative.
  const seed = 'owner-loss control\n';
  const negative = await request({workspace,work_id,action:'start',executable:'/usr/bin/cat',kind:'interactive',
    lifecycle:'task',purpose:'Verify live installed process owner loss',startupWaitMs:300,
    reuseExisting:false,input:seed});
  assert.equal(negative?.isError,false,negative?.structuredContent?.error);
  const control = negative.structuredContent;
  assert.match(control.processId,/^proc_[\w-]{20,160}$/);
  assert.notEqual(control.processId,processId);
  assert.equal(control.status,'running');
  assert.equal(control.workSessionId,work_id);
  const dir = path.join(state,'processes',control.processId);
  const controlLog = path.join(dir,'stdout.log');
  const checkControl = status => {
    const record = JSON.parse(fs.readFileSync(path.join(dir,'metadata.json'),'utf8'));
    assert.equal(record.processId,control.processId);
    assert.equal(record.workSessionId,work_id);
    assert.equal(record.workspaceId,workspace);
    assert.equal(record.status,status);
    if (status === 'stopped') {
      assert.equal(record.terminationConfirmed,true);
      assert.equal(record.rootExitConfirmed,true);
    }
    assert.deepEqual(fs.readFileSync(controlLog),Buffer.from(seed));
  };
  const available = Date.now() + 5000;
  while ((fs.statSync(controlLog,{throwIfNoEntry:false})?.size ?? 0) < Buffer.byteLength(seed)
    && Date.now() < available) await delay(10);
  checkControl('running');
  const verifyLoss = async () => {
    const before = [peer.launches.length,peer.stage2Frames.length];
    checkControl('running');
    const denied = await request({workspace,processId:control.processId,action:'write',input:'must not reach cat\n'});
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.equal(denied.structuredContent.acceptedBytes,undefined);
    assert(!JSON.stringify(denied).includes('must not reach cat'));
    assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
    receipt.canonicalUnavailable = true;
    const noStop = await request({workspace,processId:control.processId,action:'stop'});
    assert.equal(noStop?.isError,true);
    assert.equal(noStop.structuredContent.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['duplicate','stdoutTail','stderrTail','terminationConfirmed','metadataRevision'])
      assert(!Object.hasOwn(noStop.structuredContent,key),'withheld Stop returned ' + key);
    assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
    checkControl('running');
    stopReceipt.canonicalUnavailable = true;
  };
  // Only the normal service shutdown may stop this control. Draining it
  // first also proves no denied bytes were delayed or delivered on close.
  const verifyShutdown = () => {
    assert(receipt.canonicalUnavailable && stopReceipt.canonicalUnavailable);
    checkControl('stopped');
    assert.deepEqual(fs.readFileSync(log),expected);
    receipt.onlyAcknowledgedBytes = true;
    stopReceipt.liveControlUnchanged = true;
  };
  return {receipt,stopReceipt,verifyLoss,verifyShutdown};
}

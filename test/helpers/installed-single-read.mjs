// Default installed stdio, synthetic files only. A file's raw size/hash are
// independent of the size of its lossy UTF-8 display and editing guidance.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';

const sha = bytes => createHash('sha256').update(bytes).digest('hex');
export async function checkInstalledSingleRead(options) {
  return withInstalledReadFixture(options, 'single', async ({workspace,project,open}) => {
    const invalid = 'expanded.txt', binary = 'early.txt', late = 'late.txt';
    const rows = new Map([
      [invalid, Buffer.concat([Buffer.from('start\n'), Buffer.alloc(8*1024, 0xff), Buffer.from('\r\nend')])],
      [binary, Buffer.from('skip\0me')], [late, Buffer.concat([Buffer.alloc(8000,0x61), Buffer.from('\0accepted\n')])]
    ]);
    for (const [name,bytes] of rows) fs.writeFileSync(path.join(project,name),bytes,{mode:0o600,flag:'wx'});
    const owner = open(), dispatches = [];
    assert((await owner.call('server/discover')).result?.capabilities?.tools);
    const read = async (label, args = {}) => {
      const before = owner.launches.length;
      const reply = await owner.call('tools/call', {name:'relai_read',arguments:{workspace,paths:[label],...args}});
      dispatches.push(owner.launches.slice(before));
      return reply.result;
    };
    const full = await read(invalid), rejected = await read(binary), ended = await read(late,{guidanceMode:'none'});
    const expectedError = 'None of the requested paths could be read. 1 path(s) were skipped.';
    // Report where an older package disagrees without printing entire file contents.
    assert.deepEqual([full?.isError,rejected?.structuredContent?.error,ended?.isError],
      [false,expectedError,false], 'released Read semantics: invalid UTF-8 text, early binary skip, late NUL text');
    for (const [result,label,count] of [[full,invalid,3],[ended,late,2]]) {
      const data = result.structuredContent;
      assert.deepEqual([data.ok,data.workspace,data.items.length,data.skipped,data.requestedCount,data.returnedCount,
        data.partial,data.truncated], [true,workspace,1,[],1,1,undefined,undefined]);
      const bytes = rows.get(label), expected = bytes.toString('utf8'), {content,writeGuidance,...receipt} = data.items[0];
      assert.equal(content === expected, true, 'default untruncated decoded content mismatch');
      assert.deepEqual(receipt, {type:'file',path:label,sha256:sha(bytes),bytes:bytes.length,
        returnedBytes:Buffer.byteLength(expected),lineCount:count,truncated:false});
      if (label === invalid) {
        assert(Buffer.byteLength(content) > 16*1024 && bytes.length < 16*1024);
        assert.equal(writeGuidance?.recommendedMode,'exact-replace');
        assert.deepEqual(writeGuidance.fileShape,{bytes:Buffer.byteLength(expected),lineCount:count,extension:'.txt',interpolationMarkers:0});
        assert.deepEqual(writeGuidance.reasons,[`file is ${Buffer.byteLength(expected)} bytes`]);
        assert.equal(writeGuidance.wholeFileReplacement?.recommendedMode,'direct-write');
      } else assert.equal(writeGuidance,undefined);
    }
    assert.equal(rejected.isError,true);
    const denied = rejected.structuredContent;
    assert.deepEqual([denied.ok,denied.workspace,denied.items,denied.skipped,denied.requestedCount,denied.returnedCount,
      denied.partial,denied.truncated,denied.error], [false,workspace,[],[{path:binary,reason:'binary-looking file'}],1,0,
      undefined,undefined,expectedError]);
    for (const [name,bytes] of rows) assert.deepEqual(fs.readFileSync(path.join(project,name)),bytes);
    assert.deepEqual(dispatches,[[true],[true],[true]],'one pinned Rust helper per installed single-file read');
    if (options.stage2Artifact) {
      const frames = owner.stage2Frames.length, launches = owner.launches.length;
      const checkCancelled = owner.cancelCall('relai_read',{workspace,paths:[invalid],guidanceMode:'none'});
      const control = await read(late,{guidanceMode:'none'});
      assert.equal(control.isError,false);
      assert.deepEqual(control.structuredContent.items,ended.structuredContent.items);
      await owner.drain();
      checkCancelled();
      assert.deepEqual(owner.launches.slice(launches),[true],'only the live request should spawn a Read owner');
      assert.equal(owner.stage2Frames.length,frames + 1,
        'only the follow-up Read may complete; hiding the cancelled reply is not enough');
    }
    return {verifiedHelperDispatches:dispatches.length,sdkReadCancellation:Boolean(options.stage2Artifact),
      invalidUtf8ExpandedBytes:full.structuredContent.items[0].returnedBytes,
      rawSha256Verified:true,defaultFullGuidance:true,earlyBinarySkipped:true,lateNulPreserved:true};
  });
}

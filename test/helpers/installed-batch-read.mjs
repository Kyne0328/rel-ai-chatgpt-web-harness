// Exercise the released relai_read/default form, not the helper's private protocol.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';

export async function checkInstalledBatchRead(options) {
  return withInstalledReadFixture(options, 'batch', async ({workspace, project, open, canonicalSelected}) => {
    const a = 'alpha.txt', b = 'beta.txt', binary = 'nul.txt', late = 'late.txt', invalid = 'invalid.txt';
    const data = new Map([
      [a, Buffer.from('A0\r\ncafé A1\r\nA2\r\n')], [b, Buffer.from('B0\n雪 B1\nB2')],
      [binary, Buffer.from('early\0binary')], [late, Buffer.concat([Buffer.alloc(8000, 0x61), Buffer.from([0, 90])])],
      [invalid, Buffer.from([0x42, 0xff, 0x0a, 0x43])]
    ]);
    for (const [file, bytes] of data) fs.writeFileSync(path.join(project, file), bytes, {flag:'wx', mode:0o600});
    const owner = open();
    assert((await owner.call('server/discover')).result?.capabilities?.tools);
    const dispatches = [];
    const read = async args => {
      const before = owner.launches.length;
      const reply = await owner.call('tools/call', {name:'relai_read', arguments:{workspace, guidanceMode:'none', ...args}});
      assert.equal(reply.result?.isError, false, reply.result?.structuredContent?.error);
      const value = reply.result.structuredContent;
      assert.equal(value.ok, true); assert.equal(value.workspace, workspace);
      assert.equal(value.requestedCount, args.paths.length); assert.equal(value.returnedCount, value.items.length);
      assert.equal(value.partial, value.skipped.length ? true : undefined);
      dispatches.push(owner.launches.slice(before));
      return value;
    };
    const item = (label, content, lineCount, startLine, endLine) => ({
      type:'file', path:label, sha256:createHash('sha256').update(data.get(label)).digest('hex'),
      bytes:data.get(label).length, returnedBytes:Buffer.byteLength(content), lineCount, truncated:false, content,
      ...(startLine === undefined ? {} : {lineRange:{startLine, endLine, totalLines:lineCount}})
    });
    const shared = {startLine:2, endLine:2, maxBytes:1000};
    const reversed = await read({paths:[b,a], ...shared});
    assert.deepEqual(reversed.items, [item(b,'雪 B1\n',3,2,2), item(a,'café A1\r\n',4,2,2)]);
    assert.deepEqual(reversed.skipped, []);
    const mixed = await read({paths:[a,binary,b], startLine:1,endLine:1,maxBytes:1000,
      ranges:[{path:a,startLine:3,endLine:3}]});
    assert.deepEqual(mixed.items, [item(a,'A2\r\n',4,3,3), item(b,'B0\n',3,1,1)]);
    assert.deepEqual(mixed.skipped, [{path:binary, reason:'binary-looking file'}]);
    // v1.3.0 checks the first 8000 bytes for NUL and decodes text lossily.
    // Neither late NUL nor invalid UTF-8 may hide a historically readable file.
    const historical = await read({paths:[invalid,late], maxBytes:16384});
    assert.deepEqual(historical.items, [item(invalid,'B\ufffd\nC',2), item(late,'a'.repeat(8000)+'\0Z',1)]);
    assert.deepEqual(historical.skipped, []);
    const missing = await read({paths:[a,'absent.txt'], ...shared});
    assert.deepEqual(missing.items, [item(a,'café A1\r\n',4,2,2)]);
    assert.equal(missing.skipped.length, 1); assert.equal(missing.skipped[0].path, 'absent.txt');
    assert.match(missing.skipped[0].reason, /ENOENT|not found/i);
    const repeated = await read({paths:[b,b], ...shared});
    assert.deepEqual(repeated.items, [item(b,'雪 B1\n',3,2,2),item(b,'雪 B1\n',3,2,2)]);
    assert.deepEqual(repeated.skipped, []);
    for (const [file, bytes] of data) assert.deepEqual(fs.readFileSync(path.join(project, file)), bytes);
    assert.deepEqual(dispatches, canonicalSelected ? Array(5).fill([true]) : [[true],[true],[true],[],[]],
      'the selected installed owner must handle all batches, including missing names and duplicates');
    return {verifiedHelperDispatches:canonicalSelected ? 5 : 3, sharedAndPerFileWindows:true, exactBytesAndOrder:true, earlyNulSkipped:true,
      invalidUtf8AndLateNulPreserved:true, missingAndDuplicateHandled:true};
  });
}

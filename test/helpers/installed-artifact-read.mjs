// An installed stdio principal issues and redeems a private resource; a new stdio
// process has identical private state/config access but a different identity.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';

const sha = b => createHash('sha256').update(b).digest('hex');
export async function checkInstalledArtifactRead(options) {
  return withInstalledReadFixture(options, 'artifact', async ({workspace, project, open, canonicalSelected}) => {
    const name = 'round-trip.bin', file = path.join(project, name);
    const bytes = Buffer.alloc(131 * 1024);
    for (let i = 0; i < bytes.length; i++) bytes[i] = i & 255;
    fs.writeFileSync(file, bytes, {flag:'wx', mode:0o600});
    const owner = open();
    assert((await owner.call('server/discover')).result?.capabilities?.resources);
    const reply = await owner.call('tools/call', {name:'relai_read', arguments:{workspace, paths:[name], asResource:true}});
    assert.equal(reply.result?.isError, false, reply.result?.structuredContent?.error);
    const receipt = reply.result.structuredContent, link = reply.result.content.find(x => x.type === 'resource_link');
    assert.equal(receipt.ok, true);
    assert.match(link?.uri ?? '', /^relai:\/\/artifact\/[A-Za-z0-9_-]+$/);
    assert.deepEqual(link, receipt.resourceLink);
    assert.deepEqual([link.name, link.size, link.mimeType], [name, bytes.length, 'application/octet-stream']);
    assert.deepEqual(receipt.items.map(x => [x.type,x.path,x.sha256,x.bytes,x.resourceUri]), [
      ['artifact', name, sha(bytes), bytes.length, link.uri]]);
    const afterIssue = owner.launches.length;
    const valid = await owner.call('resources/read', {uri:link.uri});
    assert(!valid.error, valid.error?.message);
    assert.equal(valid.result?.contents?.length, 1);
    const content = valid.result.contents[0];
    assert.equal(content.uri, link.uri); assert.equal(content.mimeType, link.mimeType);
    assert.equal(content.blob === bytes.toString('base64'), true, 'binary did not round-trip byte-for-byte');
    const afterRedeem = owner.launches.length;
    const peer = open();
    assert((await peer.call('server/discover')).result?.capabilities?.resources);
    const denied = await peer.call('resources/read', {uri:link.uri});
    assert.match(denied.error?.message ?? '', /artifact resource is unavailable/i);
    assert.equal(denied.result, undefined);
    assert.deepEqual(peer.launches, canonicalSelected ? [true] : [],
      'a different principal must be refused by the selected owner without fallback');
    const changed = Buffer.from(bytes); changed[changed.length - 1] ^= 1;
    fs.writeFileSync(file, changed); // same file, same length, only the digest changes.
    const stale = await owner.call('resources/read', {uri:link.uri});
    assert.match(stale.error?.message ?? '', /artifact changed after the resource link was created/i);
    assert.equal(stale.result, undefined);
    assert.deepEqual(fs.readFileSync(file), changed);
    assert.deepEqual([afterIssue, afterRedeem, owner.launches.length], [1,2,3]);
    assert.deepEqual(owner.launches, [true,true,true], 'expected exactly three launches of the installed, pinned Rust binary');
    return {privateResourceLink:true, binaryRoundTripBytes:bytes.length, sameLengthChangeRejected:true,
      foreignPrincipalDenied:true, foreignPrincipalDeniedBeforeSpawn:!canonicalSelected, verifiedHelperDispatches:3};
  });
}

// The installed launcher walks only this fixture's configured primary directory.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';

export async function checkInstalledDirectoryRead(options) {
  return withInstalledReadFixture(options, 'directory', async ({workspace, project, open, canonicalSelected}) => {
    // Set a normal workspace exclusion before this fixture's first server starts.
    const configPath = path.join(path.dirname(project), 'config.json');
    const config = JSON.parse(fs.readFileSync(configPath, 'utf8'));
    assert.equal(config.workspaces[workspace].path, project);
    config.workspaces[workspace].context = {excludePaths:['configured.txt']};
    fs.writeFileSync(configPath, JSON.stringify(config));
    const files = new Map([
      ['docs/root-only.txt','root policy does not apply inside a selected directory'],
      ['.relaiignore','root-only.txt\n'], ['docs/.relaiignore','ignored.txt\n'],
      ['docs/raw.blob',Buffer.from([120,0,121])], ['docs/alpha.txt',Buffer.from([97,0,98])],
      ['docs/nested/zeta.txt','last inside nested'], ['docs/nested/middle.abc','ordinary text despite unknown suffix'],
      ['docs/ignored.txt','excluded by the selected directory'], ['docs/configured.txt','workspace exclusion'],
      ['docs/node_modules/cache.txt','generated directory'], ['docs/.env',''], ['readme.txt','ordinary file']
    ]);
    for (const [file, value] of files) {
      const dest = path.join(project,file);
      fs.mkdirSync(path.dirname(dest), {recursive:true, mode:0o700});
      fs.writeFileSync(dest, value, {flag:'wx',mode:0o600});
    }
    fs.symlinkSync('alpha.txt', path.join(project, 'docs', 'alias.link'));
    const owner = open();
    assert((await owner.call('server/discover')).result?.capabilities?.tools);
    const dispatches = [];
    const read = async (paths, maxEntries) => {
      const before = owner.launches.length;
      const reply = await owner.call('tools/call', {name:'relai_read',arguments:{workspace,paths,maxEntries,guidanceMode:'none'}});
      assert.equal(reply.result?.isError, false, reply.result?.structuredContent?.error);
      const v = reply.result.structuredContent;
      assert.deepEqual([v.ok,v.workspace,v.requestedCount,v.returnedCount,v.skipped,v.partial],
        [true,workspace,paths.length,paths.length,[],undefined]);
      dispatches.push(owner.launches.slice(before));
      return v;
    };
    const listed = ['.relaiignore','alpha.txt','nested/middle.abc','nested/zeta.txt','root-only.txt'].map(s => 'docs/'+s);
    const skipped = [
      ['.env','blocked sensitive path'],['alias.link','symlink skipped'],['configured.txt','excluded by context policy'],
      ['ignored.txt','excluded by context policy'],['node_modules','excluded generated/cache folder'],['raw.blob','binary-looking file']
    ].map(([label,reason]) => ({path:'docs/'+label,reason}));
    const dir = (files,skipped,truncated) => ({type:'directory',path:'docs',fileCount:files.length,files,skipped,truncated});
    const complete = dir(listed,skipped,false);
    const all = await read(['docs'],20);
    assert.deepEqual(all.items,[complete]); assert.equal(all.truncated,undefined);
    const limited = await read(['docs'],2);
    assert.deepEqual(limited.items,[dir(listed.slice(0,2),skipped.slice(0,2),true)]); assert.equal(limited.truncated,true);
    // Released walker marks "truncated" even when the final returned entry exactly fills the budget.
    const exact = await read(['docs'],listed.length);
    assert.deepEqual(exact.items,[dir(listed,skipped,true)]); assert.equal(exact.truncated,true);
    // Mixed directory/file is not a single-directory request. Both still have their historical results.
    const mixed = await read(['docs','readme.txt'],20), text = files.get('readme.txt');
    assert.deepEqual(mixed.items, [complete,{type:'file',path:'readme.txt',sha256:createHash('sha256').update(text).digest('hex'),
      bytes:Buffer.byteLength(text),returnedBytes:Buffer.byteLength(text),lineCount:1,truncated:false,content:text}]);
    assert.equal(mixed.truncated,undefined);
    assert.equal(fs.readlinkSync(path.join(project,'docs','alias.link')), 'alpha.txt');
    for (const [file,value] of files) assert.deepEqual(fs.readFileSync(path.join(project,file)), Buffer.from(value));
    assert.deepEqual(dispatches, canonicalSelected ? Array(4).fill([true]) : [[true],[true],[true],[]],
      'the selected installed owner must handle mixed directory and file requests too');
    return {verifiedHelperDispatches:canonicalSelected ? 4 : 3, selectedIgnoreAndConfiguredExcludes:true, nestedOrder:true,
      knownTextAndUnknownBinary:true, symlinkAndSensitiveLabelSkipped:true, exactAndEarlyTruncation:true, mixedSelectionPreserved:true};
  });
}

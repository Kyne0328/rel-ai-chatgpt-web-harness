// The two same-named files ensure a qualified label never silently reads the primary copy.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';

export async function checkInstalledConfiguredSourceRead(options) {
  return withInstalledReadFixture(options,'sources',async ({workspace,project,open}) => {
    const home = path.dirname(project), other = path.join(home,'secondary'), configPath = path.join(home,'config.json');
    const name = 'twin.txt', qualified = 'source:2/'+name, missing = 'source:3/'+name;
    const primary = Buffer.from('Primary first\nPrimary last\n'), secondary = Buffer.from('Other first\r\nSecondary café 雪\r\nOther last\r\n');
    fs.mkdirSync(other,{mode:0o700});
    const config = JSON.parse(fs.readFileSync(configPath,'utf8'));
    assert.equal(config.workspaces[workspace].path,project);
    config.workspaces[workspace].sourcePaths = [project,project,other];
    fs.writeFileSync(configPath,JSON.stringify(config));
    fs.writeFileSync(path.join(project,name),primary,{flag:'wx',mode:0o600});
    fs.writeFileSync(path.join(other,name),secondary,{flag:'wx',mode:0o600});
    const owner = open(), dispatches = [];
    assert((await owner.call('server/discover')).result?.capabilities?.tools);
    const read = async (paths, args = {}) => {
      const before = owner.launches.length;
      const reply = await owner.call('tools/call',{name:'relai_read',arguments:{workspace,paths,...args}});
      dispatches.push(owner.launches.slice(before));
      return reply.result;
    };
    const item = (path,bytes,lineCount,content) => ({type:'file',path,bytes:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex'),
      returnedBytes:Buffer.byteLength(content),lineCount,truncated:false,content});
    const mixed = await read([qualified,name]);
    assert.equal(mixed?.isError,false,mixed?.structuredContent?.error);
    const m = mixed.structuredContent;
    assert.deepEqual([m.ok,m.workspace,m.requestedCount,m.returnedCount,m.skipped,m.items.length], [true,workspace,2,2,[],2]);
    assert.deepEqual(m.items[0],{...item(qualified,secondary,4,secondary.toString()),
      writeHint:'Secondary source folders are read-only context. Edit files in the primary repository only.'});
    const {writeGuidance,...primaryItem} = m.items[1];
    assert.deepEqual(primaryItem,item(name,primary,3,primary.toString()));
    assert.equal(writeGuidance?.recommendedMode,'direct-write'); assert.equal(writeGuidance.tool,'relai_edit');
    assert.deepEqual(writeGuidance.fileShape,{bytes:primary.length,lineCount:3,extension:'.txt',interpolationMarkers:0});
    const selected = await read([qualified],{startLine:2,endLine:2,maxBytes:1000,guidanceMode:'none'});
    assert.equal(selected?.isError,false,selected?.structuredContent?.error);
    const s = selected.structuredContent;
    assert.deepEqual([s.ok,s.workspace,s.requestedCount,s.returnedCount,s.skipped],[true,workspace,1,1,[]]);
    assert.deepEqual(s.items,[{...item(qualified,secondary,4,'Secondary café 雪\r\n'),lineRange:{startLine:2,endLine:2,totalLines:4}}]);
    const denied = await read([missing],{guidanceMode:'none'});
    assert.equal(denied?.isError,true);
    const d = denied.structuredContent;
    assert.deepEqual([d.ok,d.workspace,d.items,d.requestedCount,d.returnedCount,d.skipped,d.error], [false,workspace,[],1,0,
      [{path:missing,reason:'Unknown workspace source folder 3.'}],'None of the requested paths could be read. 1 path(s) were skipped.']);
    assert.deepEqual(fs.readFileSync(path.join(project,name)),primary);
    assert.deepEqual(fs.readFileSync(path.join(other,name)),secondary);
    assert.deepEqual(dispatches,[[true],[true],[]], 'expected one pinned helper per admitted configured-source read, none for unknown source');
    return {verifiedHelperDispatches:2,deduplicatedConfiguredRoots:true,orderedMixedBatch:true,
      primaryGuidanceOnly:true,secondaryReadOnlyHint:true,exactSecondaryWindow:true,unknownSourceSkippedWithoutSpawn:true};
  });
}

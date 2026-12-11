// The two same-named files ensure a qualified label never silently reads the primary copy.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';

export async function checkInstalledConfiguredSourceRead(options) {
  return withInstalledReadFixture(options,'sources',async ({workspace,project,open,canonicalSelected}) => {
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
    assert.deepEqual(dispatches,canonicalSelected ? Array(3).fill([true]) : [[true],[true],[]],
      'the selected installed owner must also deny the unknown configured source');
    let configuredAliases;
    const artifactDispatches = [];
    if (canonicalSelected) {
      // These are inert files inside the disposable configured sources. Keep
      // the unselected baseline unchanged; the shared fixture verifies a
      // separate private canonical receipt for this successful public Read.
      const links = new Map([
        [path.join(project,'relative-link.txt'),name],
        [path.join(project,'absolute-link.txt'),path.join(project,name)],
        [path.join(other,'relative-link.txt'),name],
        [path.join(other,'absolute-link.txt'),path.join(other,name)],
      ]);
      for (const [link,target] of links) fs.symlinkSync(target,link);
      const labels = ['relative-link.txt','absolute-link.txt',
        'source:2/relative-link.txt','source:2/absolute-link.txt'];
      const aliases = await read(labels,{guidanceMode:'none'});
      assert.equal(aliases?.isError,false,aliases?.structuredContent?.error);
      const a = aliases.structuredContent;
      assert.deepEqual([a.ok,a.workspace,a.requestedCount,a.returnedCount,a.skipped],
        [true,workspace,4,4,[]]);
      assert.deepEqual(a.items,labels.map((label,index) => index < 2
        ? item(label,primary,3,primary.toString()) : item(label,secondary,4,secondary.toString())),
      'configured aliases must preserve each requested source label and exact target bytes');

      const privateBytes = Buffer.from('Inert private-name fixture.\n');
      for (const source of [project,other]) {
        const privateDir = path.join(source,'.rel-ai-mcp');
        fs.mkdirSync(privateDir,{mode:0o700});
        fs.writeFileSync(path.join(privateDir,'fixture.txt'),privateBytes,{flag:'wx',mode:0o600});
        links.set(path.join(source,'private-link.txt'),'.rel-ai-mcp/fixture.txt');
      }
      links.set(path.join(project,'cross-source-link.txt'),path.join(other,name));
      links.set(path.join(other,'cross-source-link.txt'),path.join(project,name));
      for (const [link,target] of [...links].slice(4)) fs.symlinkSync(target,link);
      const refusedLabels = ['cross-source-link.txt','source:2/cross-source-link.txt',
        'private-link.txt','source:2/private-link.txt'];
      const refused = await read(refusedLabels,{guidanceMode:'none'});
      assert.equal(refused?.isError,true);
      const r = refused.structuredContent;
      assert.deepEqual([r.ok,r.workspace,r.items,r.requestedCount,r.returnedCount],[false,workspace,[],4,0]);
      assert.deepEqual(r.skipped.map(row => row.path),refusedLabels);
      assert(r.skipped.every(row => typeof row.reason === 'string' && row.reason.length > 0));
      assert(!JSON.stringify(refused).includes(privateBytes.toString()),'private fixture bytes must not be disclosed');
      for (const [link,target] of links) assert.equal(fs.readlinkSync(link),target);
      for (const [source,bytes] of [[project,primary],[other,secondary]]) {
        assert.deepEqual(fs.readFileSync(path.join(source,name)),bytes);
        assert.deepEqual(fs.readFileSync(path.join(source,'.rel-ai-mcp','fixture.txt')),privateBytes);
      }
      assert.deepEqual(dispatches,Array(5).fill([true]),
        'the selected installed owner must handle both alias Reads without fallback');
      // Use the secondary alias so its original public source label must be
      // retained rather than silently changing to either underlying twin.
      const artifactLabel = 'source:2/absolute-link.txt', artifactAlias = path.join(other,'absolute-link.txt');
      const issued = await read([artifactLabel],{asResource:true,guidanceMode:'none'});
      assert.equal(issued?.isError,false,issued?.structuredContent?.error);
      const receipt = issued.structuredContent, link = issued.content?.find(entry => entry.type === 'resource_link');
      assert.deepEqual([receipt.ok,receipt.workspace,receipt.requestedCount,receipt.returnedCount,receipt.skipped],
        [true,workspace,1,1,[]]);
      assert.match(link?.uri ?? '',/^relai:\/\/artifact\/[A-Za-z0-9_-]+$/);
      assert.deepEqual(link,receipt.resourceLink);
      assert.deepEqual([link.name,link.size,link.mimeType],['absolute-link.txt',secondary.length,'text/plain']);
      assert.deepEqual(receipt.items.map(entry => [entry.type,entry.path,entry.sha256,entry.bytes,entry.resourceUri]),[
        ['artifact',artifactLabel,createHash('sha256').update(secondary).digest('hex'),secondary.length,link.uri]
      ],'artifact issuance must retain the requested qualified alias label');
      assert.deepEqual(dispatches,Array(6).fill([true]),
        'artifact issuance must use the selected installed owner without fallback');
      const redeem = async label => {
        const before = owner.launches.length;
        // The shared fixture also requires one distinct private resources/read
        // frame for each successful redemption, before returning its reply.
        const reply = await owner.call('resources/read',{uri:link.uri});
        const launches = owner.launches.slice(before);
        assert.deepEqual(launches,[true],`${label} must use the selected installed owner without fallback`);
        artifactDispatches.push(launches);
        return reply;
      };
      const exactArtifact = reply => {
        assert.equal(reply.error,undefined,JSON.stringify(reply.error));
        assert.deepEqual(reply.result?.contents,[{uri:link.uri,mimeType:'text/plain',blob:secondary.toString('base64')}]);
      };
      exactArtifact(await redeem('original alias redemption'));

      const alternate = path.join(other,'artifact-retarget.txt');
      fs.writeFileSync(alternate,secondary,{flag:'wx',mode:0o600});
      fs.unlinkSync(artifactAlias); fs.symlinkSync(alternate,artifactAlias);
      exactArtifact(await redeem('same-bytes in-source alias retarget'));
      const changed = Buffer.from(secondary); changed[0] ^= 1;
      fs.writeFileSync(alternate,changed);
      const stale = await redeem('same-length alias target mutation');
      assert.equal(stale.error?.message,
        'Rel.AI artifact changed after the resource link was created. Request a fresh relai_read asResource link.');
      assert.equal(stale.result,undefined);

      // Equal bytes/digest eliminate a stale-content denial as a false positive:
      // the only changed property is that the target is in a private-name path.
      const privateTarget = path.join(other,'.rel-ai-mcp','artifact-retarget.txt');
      fs.writeFileSync(privateTarget,secondary,{flag:'wx',mode:0o600});
      fs.unlinkSync(artifactAlias); fs.symlinkSync(privateTarget,artifactAlias);
      const privateRedeem = await redeem('private-name alias retarget');
      assert.equal(privateRedeem.error?.message,'Rel.AI artifact resource is unavailable.');
      assert.equal(privateRedeem.result,undefined);
      assert.deepEqual(fs.readFileSync(alternate),changed);
      assert.deepEqual(fs.readFileSync(privateTarget),secondary);
      assert.deepEqual(fs.readFileSync(path.join(project,name)),primary);
      assert.deepEqual(fs.readFileSync(path.join(other,name)),secondary);
      assert.deepEqual(artifactDispatches,Array(4).fill([true]));
      assert.deepEqual(owner.launches,Array(10).fill(true));
      configuredAliases = {relativePrimary:true,absolutePrimary:true,relativeSecondary:true,absoluteSecondary:true,
        originalLabels:true,crossSourceDenied:true,privateNameTargetsDenied:true,artifactOriginalLabel:true,
        artifactSafeSameBytesRetarget:true,artifactSameLengthMutationRejected:true,artifactPrivateRetargetDenied:true};
    }
    return {verifiedHelperDispatches:canonicalSelected ? dispatches.length + artifactDispatches.length : 2,deduplicatedConfiguredRoots:true,orderedMixedBatch:true,
      primaryGuidanceOnly:true,secondaryReadOnlyHint:true,exactSecondaryWindow:true,unknownSourceSkipped:true,
      ...(configuredAliases ? {configuredAliases} : {})};
  });
}

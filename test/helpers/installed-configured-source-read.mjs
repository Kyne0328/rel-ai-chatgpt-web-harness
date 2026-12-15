// The two same-named files ensure a qualified label never silently reads the primary copy.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { readInstalledWorkStatus, waitForInstalledStage2Dispatch } from './http-test-server.mjs';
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

// Both transports use the real packed entrypoints and these same disposable
// files. No caller can choose an owner, mint a Work receipt or seed the WAL.
export function prepareInstalledTextSearch({workspace, project}) {
  const home = path.dirname(project), configPath = path.join(home, 'config.json');
  const scope = path.join(home,'search-searchable'), direct = path.join(home,'search-direct');
  const marker = 'TextScopeNeedle';
  const primary = 'first\n' + marker + ' Café 14\nlast\n';
  const secondary = marker + ' secondary\n';
  const git = spawnSync('/usr/bin/git', ['init','--quiet','--template=',project], {
    cwd:home, env:{HOME:home, GIT_CONFIG_NOSYSTEM:'1', LANG:'C'}, timeout:5000
  });
  assert.equal(git.status,0,'test repository initialization failed');
  for (const root of [direct,scope]) fs.mkdirSync(root,{mode:0o700});
  const write = (root,name,data) => fs.writeFileSync(path.join(root,name),data,{mode:0o600,flag:'wx'});
  write(project,'primary.js',primary);
  write(project,'.gitignore','ignored.js\n');
  write(project,'ignored.js',marker + ' hidden-sentinel\n');
  write(project,'.env',marker + ' hidden-sentinel\n');
  write(scope,'fallback.txt',secondary);
  write(scope,'binary.dat','\0' + marker + ' hidden-sentinel\n');
  write(direct,'direct.txt',marker + ' filesystem\n');
  for (const root of [project,direct]) write(root,'dialect.txt','alpha alpha\nalpha beta\nfoofoo\nfoobar\nbarfoo\n42\n');
  fs.symlinkSync(path.join(direct,'direct.txt'),path.join(project,'outward.js'));
  const config = JSON.parse(fs.readFileSync(configPath,'utf8'));
  assert.equal(config.workspaces[workspace].path,project);
  config.workspaces[workspace].sourcePaths = [project, scope];
  config.projectAccess = {...config.projectAccess,directFilesystem:true};
  fs.writeFileSync(configPath,JSON.stringify(config));
  return {workspace,project,primary,secondary,direct,scope,marker};
}

export async function verifyInstalledTextSearch({fixture,request,launches,stage2Frames,stage2Correlations,
  transport,stage2Artifact,statusSelected}) {
  const {workspace,project,primary,secondary,direct,scope,marker} = fixture;
  const evidence = [];
  const invoke = async (name,args) => {
    const reply = await request(name,args);
    assert.equal(reply.error,undefined,JSON.stringify(reply.error));
    assert.equal(reply.result?.isError,false,reply.result?.structuredContent?.error);
    const data = reply.result.structuredContent;
    assert.equal(data.ok,true);
    assert.doesNotMatch(JSON.stringify(data),/hidden-sentinel|productionDispatch|dispatchReceipt|searchHints/);
    return data;
  };
  const selected = async (label,args,tool='relai_search') => {
    const start = stage2Frames.length, child = launches.length;
    const data = await invoke(tool,args);
    evidence.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label,correlations:stage2Correlations,routedBinding:'relai_search:text',
      composeFrames:tool === 'relai_compose' ? [] : undefined
    }));
    assert.deepEqual(launches.slice(child),Array(tool === 'relai_compose' ? 2 : 1).fill(transport === 'stdio' ? true : 'canonical'),
      label + ' must use only the pinned canonical executable');
    return data;
  };
  const expected = [
    {path:'primary.js',line:2,text:marker + ' Café 14'},
    {path:'source:2/fallback.txt',line:1,text:marker + ' secondary'}
  ];
  const compactArgs = {workspace,pattern:marker,fixed:true,mode:'compact'};
  const compact = await selected('inferred text Search',compactArgs);
  assert.deepEqual([compact.workspace,compact.truncated,compact.matchCount,compact.matches],
    [workspace,false,2,expected]);
  const context = await selected('Search regex and explicit context',{workspace,action:'text',
    pattern:'textscopeneedle (café|other) [0-9]+',ignoreCase:true,glob:'*.js',mode:'context',maxBytes:1000});
  assert.deepEqual([context.workspace,context.matches,context.returnedFileCount],
    [workspace,[expected[0]],1]);
  assert.deepEqual(context.files,[{
    path:'primary.js',bytes:Buffer.byteLength(primary),sha256:createHash('sha256').update(primary).digest('hex'),
    lineCount:4,matchCount:1,returnedMatchCount:1,
    ranges:[{startLine:1,endLine:4,matchLines:[2],content:primary,returnedBytes:Buffer.byteLength(primary)}]
  }]);
  const auto = await selected('multi-source auto Search',{workspace,pattern:marker,fixed:true});
  assert.deepEqual([auto.mode,auto.autoTier,auto.effectiveMode,auto.selectionStrategy],
    ['auto','focused','context','path-and-match-density']);
  assert.deepEqual(auto.files.map(file => file.path).sort(),expected.map(match => match.path));
  const cap = await selected('bounded Search',{...compactArgs,maxResults:1});
  assert.deepEqual([cap.matches,cap.truncated],[[expected[0]],true]);
  const batch = await selected('batched text Search',{workspace,action:'text',
    queries:['Café 14','secondary','Café 14'],fixed:true,maxResults:4,maxBytes:2000});
  assert.deepEqual([batch.queryCount,batch.queries,batch.results.map(r => r.matches)],
    [2,['Café 14','secondary'],[[expected[0]],[expected[1]]]]);
  assert(batch.returnedBytes > 0 && batch.returnedBytes <= 2000);
  const filesystem = await selected('direct-root Search',{root:direct,action:'text',pattern:marker,
    fixed:true,mode:'compact'});
  assert.deepEqual([filesystem.workspace,filesystem.matches],
    ['@filesystem',[{path:'direct.txt',line:1,text:marker + ' filesystem'}]]);
  const gitPatterns = await selected('Git Search ERE and backreference',{workspace,action:'text',
    queries:['^(alpha) \\1$','^[[:digit:]]+$','^\\d+$'],glob:'dialect.txt',mode:'compact'});
  const hitLines = data => data.results.map(r => r.matches.map(m => [m.path,m.line]));
  assert.deepEqual(hitLines(gitPatterns),[[['dialect.txt',1]],[['dialect.txt',6]],[]]);
  const plainPatterns = await selected('filesystem Search assertions and backreferences',{root:direct,action:'text',
    queries:['foo(?=bar)','foo(?!bar)','(?<=bar)foo','^(foo)\\1$','^\\d+$'],glob:'dialect.txt',mode:'compact'});
  assert.deepEqual(hitLines(plainPatterns),[[['dialect.txt',4]],[['dialect.txt',3],['dialect.txt',5]],
    [['dialect.txt',5]],[['dialect.txt',3]],[['dialect.txt',6]]]);
  for (const [args,prefix] of [
    [{workspace,pattern:'foo(?=bar)'},'relai_search failed in source folder 1:'],
    [{root:direct,pattern:'['},'Invalid search pattern:']
  ]) {
    const start = stage2Frames.length, child = launches.length;
    const rejected = await request('relai_search',{...args,action:'text',mode:'compact',glob:'dialect.txt'});
    assert.equal(rejected.error,undefined);
    assert.equal(rejected.result?.isError,true);
    const data = rejected.result?.structuredContent;
    assert.equal(data.ok,false);
    assert(data.error.startsWith(prefix),data.error);
    assert.equal(data.matches,undefined);
    assert.deepEqual(launches.slice(child),[transport === 'stdio' ? true : 'canonical']);
    assert.deepEqual(stage2Frames.slice(start),[],'invalid syntax cannot emit a success receipt');
  }
  const conflict = await request('relai_search',{...compactArgs,root:direct});
  assert(conflict.error || conflict.result?.isError);
  assert.equal(conflict.result?.structuredContent?.matches,undefined);
  const pending = {id:'look', title:'Locate fixture', status:'pending'};
  const progress = {id:'look', status:'completed',detail:'Located the fixture.'};
  const begin = await invoke('relai_work',{action:'begin',mode:'normal',bootstrap:'none',
    title:'Installed first Search',objective:'Locate fixture.',steps:[pending]});
  const work_id = begin.work_id;
  assert.match(work_id,/^[0-9a-f-]{36}$/);
  assert.equal(begin.workspace,undefined);
  const plan = async () => (await readInstalledWorkStatus(invoke,work_id,
    {stage2Frames,stage2Correlations},transport,statusSelected)).task.plan;
  const before = await plan();
  assert.deepEqual(before.steps,[pending]);
  const work = await selected('Search first bind and inline progress',{
    workspace,work_id,taskProgress:progress,pattern:marker,fixed:true,mode:'context'});
  assert.deepEqual(work.matches,expected);
  const settled = {...before,revision:before.revision + 1,steps:[{...pending,...progress}]};
  assert.deepEqual(await plan(),settled);
  const nested = await selected('nested Compose text Search',{work_id,workspace,
    code:"const data=await tools.relai_search({pattern:'TextScopeNeedle',fixed:true,mode:'compact'}); text(data);"
  },'relai_compose');
  assert.deepEqual(nested.calls.map(row => [row.tool,row.status,row.ok]),[['relai_search','completed',true]]);
  assert.deepEqual(JSON.parse(nested.outputs[0].text).matches,expected);
  const inferred = await selected('bound Search without alias',{work_id,pattern:marker,fixed:true,mode:'compact'});
  assert.deepEqual([inferred.workspace,inferred.matches],[workspace,expected]);
  assert.deepEqual(await plan(),settled);
  const canonical = stage2Artifact.binaryPath, withheld = canonical + '.search-withheld-' + process.pid;
  const digest = () => createHash('sha256').update(fs.readFileSync(canonical)).digest('hex');
  assert.equal(digest(),stage2Artifact.serviceSha256);
  assert.equal(fs.existsSync(withheld),false);
  const start = stage2Frames.length, child = launches.length;
  fs.renameSync(canonical,withheld);
  try {
    const denied = await request('relai_search',compactArgs);
    assert(denied.error || denied.result?.isError,'Search must fail closed when the installed owner is withdrawn');
    assert.equal(denied.result?.structuredContent?.matches,undefined);
    assert.doesNotMatch(JSON.stringify(denied),/Café 14|fallback.txt|hidden-sentinel/);
    assert.deepEqual(launches.slice(child),[],'no alternate Search child may launch');
    assert.deepEqual(stage2Frames.slice(start),[],'no successful Search frame after canonical owner loss');
  } finally {
    fs.renameSync(withheld,canonical);
    assert.equal(digest(),stage2Artifact.serviceSha256);
  }
  assert.equal(fs.readFileSync(path.join(project,'primary.js'),'utf8'),primary);
  assert.equal(fs.readFileSync(path.join(scope,'fallback.txt'),'utf8'),secondary);
  return {transport,serviceSha256:stage2Artifact.serviceSha256,releaseArtifactSha256:stage2Artifact.archiveSha256,
    canonicalUnavailableDenied:true,workFirstBindAndProgress:true,compose:true,usedLegacyFallback:false,dispatches:evidence};
}

export function checkInstalledStdioTextSearch(options) {
  return withInstalledReadFixture(options,'text-search',async ({workspace,project,open}) => {
    const fixture = prepareInstalledTextSearch({workspace,project});
    const peer = open();
    assert((await peer.call('server/discover')).result?.capabilities?.tools);
    return verifyInstalledTextSearch({fixture,...peer,transport:'stdio',stage2Artifact:options.stage2Artifact,
      statusSelected:options.statusSelected,
      request:(name,args) => peer.call('tools/call',{name,arguments:args})});
  });
}

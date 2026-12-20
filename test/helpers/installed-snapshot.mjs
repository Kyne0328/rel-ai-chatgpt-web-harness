// Shared installed-default fixtures. Never inject owners, profile readiness,
// authentication claims or a private result into the public tools/call input.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';
import { readInstalledWorkStatus, waitForInstalledStage2Dispatch } from './http-test-server.mjs';

const binding = 'relai_snapshot:default';
function observe({ launches, stage2Frames, stage2Correlations }, transport, call) {
  const dispatches = [];
  const invoke = async (args, tool = 'relai_snapshot') => {
    const start = stage2Frames.length, before = launches.length;
    const body = await call(tool,args);
    const match = await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport, label:tool + ' Snapshot', routedBinding:binding, correlations:stage2Correlations,
      composeFrames:tool === 'relai_compose' ? [] : undefined
    });
    assert.deepEqual(launches.slice(before), Array(tool === 'relai_compose' ? 2 : 1).fill(transport === 'stdio' ? true : 'canonical'),
      'each selected public action must use the archived owner');
    dispatches.push(...match);
    for (const privateName of ['snapshotBootstrap','snapshotProgress','requestId','principalFingerprint'])
      assert(!Object.hasOwn(body,privateName), 'private Snapshot protocol field in public result');
    return body;
  };
  return {invoke, dispatches};
}

async function withheld(binary, peer, deny) {
  const destination = binary + '.snapshot-withheld';
  const frames = peer.stage2Frames.length, launches = peer.launches.length;
  assert(!fs.existsSync(destination));
  fs.renameSync(binary,destination);
  try {
    const failed = await deny();
    assert.equal(failed?.isError,true);
    assert.equal(failed.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.equal(failed.structuredContent?.files,undefined);
    assert.equal(peer.launches.length,launches);
    assert.equal(peer.stage2Frames.length,frames);
  } finally {
    fs.renameSync(destination,binary);
  }
}

export async function checkInstalledSnapshot(options) {
  return withInstalledReadFixture(options, 'snapshot', async ({workspace, project, open}) => {
    const home = path.dirname(project), config = path.join(home,'config.json');
    const primary = path.join(home,'primary-link'), secondary = path.join(home,'secondary');
    const other = path.join(home,'secondary-link');
    fs.mkdirSync(secondary,{mode:0o700});
    fs.symlinkSync(project,primary);
    fs.symlinkSync(secondary,other);
    const settings = JSON.parse(fs.readFileSync(config));
    Object.assign(settings.workspaces[workspace], {
      path:primary, sourcePaths:[primary,other], context:{snapshotMaxFiles:90}
    });
    fs.writeFileSync(config,JSON.stringify(settings));
    const fixture = (dir,name,text) => fs.writeFileSync(path.join(dir,name),text,{flag:'wx',mode:0o600});
    fixture(project,'fixture.txt','primary\n');
    fixture(secondary,'fixture.txt','secondary\n');
    fixture(project,'AGENTS.md','Project instructions.\n');
    fixture(project,'.env','private fixture\n');
    fixture(project,'.relaiignore','ignored.txt\n');
    fixture(project,'ignored.txt','ignored fixture\n');
    fixture(project,'pnpm-lock.yaml','x'.repeat(19999)+'😀after');
    fs.truncateSync(path.join(project,'pnpm-lock.yaml'),16*1024*1024);
    const peer = open();
    assert((await peer.call('server/discover')).result?.capabilities?.tools);
    const request = async (name,args) => (await peer.call('tools/call',{name,arguments:args})).result;
    const call = async (name,args) => {
      const result = await request(name,args);
      assert.equal(result?.isError,false,result?.structuredContent?.error);
      return result.structuredContent;
    };
    const {invoke,dispatches} = observe(peer,'stdio',call);
    const first = await invoke({workspace,includeFiles:true});
    assert.deepEqual(first.files.filter(name => name.startsWith('source:')),['source:2/fixture.txt']);
    assert(first.files.includes('fixture.txt'));
    assert.equal(first.effectiveMaxEntries,90);
    assert.equal(first.fileCount,first.files.length);
    assert.match(first.projectInstructions.content,/Project instructions\./);
    assert.equal(first.manifestContents['pnpm-lock.yaml'],'x'.repeat(19999)+'\ud83d');
    for (const [name,reason] of [['.env','blocked sensitive path'],['ignored.txt','excluded by context policy']]) {
      assert(!first.files.includes(name));
      assert(first.skipped.some(row => row.path === name && row.reason === reason));
    }
    const limited = await invoke({workspace,includeFiles:true,maxEntries:1.5});
    assert.deepEqual(limited.files,first.files.slice(0,2));
    assert.equal(limited.truncated,true);
    fs.writeFileSync(path.join(project,'pnpm-lock.yaml'),'fixture\n');

    // Never let a wire argument request the internal Work.context projection.
    const frameCount = peer.stage2Frames.length;
    const forged = await request('relai_snapshot',{workspace,snapshotBootstrap:true});
    assert.equal(forged?.isError,true);
    assert.equal(forged.structuredContent?.manifestContents,undefined);
    assert.equal(peer.stage2Frames.length,frameCount);
    const pending = {id:'observe',title:'Observe project fixture',status:'pending'};
    const progress = {id:pending.id,status:'completed',detail:'Observed fixture.'};
    const begin = await call('relai_work',{action:'begin',mode:'normal',bootstrap:'none',steps:[pending],
      title:'Snapshot fixture',objective:'Inspect the project fixture.'});
    const {work_id} = begin;
    assert.match(work_id,/^[a-f0-9-]{36}$/);
    assert.equal(begin.workspace,undefined);
    const status = () => readInstalledWorkStatus(call,work_id,peer,'stdio',options.statusSelected);
    const plan = async () => (await status()).task.plan;
    const initial = await plan();
    const tentative = {workspace,work_id,taskProgress:progress};
    const checkCancelledBind = peer.cancelCall('relai_snapshot',tentative);
    const unbound = (await status()).task;
    assert.equal(Boolean(unbound.workspace),false,'a cancelled first Snapshot must not bind Work');
    assert.deepEqual(unbound.plan,initial,'a cancelled first Snapshot must not settle inline progress');
    const bound = await invoke(tentative);
    assert.equal(bound.files,undefined);
    assert.equal(bound.workspace,workspace);
    assert.deepEqual(await plan(),{...initial,revision:initial.revision+1,steps:[{...pending,...progress}]});
    const scoped = await invoke({work_id,includeFiles:true});
    assert.equal(scoped.workspace,workspace);
    const nested = await invoke({workspace,work_id,
      code:'const s = await tools.relai_snapshot({includeFiles:true}); text({workspace:s.workspace,files:s.files});'
    },'relai_compose');
    assert.equal(nested.calls[0]?.tool,'relai_snapshot');
    assert.deepEqual(JSON.parse(nested.outputs[0].text),{workspace,files:scoped.files});
    const before = peer.launches.length, start = peer.stage2Frames.length;
    const context = await call('relai_work',{action:'context',work_id,bootstrap:'full'});
    assert.equal(context.bootstrap.manifestContents['pnpm-lock.yaml'],'fixture\n');
    assert.deepEqual(peer.launches.slice(before),[true]);
    // Only the outer Work.context owns this dispatch. Nested Snapshot is
    // private, never another public receipt or canonical child.
    await waitForInstalledStage2Dispatch(peer.stage2Frames,start,{
      transport:'stdio', label:'Work context with Snapshot', routedBinding:'relai_work:context',
      correlations:peer.stage2Correlations
    });

    const skill = (root,folder,name,description) => {
      const dir = path.join(root,'.agents','skills',folder);
      fs.mkdirSync(dir,{recursive:true,mode:0o700});
      fixture(dir,'SKILL.md','---\nname: '+name+'\ndescription: '+description+'\n---\nFixture.\n');
    };
    for (let i=0;i<1200;i++) skill(project,'entry-'+String(i).padStart(4,'0'),
      i%2 ? 'invalid name' : 'same-skill','Duplicate fixture.');
    skill(project,'zz-project','late-valid','x'.repeat(499)+'😀');
    skill(home,'lower-priority','late-valid','HOME duplicate.');
    let page, pages = 0;
    do {
      page = await invoke({work_id});
      assert(page.skillDiscovery);
      if (pages++) assert.equal(page.skillDiscovery.resumed,true);
      assert(pages < 80,'bounded Snapshot inventory did not finish through public calls');
    } while (!page.skillDiscovery.complete && page.skillDiscovery.resumable);
    assert(pages > 1 && page.skillDiscovery.complete);
    const winner = page.skills.find(item => item.name === 'late-valid');
    assert.equal(winner?.source,'project');
    assert.equal(winner.description,'x'.repeat(499)+'\ud83d');
    const beforeCancel = peer.launches.length, completedBeforeCancel = peer.stage2Frames.length;
    const checkCancelled = peer.cancelCall('relai_snapshot',{work_id,includeFiles:true});
    const live = await invoke({work_id,includeFiles:true});
    assert.deepEqual(live.files,scoped.files);
    await withheld(options.stage2Artifact.binaryPath,peer,()=>request('relai_snapshot',{workspace}));
    await peer.drain();
    checkCancelled();
    checkCancelledBind();
    assert.deepEqual(peer.launches.slice(beforeCancel),[true],
      'only the uncancelled Snapshot should launch the archived owner');
    assert.equal(peer.stage2Frames.length,completedBeforeCancel + 1,
      'dropping a cancelled reply must not allow a second Snapshot to complete');
    return {dispatches, sdkSnapshotCancellation:true, cancelledFirstBindUnchanged:true, qualifiedSecondary:true, privateBootstrapDenied:true, selectedWorkContext:true,
      firstBindAndInlineProgress:true, nestedCompose:true, skillPages:pages, canonicalWithheld:true};
  });
}

// Called in the normal authenticated live-profile gate, with its real Work
// after the existing restart and with the same server and launcher observer.
export async function checkHttpSnapshot({session,call,workspace,work_id,canonical,peer,verifyListLoss,beforeWithdrawal,checkHistoryUnavailable}) {
  const {invoke,dispatches} = observe(peer,'streamable-http',call);
  for (const scope of [{workspace},{work_id}]) {
    const body = await invoke({...scope,includeFiles:true});
    assert.deepEqual(body.files,['fixture.txt']);
    assert.equal(body.workspace,workspace);
    for (const local of ['root','manifestContents','operationJournal','writeGuidance','skipped'])
      assert(!Object.hasOwn(body,local),'connector Snapshot disclosed '+local);
  }
  const request = async args => {
    const reply = await session.request('tools/call',{name:'relai_snapshot',arguments:args});
    assert.equal(reply.response.status,200);
    return reply.body.result;
  };
  const forged = await request({workspace,snapshotBootstrap:true});
  assert.equal(forged?.isError,true);
  assert.equal(forged.structuredContent?.manifestContents,undefined);
  // Every positive request in this server lifetime must complete before
  // its shared canonical binary is deliberately withdrawn.
  const verifyLoss = await beforeWithdrawal?.();
  await withheld(canonical,peer,async () => {
    await verifyListLoss?.();
    await checkHistoryUnavailable?.();
    const refused = await request({workspace});
    await verifyLoss?.();
    return refused;
  });
  return {dispatches, privateBootstrapDenied:true, inferredWorkAfterRestart:true, canonicalWithheld:true};
}

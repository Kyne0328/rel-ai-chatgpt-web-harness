// Runs only inside the Browser fixture's already authenticated private Xvfb
// and disposable installed profile. No browser, app window or input is used.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

const APPROVED = 'fixture display catalogue';
const UNAPPROVED = 'fixture unrelated catalogue';
const clean = result => {
  assert.equal(result?.isError,false,'The installed Computer fixture did not complete.');
  assert.equal(result.structuredContent?.ok,true,'The installed Computer reply was not successful.');
  return result.structuredContent;
};

export function enableFixtureDisplayReads(config, home) {
  const info = fs.lstatSync(config);
  assert(path.dirname(config) === home && /^displays-(stdio|http)-/.test(path.basename(home))
    && info.isFile() && info.uid === process.getuid() && info.nlink === 1 && (info.mode & 0o777) === 0o600);
  const profile = JSON.parse(fs.readFileSync(config,'utf8'));
  assert(!Object.hasOwn(profile,'computerControl'));
  fs.writeFileSync(config,JSON.stringify({...profile,computerControl:{enabled:true}}));
}

function xrandrExpected(environment, home) {
  const {DISPLAY, XAUTHORITY} = environment;
  assert(/^:[0-9]{1,5}$/.test(DISPLAY) && path.basename(XAUTHORITY) === 'authority'
    && path.basename(path.dirname(XAUTHORITY)).startsWith('browser-x11-'));
  const privateCookie = fs.lstatSync(XAUTHORITY);
  assert(privateCookie.isFile() && privateCookie.uid === process.getuid() && privateCookie.nlink === 1
    && (privateCookie.mode & 0o777) === 0o600 && privateCookie.size > 0 && privateCookie.size <= 4096);
  const sample = spawnSync('/usr/bin/xrandr',['--current'],{
    env:{HOME:home,PATH:'/usr/bin:/bin',LC_ALL:'C',DISPLAY,XAUTHORITY},
    encoding:'utf8',timeout:3000,maxBuffer:1024*1024
  });
  assert(!sample.error && sample.status === 0,
    'Computer Displays proof needs /usr/bin/xrandr and the admitted disposable Xvfb.');
  const rows = [...sample.stdout.matchAll(/^(\S+) connected (primary )?[0-9]+x[0-9]+[+-][0-9]+[+-][0-9]+(?: |$)/gm)]
    .map(([,id,primary]) => ({id,name:id,primary:Boolean(primary),coordinateSpace:'display-local-pixels'}));
  assert(rows.length > 0,'The private fixture had no real active output.');
  return rows;
}

export async function checkInstalledComputerDisplays({workspace,wrongWorkspace,canonical,peer,transport,invoke,environment,home}) {
  const expected = xrandrExpected(environment,home);
  const {launches,stage2Frames,stage2Correlations} = peer;
  const marks = () => [launches.length,stage2Frames.length];
  const [ownerStart,frameStart] = marks();
  const work_id = clean(await invoke({name:'relai_work',arguments:{action:'begin',workspace,mode:'normal',bootstrap:'none',
    title:'Installed Displays fixture',objective:'Observe only the isolated fixture display.',
    steps:[{id:'display',title:'Read display metadata',status:'in_progress'}]}})).work_id;
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  // The stdio fixture already consumes and verifies Begin's private frame.
  if (transport === 'streamable-http') {
    await waitForInstalledStage2Dispatch(stage2Frames,frameStart,{transport,routedBinding:'relai_work:begin',
      label:'Displays Work setup',correlations:stage2Correlations});
  }
  assert.deepEqual(launches.slice(ownerStart),[true]);

  const call = args => invoke({name:'relai_computer',arguments:{workspace,work_id,...args}});
  const direct = {action:'displays'}, batch = {action:'batch',app:APPROVED,actions:[{action:'displays'}]};
  const check = body => {
    assert.deepEqual([body.ok,body.workspace,body.action,body.platform,body.engine,body.count,body.displays],
      [true,workspace,'displays','linux','@midscene/computer',expected.length,expected]);
    for (const key of ['image','pixels','display','xauthority','windowId','executed']) assert(!Object.hasOwn(body,key));
  };
  const reject = (reply,code) => {
    assert.equal(reply?.isError,true);
    assert.equal(reply.structuredContent?.ok,false);
    if (code) assert.equal(reply.structuredContent.errorCode,code);
    assert(!Object.hasOwn(reply.structuredContent,'displays'));
  };
  let before = marks();
  reject(await call({...batch,app:UNAPPROVED}),'COMPUTER_APP_APPROVAL_REQUIRED');
  reject(await call({...direct,workspace:wrongWorkspace}));
  assert.deepEqual(marks(),before,'A denied Computer scope reached an owner or display process.');

  // Real config normalization drops any stored list of approvals. Reuse
  // the existing public session grant only for the inert fixture label.
  const approveApp = async () => {
    const [launch, frame] = marks();
    const body = clean(await call({action:'approve_app',app:APPROVED}));
    assert.equal(body.approved,true);
    await waitForInstalledStage2Dispatch(stage2Frames,frame,{transport,
      routedBinding:'relai_computer:approve_app',label:'Displays inert app approval',correlations:stage2Correlations});
    assert.deepEqual(launches.slice(launch),[true]);
  };
  await approveApp();
  before = marks();
  reject(await call({...batch,workspace:wrongWorkspace}));
  assert.deepEqual(marks(),before,'A mismatched Work reached the Batch coordinator.');
  const dispatches = [], batchFrames = [];
  for (const args of [direct,batch]) {
    const [launch,frame] = marks();
    const body = clean(await call(args));
    if (args === direct) check(body);
    else {
      assert.deepEqual([body.action,body.executed,body.failed,body.count],['batch',true,false,1]);
      check(body.results[0]);
    }
    dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,frame,{transport,
      ...(args === batch && {batchFrames}),
      routedBinding:'relai_computer:displays',label:'public ' + args.action + ' display disclosure',correlations:stage2Correlations}));
    assert.deepEqual(launches.slice(launch),args === batch ? [true,true,false] : [true,false],
      'Direct and nested Displays must each launch only their own pinned owners and one metadata process.');
  }

  // This is a successful public coordinator result with a failed step.
  // The prohibited control never runs; the later display must stay skipped.
  const [launch,frame] = marks();
  const stopped = clean(await call({...batch,actions:[{action:'stop'},{action:'displays'}]}));
  assert.deepEqual([stopped.action,stopped.executed,stopped.failed,stopped.count],['batch',false,true,2]);
  const [denied,skipped] = stopped.results;
  assert.deepEqual([denied.ok,denied.action,denied.executed,denied.error],
    [false,'stop',false,"batch does not support nested 'stop' actions."]);
  assert.deepEqual([skipped.ok,skipped.action,skipped.executed,skipped.skipped],[false,'displays',false,true]);
  assert(!Object.hasOwn(skipped,'displays') && !Object.hasOwn(denied,'released'));
  batchFrames.push(...await waitForInstalledStage2Dispatch(stage2Frames,frame,{transport,
    routedBinding:'relai_computer:batch',label:'Batch skipped remaining actions',correlations:stage2Correlations}));
  assert.deepEqual(launches.slice(launch),[true],'Batch attempted a blocked control or a skipped child.');
  before = marks();
  const pin = fs.lstatSync(canonical,{bigint:true});
  const withheld = canonical + '.computer-displays-withheld';
  assert(!fs.existsSync(withheld));
  fs.renameSync(canonical,withheld);
  try {
    reject(await call(direct),'NATIVE_ACTION_UNAVAILABLE');
    const deniedBatch = await call(batch);
    reject(deniedBatch,'NATIVE_ACTION_UNAVAILABLE');
    assert(!Object.hasOwn(deniedBatch.structuredContent,'results'));
    assert.deepEqual(marks(),before,'Withheld Rust owner must not fall back to Xrandr or disclose metadata.');
  } finally { fs.renameSync(withheld,canonical); }
  const restored = fs.lstatSync(canonical,{bigint:true});
  assert(restored.dev === pin.dev && restored.ino === pin.ino);
  // The original startup pin is intentionally stale after the mask. The
  // surrounding fixture drains this peer and removes its private profile;
  // no app approval is shared with another peer or the user's profile.
  return {dispatches,batchFrames,stopOnError:true,direct:true,batch:true,unapprovedAppDenied:true,wrongWorkScopeDenied:true,canonicalWithheld:true,
    localDisplayOnly:true};
}

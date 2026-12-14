// Credentials-free Begin issues real Work. Pause, Stop, Status and Resume have
// separate canonical receipts. No database access or standalone dispatcher.
import assert from 'node:assert/strict';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

export async function installedGoalStatus({request,workspace,peer,transport,serviceSha256,releaseArtifactSha256}) {
  const {launches,stage2Frames,stage2Correlations} = peer;
  const dispatches = [];
  const good = async args => {
    const result = await request(args);
    assert.equal(result?.isError,false,result?.structuredContent?.error);
    assert.equal(result.structuredContent.ok,true);
    return result.structuredContent;
  };
  const receipt = {dispatches,serviceSha256,releaseArtifactSha256,
    canonicalProcess:true,canonicalWithheld:false,projectless:true,bound:true};
  const pauseReceipt = {...receipt, dispatches:[], committedOnce:false, withheldUnchanged:false};
  const stopReceipt = {...receipt, dispatches:[], committedOnce:false, withheldUnchanged:false};
  const resumeReceipt = {...receipt, dispatches:[], committedOnce:false, withheldUnchanged:false};
  const stop = async (args, label) => {
    const start = stage2Frames.length, before = launches.length;
    const stopped = await good({action:'goal_stop',...args});
    stopReceipt.dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,routedBinding:'relai_work:goal_stop',label:transport+' Goal Stop '+label,
      correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(before),['canonical']);
    assert.deepEqual([stopped.work_id,stopped.state,stopped.goalActive,stopped.chatLink?.state],
      [args.work_id,'stopped',false,'inactive']);
    assert.doesNotMatch(JSON.stringify(stopped),/"(?:owner|historyRevision|goalMutation|fence|principalFingerprint|binding|lease|pendingPrompt|pairingMarker|nextAction|dispatchReceipt|authRequired|nextAttemptAt)":/);
    return stopped;
  };
  let status;
  for (const mode of ['goal','loop']) {
    const scope = mode === 'loop' ? {workspace} : {};
    const objective = 'Observe the stopped installed '+mode+' fixture.';
    const began = await good({...scope,action:'begin',mode,strategy:'fixed',bootstrap:'none',
      title:'Installed '+mode+' status fixture',objective,steps:[{title:'Observe only',status:'pending'}]});
    const work_id = began.work_id;
    assert.match(work_id ?? '',/^[a-f0-9-]{36}$/);
    const pauseStart = stage2Frames.length, beforePause = launches.length;
    const paused = await good({action:'goal_pause',work_id,...(mode === 'goal' ? {mode} : {})});
    pauseReceipt.dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,pauseStart,{
      transport,routedBinding:'relai_work:goal_pause',label:transport+' Goal Pause '+mode,
      correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(beforePause),['canonical']);
    assert.deepEqual([paused.work_id,paused.mode,paused.strategy,paused.objective,paused.state,paused.goalActive,
      paused.revision,paused.chatLink?.state],[work_id,mode,'fixed',objective,'paused',false,2,'inactive']);
    assert.doesNotMatch(JSON.stringify(paused),/"(?:owner|historyRevision|goalMutation|fence|principalFingerprint|binding|lease|pendingPrompt|pairingMarker|nextAction|dispatchReceipt)":/);
    const stopped = await stop({mode,work_id},'paused '+mode);
    assert.equal(stopped.revision,paused.revision+1,'a separate Stop dispatch must observe the committed Pause');
    assert.equal(began.workspace,scope.workspace);
    assert.deepEqual([stopped.mode,stopped.objective],[mode,objective]);
    const frames = stage2Frames.length, children = launches.length;
    // Omit workspace for the bound call. Only the authorized Work owns it.
    status = {action:'goal_status',mode,work_id};
    const value = await good(status);
    dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,frames,{
      transport,routedBinding:'relai_work:goal_status',label:transport+' Goal Status '+mode,
      correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(children),['canonical']);
    assert.equal(value.work_id,work_id);
    assert.equal(value.mode,mode);
    assert.equal(value.strategy,'fixed');
    assert.equal(value.objective,objective);
    assert(Number.isSafeInteger(value.revision) && value.revision > 0);
    for (const name of ['modeAcknowledgement','state','goalActive','revision','chatLink',
      'successCriteria','brief','objectiveAchieved','evaluatorState','lastDecision','iterationCount',
      'helperFailureCount','noProgressCount','conversationId','continuationCount','retryCount','maxRetries']) {
      assert.deepEqual(value[name],stopped[name],'Goal Status changed '+name);
    }
    assert.doesNotMatch(JSON.stringify(value),/"(?:owner|historyRevision|principalFingerprint|binding|lease|pendingPrompt|pairingMarker|dispatchReceipt)":/);
    const resumeStart = stage2Frames.length, beforeResume = launches.length;
    const resumed = await good({action:'goal_resume',work_id,...(mode === 'goal' ? {mode} : {})});
    resumeReceipt.dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,resumeStart,{
      transport,routedBinding:'relai_work:goal_resume',label:transport+' Goal Resume '+mode,
      correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(beforeResume),['canonical']);
    assert.deepEqual([resumed.work_id,resumed.mode,resumed.objective,resumed.state,resumed.goalActive,
      resumed.revision,resumed.retryCount,resumed.helperFailureCount,resumed.noProgressCount,resumed.objectiveAchieved],
      [work_id,mode,objective,'monitoring',true,stopped.revision+1,0,0,0,false]);
    assert.doesNotMatch(JSON.stringify(resumed),/"(?:owner|historyRevision|goalMutation|fence|principalFingerprint|binding|lease|pendingPrompt|dispatchReceipt)":/);
    // Update changes only configuration, never activates an existing monitor.
    // This independent writer must see the committed Resume revision.
    const observed = await good({action:'goal_update',work_id,objective});
    assert.deepEqual([observed.work_id,observed.mode,observed.goalActive,observed.revision,observed.state],
      [work_id,mode,true,resumed.revision+1,'monitoring']);
  }
  resumeReceipt.committedOnce = true;
  pauseReceipt.committedOnce = true;
  const immediate = await good({action:'begin',mode:'loop',workspace,strategy:'fixed',bootstrap:'none',
    title:'Immediate Stop issuer',objective:'Stop exactly once without a preceding Pause.',
    steps:[{title:'Do not cancel Work',status:'pending'}]});
  assert.match(immediate.work_id ?? '',/^[a-f0-9-]{36}$/);
  const stopped = await stop({work_id:immediate.work_id},'active Loop');
  assert.deepEqual([stopped.mode,stopped.revision],['loop',2]);
  const repeated = await stop({work_id:immediate.work_id,mode:'loop'},'already stopped Loop');
  // Activity timings are per call. The durable Goal, including its
  // revision, must be identical even though a new request was admitted.
  for (const field of ['mode','revision','objective','strategy','brief','chatLink','continuationCount',
    'iterationCount','helperFailureCount','noProgressCount','state','goalActive','retryCount']) {
    assert.deepEqual(repeated[field],stopped[field],'Repeated Stop changed '+field);
  }
  stopReceipt.committedOnce = true;
  const objective = 'Withheld Pause and Stop must not change the controller.';
  const active = await good({action:'begin',mode:'goal',strategy:'fixed',bootstrap:'none',
    title:'Withheld Goal issuer',objective,steps:[{title:'Keep active',status:'pending'}]});
  assert.match(active.work_id ?? '',/^[a-f0-9-]{36}$/);
  return {receipt,pauseReceipt,stopReceipt,resumeReceipt, async checkWithheld() {
    const counts = [launches.length,stage2Frames.length];
    const denied = await request(status);
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(denied),/"(?:goalActive|modeAcknowledgement|chatLink|historyRevision)":|Observe the stopped installed/);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    receipt.canonicalWithheld = true;
    const inactive = await request({action:'goal_resume',work_id:immediate.work_id});
    assert.equal(inactive?.isError,true);
    assert.equal(inactive.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(inactive),/"(?:goalActive|modeAcknowledgement|chatLink|revision|goalMutation|historyRevision)":|Stop exactly once/);
    const unchangedStop = await good({action:'goal_update',work_id:immediate.work_id,objective:stopped.objective});
    assert.deepEqual([unchangedStop.work_id,unchangedStop.state,unchangedStop.goalActive,unchangedStop.revision],
      [immediate.work_id,'stopped',false,stopped.revision+1]);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    resumeReceipt.canonicalWithheld = resumeReceipt.withheldUnchanged = true;
    const work_id = active.work_id;
    for (const action of ['goal_pause','goal_stop']) {
      const refused = await request({action,work_id});
      assert.equal(refused?.isError,true);
      assert.equal(refused.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      assert.doesNotMatch(JSON.stringify(refused),/"(?:goalActive|modeAcknowledgement|chatLink|revision|goalMutation|historyRevision)":|Withheld Pause and Stop/);
      assert.deepEqual([launches.length,stage2Frames.length],counts);
    }
    // The existing public Update increments once but never resumes Pause
    // or Stop. An active revision two proves neither denied writer ran.
    const unchanged = await good({action:'goal_update',work_id,objective});
    assert.deepEqual([unchanged.work_id,unchanged.goalActive,unchanged.revision,unchanged.objective],
      [work_id,true,2,objective]);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    stopReceipt.canonicalWithheld = stopReceipt.withheldUnchanged = true;
    pauseReceipt.canonicalWithheld = pauseReceipt.withheldUnchanged = true;
  }};
}

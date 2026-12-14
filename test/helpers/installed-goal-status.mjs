// Credentials-free begin/stop are the stock issuer and public comparison.
// Pause and Status receive independent proofs. No direct database seed or standalone dispatcher.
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
    const stopped = await good({action:'goal_stop',mode,work_id});
    assert.equal(stopped.revision,paused.revision+1,'the ordinary Stop writer must observe the committed Pause');
    assert.equal(began.workspace,scope.workspace);
    assert.equal(stopped.work_id,work_id);
    assert.equal(stopped.goalActive,false);
    assert.equal(stopped.state,'stopped');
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
  }
  pauseReceipt.committedOnce = true;
  const active = await good({action:'begin',mode:'goal',strategy:'fixed',bootstrap:'none',
    title:'Withheld Pause issuer',objective:'Withheld Pause must not change the controller.',
    steps:[{title:'Keep active',status:'pending'}]});
  assert.match(active.work_id ?? '',/^[a-f0-9-]{36}$/);
  return {receipt,pauseReceipt, async checkWithheld() {
    const counts = [launches.length,stage2Frames.length];
    const denied = await request(status);
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(denied),/"(?:goalActive|modeAcknowledgement|chatLink|historyRevision)":|Observe the stopped installed/);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    receipt.canonicalWithheld = true;
    const work_id = active.work_id;
    const refused = await request({action:'goal_pause',work_id});
    assert.equal(refused?.isError,true);
    assert.equal(refused.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(refused),/"(?:goalActive|modeAcknowledgement|chatLink|revision|goalMutation|historyRevision)":|Withheld Pause must/);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    const stopped = await good({action:'goal_stop',mode:'goal',work_id});
    assert.deepEqual([stopped.work_id,stopped.state,stopped.revision],[work_id,'stopped',2]);
    pauseReceipt.canonicalWithheld = pauseReceipt.withheldUnchanged = true;
  }};
}

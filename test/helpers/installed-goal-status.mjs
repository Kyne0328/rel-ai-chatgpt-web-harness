// Credentials-free begin/stop are the stock issuer and public comparison.
// Only status is promoted. No direct database seed or standalone dispatcher.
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
  let status;
  for (const mode of ['goal','loop']) {
    const scope = mode === 'loop' ? {workspace} : {};
    const objective = 'Observe the stopped installed '+mode+' fixture.';
    const began = await good({...scope,action:'begin',mode,strategy:'fixed',bootstrap:'none',
      title:'Installed '+mode+' status fixture',objective,steps:[{title:'Observe only',status:'pending'}]});
    const work_id = began.work_id;
    assert.match(work_id ?? '',/^[a-f0-9-]{36}$/);
    const stopped = await good({action:'goal_stop',mode,work_id});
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
  return {receipt, async checkWithheld() {
    const counts = [launches.length,stage2Frames.length];
    const denied = await request(status);
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(denied),/"(?:goalActive|modeAcknowledgement|chatLink|historyRevision)":|Observe the stopped installed/);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    receipt.canonicalWithheld = true;
  }};
}

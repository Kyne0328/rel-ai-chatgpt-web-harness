// Credentials-free Begin issues real Work. The Goal and Work close actions have
// separate canonical receipts. Only stdio owner-loss checks read the exact
// disposable controller rows; all behavior is exercised through tools/call.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { observeInstalledBegin, waitForInstalledStage2Dispatch } from './http-test-server.mjs';

// Restoring the binary changes its pinned ctime. A new stdio process would
// have a different principal: compare only this issuer's durable row digests,
// not a fresh unauthorised process or any alternate Goal implementation.
function beginInventory(state) {
  const file = path.join(state,'durable-state.sqlite'), stat = fs.lstatSync(file);
  assert(stat.isFile() && stat.nlink === 1 && stat.uid === process.getuid() && (stat.mode & 0o077) === 0);
  const db = new DatabaseSync(file,{readOnly:true});
  try {
    const rows = db.prepare("SELECT id FROM task_history UNION ALL SELECT key FROM state_meta "
      + "WHERE key GLOB 'task_history_read_pending_v1:*' ORDER BY 1").all();
    return createHash('sha256').update(JSON.stringify(rows)).digest('hex');
  } finally { db.close(); }
}

function stdioGoalDigest(state,ids) {
  const file = path.join(state,'durable-state.sqlite'), stat = fs.lstatSync(file);
  assert(stat.isFile() && stat.nlink === 1 && stat.uid === process.getuid() && (stat.mode & 0o077) === 0);
  const db = new DatabaseSync(file,{readOnly:true});
  try {
    const rows = db.prepare('SELECT key,value FROM state_meta WHERE key IN (?,?,?,?,?,?) ORDER BY key')
      .all(...ids.flatMap(id => ['chatgpt_goal:'+id,'chatgpt_goal_link:'+id,'work_mode:'+id]));
    for (const id of ids) assert(rows.some(row => row.key === 'chatgpt_goal:'+id));
    return createHash('sha256').update(JSON.stringify(rows)).digest('hex');
  } finally { db.close(); }
}

export async function installedGoalStatus({request,workspace,peer,transport,serviceSha256,releaseArtifactSha256,state}) {
  const {launches,stage2Frames,stage2Correlations} = peer;
  const dispatches = [];
  const good = async args => {
    const before = launches.length;
    const result = args.action === 'begin'
      ? await observeInstalledBegin(peer,transport,beginReceipt.dispatches,() => request(args))
      : await request(args);
    if (args.action === 'goal_pause' && result?.isError === true) {
      // A private native refusal otherwise has one generic public message.
      // Never log a Work id, profile path, controller or arbitrary child text.
      const code = result.structuredContent?.errorCode;
      const reason = ['TASK_HISTORY_UNAVAILABLE','TASK_HISTORY_READ_IN_PROGRESS','TASK_HISTORY_HANDOFF_UNAVAILABLE',
        'NATIVE_ACTION_UNAVAILABLE','NATIVE_ACTION_OWNER_UNAVAILABLE','NATIVE_PROFILE_UNAVAILABLE',
        'NATIVE_ACTION_CANCELLED','GOAL_PAUSE_OUTCOME_UNKNOWN','AUTHORIZATION_DENIED'].includes(code) ? code : 'other';
      const scope = args.mode === 'goal' ? 'projectless' : 'bound';
      const owner = launches.length === before ? 'not observed' : launches.length === before + 1
        && launches[before] === 'canonical' ? 'canonical' : 'unexpected';
      assert.fail(transport+' Goal Pause '+scope+' failed: '+reason+'; owner '+owner);
    }
    assert.equal(result?.isError,false,result?.structuredContent?.error);
    assert.equal(result.structuredContent.ok,true);
    return result.structuredContent;
  };
  const receipt = {dispatches,serviceSha256,releaseArtifactSha256,
    canonicalProcess:true,canonicalWithheld:false,projectless:true,bound:true};
  const beginReceipt = {...receipt,dispatches:[],withheldUnchanged:false};
  const pauseReceipt = {...receipt, dispatches:[], committedOnce:false, withheldUnchanged:false};
  const stopReceipt = {...receipt, dispatches:[], committedOnce:false, withheldUnchanged:false};
  const resumeReceipt = {...receipt, dispatches:[], committedOnce:false, withheldUnchanged:false};
  const updateReceipt = {...receipt, dispatches:[], restored:[], committedOnce:false, withheldUnchanged:false};
  const finishReceipt = {...receipt,dispatches:[],iterationOnly:false,withheldUnchanged:false};
  const completeReceipt = {...receipt,dispatches:[],loopClosed:false,duplicate:false,evidenceRequired:false,withheldUnchanged:false};
  const verified = async (args, label, frames, allowGit = false) => {
    const start = stage2Frames.length, before = launches.length;
    const value = await good(args);
    frames.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,routedBinding:'relai_work:'+args.action,label:transport+' Goal '+label,
      correlations:stage2Correlations
    }));
    // A workspace close can perform the ordinary residual-file observation.
    // Never count Git as an owner, or accept any additional executable.
    const owners = launches.slice(before).filter(kind => !allowGit || kind !== 'git-observation');
    assert.deepEqual(owners,['canonical']);
    assert.doesNotMatch(JSON.stringify(value),/"(?:owner|historyRevision|goalMutation|fence|principalFingerprint|binding|lease|pendingPrompt|dispatchReceipt)":/);
    return value;
  };
  const update = args => verified({action:'goal_update',...args},'Update',updateReceipt.dispatches);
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
    const revised = 'Revised installed '+mode+' scope.';
    const observed = await update({work_id,objective:revised,successCriteria:[' Inspect only ']});
    assert.deepEqual([observed.objective,observed.successCriteria],[revised,['Inspect only']]);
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
  // A mode change on an existing stopped Loop must not borrow Resume.
  const revised = await update({work_id:immediate.work_id,mode:'goal',objective:'Revise without waking'});
  assert.deepEqual([revised.work_id,revised.mode,revised.state,revised.goalActive,revised.revision,revised.objective],
    [immediate.work_id,'goal','stopped',false,stopped.revision+1,'Revise without waking']);
  updateReceipt.committedOnce = true;
  const normal = await good({action:'begin',mode:'normal',workspace,bootstrap:'none',
    title:'Normal Work activation',steps:[{title:'Scope fixture',status:'pending'}]});
  const brief = 'bounded '.repeat(250);
  const criteria = Array.from({length:12},(_,i) => ('Condition '+i+': ').padEnd(300,'x'));
  const created = await update({work_id:normal.work_id,mode:'loop',objective:'Enable inert loop',brief,successCriteria:criteria});
  assert.deepEqual([created.work_id,created.mode,created.strategy,created.objective,created.brief,created.successCriteria,
    created.goalActive,created.state,created.revision],
  [normal.work_id,'loop','adaptive','Enable inert loop',brief,criteria,true,'linking',1]);
  // Finish can end an ordinary Work or record a Loop iteration. Complete
  // can close the same Loop, but may not override missing adaptive evidence.
  const close = async (action, target, proof, label) => {
    const body = await verified({action,work_id:target.work_id,summary:label},label,proof.dispatches,Boolean(target.workspace));
    assert.equal(body.work_id,target.work_id);
    assert.doesNotMatch(JSON.stringify(body),/"(?:finishRequest|finishFacts|epoch|kind|workPhase|clearRevision)":/);
    return body;
  };
  const plain = await good({action:'begin',mode:'normal',bootstrap:'none',title:'Ordinary Finish issuer'});
  assert.equal(plain.workspace,undefined);
  const finished = await close('finish',plain,finishReceipt,'Ordinary completion');
  assert.deepEqual([finished.completionKnown,finished.completionSource,finished.duplicate,finished.endReason],
    [true,'relai_work:finish',false,'explicit_completion']);
  const loop = await good({action:'begin',mode:'loop',workspace,strategy:'fixed',bootstrap:'none',
    title:'Loop completion issuer',objective:'Close only on explicit Complete.',steps:[{title:'Observe once',status:'pending'}]});
  assert.equal(loop.workspace,workspace);
  const iteration = await close('finish',loop,finishReceipt,'One iteration only');
  assert.deepEqual([iteration.completionKnown,iteration.completionSource,iteration.iterationCompleted,iteration.iterationCount,iteration.endReason],
    [false,'relai_work:finish',true,1,'loop_iteration']);
  finishReceipt.iterationOnly = true;
  const closed = await close('complete',loop,completeReceipt,'Explicit Loop closure');
  assert.deepEqual([closed.completionKnown,closed.completionSource,closed.duplicate,closed.endReason],
    [true,'relai_work:complete',false,'explicit_completion']);
  completeReceipt.loopClosed = true;
  const duplicate = await close('complete',loop,completeReceipt,'No second completion');
  assert.deepEqual([duplicate.completionKnown,duplicate.duplicate,duplicate.summary],[true,true,closed.summary]);
  completeReceipt.duplicate = true;
  const adaptive = await good({action:'begin',mode:'goal',strategy:'adaptive',bootstrap:'none',
    title:'Adaptive completion issuer',objective:'Require evidence before closure.',steps:[{title:'Not yet verified',status:'pending'}]});
  const pending = await close('complete',adaptive,completeReceipt,'Evidence is not yet available');
  assert.deepEqual([pending.completionKnown,pending.completionPending,pending.completionSource,pending.mode],
    [false,true,'relai_work:complete','goal']);
  completeReceipt.evidenceRequired = true;
  const objective = 'Withheld Pause and Stop must not change the controller.';
  const active = await good({action:'begin',mode:'goal',strategy:'fixed',bootstrap:'none',
    title:'Withheld Goal issuer',objective,steps:[{title:'Keep active',status:'pending'}]});
  assert.match(active.work_id ?? '',/^[a-f0-9-]{36}$/);
  return {receipt,beginReceipt,pauseReceipt,stopReceipt,resumeReceipt,updateReceipt,finishReceipt,completeReceipt, async checkWithheld() {
    const ids = [immediate.work_id,active.work_id];
    const before = transport === 'stdio' ? stdioGoalDigest(state,ids) : null;
    const counts = [launches.length,stage2Frames.length];
    const beforeBegin = beginInventory(state);
    const noBegin = await request({action:'begin',mode:'normal',bootstrap:'none',title:'Withheld Work issuer'});
    assert.equal(noBegin?.isError,true);
    assert.equal(noBegin.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(noBegin),/"(?:work_id|plan|epoch|seed|dispatchReceipt|principalFingerprint)":/);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    assert.equal(beginInventory(state),beforeBegin,'withheld Begin created a task or left authority pending');
    beginReceipt.canonicalWithheld = beginReceipt.withheldUnchanged = true;
    const denied = await request(status);
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(denied),/"(?:goalActive|modeAcknowledgement|chatLink|historyRevision)":|Observe the stopped installed/);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    receipt.canonicalWithheld = true;
    const inactive = await request({action:'goal_resume',work_id:immediate.work_id});
    assert.equal(inactive?.isError,true);
    assert.equal(inactive.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(inactive),/"(?:goalActive|modeAcknowledgement|chatLink|revision|goalMutation|historyRevision)":|Stop exactly once|Revise without waking/);
    const deniedUpdate = await request({action:'goal_update',work_id:immediate.work_id,objective:'Forbidden change'});
    assert.equal(deniedUpdate?.isError,true);
    assert.equal(deniedUpdate.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.doesNotMatch(JSON.stringify(deniedUpdate),/"(?:goalActive|modeAcknowledgement|chatLink|revision|goalMutation|historyRevision)":|Stop exactly once|Revise without waking|Forbidden change/);
    assert.deepEqual([launches.length,stage2Frames.length],counts);
    resumeReceipt.canonicalWithheld = updateReceipt.canonicalWithheld = true;
    const work_id = active.work_id;
    for (const [action,proof] of [['finish',finishReceipt],['complete',completeReceipt]]) {
      const deniedClose = await request({action,work_id,summary:'Do not close this work'});
      assert.equal(deniedClose?.isError,true);
      assert.equal(deniedClose.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      assert.doesNotMatch(JSON.stringify(deniedClose),/"(?:completionKnown|completionSource|iterationCompleted|finishRequest|finishFacts|processCleanup|dispatchReceipt)":/);
      assert.deepEqual([launches.length,stage2Frames.length],counts);
      proof.canonicalWithheld = true;
    }
    for (const action of ['goal_pause','goal_stop']) {
      const refused = await request({action,work_id});
      assert.equal(refused?.isError,true);
      assert.equal(refused.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      assert.doesNotMatch(JSON.stringify(refused),/"(?:goalActive|modeAcknowledgement|chatLink|revision|goalMutation|historyRevision)":|Withheld Pause and Stop/);
      assert.deepEqual([launches.length,stage2Frames.length],counts);
    }
    stopReceipt.canonicalWithheld = pauseReceipt.canonicalWithheld = true;
    if (transport === 'stdio') {
      assert.equal(stdioGoalDigest(state,ids),before,'withheld stdio Goal request changed durable state');
      for (const proof of [pauseReceipt,stopReceipt,resumeReceipt,updateReceipt,finishReceipt,completeReceipt]) proof.withheldUnchanged = true;
    }
  }, async checkRestored() {
    // No independent Node reader remains. Restore the exact same owner first;
    // check the untouched revisions through public Status before any new write.
    assert.equal(transport,'streamable-http');
    assert.equal(updateReceipt.canonicalWithheld,true);
    const read = work_id => verified({action:'goal_status',work_id},'Status after restore',updateReceipt.restored);
    const inactive = await read(immediate.work_id);
    assert.deepEqual([inactive.work_id,inactive.state,inactive.goalActive,inactive.revision,inactive.objective],
      [immediate.work_id,'stopped',false,revised.revision,revised.objective]);
    const unchanged = await read(active.work_id);
    assert.deepEqual([unchanged.work_id,unchanged.goalActive,unchanged.revision,unchanged.objective],
      [active.work_id,true,1,objective]);
    for (const proof of [pauseReceipt,stopReceipt,resumeReceipt,updateReceipt,finishReceipt,completeReceipt]) proof.withheldUnchanged = true;
  }};
}

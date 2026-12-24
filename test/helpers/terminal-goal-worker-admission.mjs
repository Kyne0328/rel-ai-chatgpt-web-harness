// Runs as a preload in one child test process and that process's real history
// worker. Freeze only this test's ordinary WAL transaction after BEGIN.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {DatabaseSync} from 'node:sqlite';
import path from 'node:path';
import {setImmediate as nextTurn} from 'node:timers/promises';
import {fileURLToPath} from 'node:url';
import {getEnvironmentData,isMainThread,setEnvironmentData} from 'node:worker_threads';

const file = fileURLToPath(import.meta.url);
const key = 'relai-test-terminal-goal-work-writer';

export function checkTerminalGoalWorkerAdmission(stateDir) {
  execFileSync(process.execPath, ['--import', file, file, stateDir], {timeout: 15_000, stdio: 'inherit'});
}

const control = getEnvironmentData(key);
if (!isMainThread && control) {
  const flags = new Int32Array(control.flags);
  const execute = DatabaseSync.prototype.exec;
  DatabaseSync.prototype.exec = function (sql) {
    const result = execute.call(this,sql);
    if (sql === 'BEGIN IMMEDIATE' && path.resolve(this.location() || '') === control.database) {
      const stage = Atomics.add(flags,0,1) + 1;
      Atomics.notify(flags,0);
      for (;;) {
        const released = Atomics.load(flags,1);
        if (released >= stage) break;
        if (Atomics.wait(flags,1,released,5000) === 'timed-out') throw new Error('Owned writer fixture was not released.');
      }
    }
    return result;
  };
}

if (isMainThread && process.argv[1] === file) {
  const {stateDatabasePath} = await import('../../src/stateDatabase.ts');
  const {getTaskHistoryDir,writeSessionAsync} = await import('../../src/taskHistoryStorage.ts');
  const {saveGoal,loadGoal} = await import('../../src/chatgptGoalState.js');
  const {finishGoalMonitor} = await import('../../src/chatgptGoalMode.js');
  const config = {stateDir:process.argv[2]};
  const database = path.resolve(stateDatabasePath(config));
  const flags = new Int32Array(new SharedArrayBuffer(8));
  setEnvironmentData(key,{flags:flags.buffer,database});
  const waitForStage = async stage => {
    for (;;) {
      const at = Atomics.load(flags,0);
      if (at >= stage) return;
      const waiting = Atomics.waitAsync(flags,0,at,3000);
      assert.notEqual(await waiting.value,'timed-out','The actual history worker did not begin.');
    }
  };
  const release = stage => {Atomics.store(flags,1,stage); Atomics.notify(flags,1);};
  const queue = id => writeSessionAsync(getTaskHistoryDir(config),{
    id,status:'running',createdAt:new Date().toISOString(),updatedAt:new Date().toISOString()
  });
  const goal = saveGoal(config,{workId:'fixture-goal',owner:'fixture',mode:'loop',strategy:'fixed',
    active:false,state:'stopped',objective:'Complete one isolated Goal.'});
  const current = () => loadGoal(config,goal.workId);
  const finish = options => finishGoalMonitor(config,goal.workId,goal.revision,options);
  const writes = [queue('fixture-history-first')];
  let completion;
  try {
    await waitForStage(1);
    const controller = new AbortController();
    const cancelled = finish({signal:controller.signal});
    const reason = new Error('Cancelled while draining the known history worker.');
    controller.abort(reason);
    await assert.rejects(cancelled,error => error === reason);
    assert.deepEqual(current(),goal);

    completion = finish();
    let outcome;
    void completion.then(() => {outcome = 'finished';}, error => {outcome = error;});
    // The worker cannot leave its exact transaction at this event-loop
    // boundary. Before the fix this observes SQLITE_BUSY at terminal BEGIN.
    await nextTurn();
    assert.equal(outcome,undefined,'Goal must not admit before the local worker acknowledges its transaction.');
    writes.push(queue('fixture-history-follower'));
    release(1);
    await waitForStage(2);
    await writes[0];
    assert.deepEqual(current(),goal,'The first acknowledgement must not overtake a queued same-profile write.');
    release(2);
    assert.equal((await completion).revision,goal.revision + 1);
    assert.equal(current().state,'finished');
  } finally {
    release(2);
    await Promise.allSettled([...writes,...(completion ? [completion] : [])]);
  }

  // An untracked competing connection must not be retried or rewrite a
  // durable Goal. Never adopt it as if it had a local worker acknowledgement.
  const external = new DatabaseSync(database,{timeout:0});
  try {
    external.exec('BEGIN IMMEDIATE');
    await assert.rejects(finishGoalMonitor(config,goal.workId,goal.revision + 1),
      error => error.errcode === 5 && error.stack.includes('useStateConnection'));
    assert.equal(current().revision,goal.revision + 1);
  } finally {
    external.close();
  }
}

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { installDeterministicHostMemory } from './helpers/deterministic-host-memory.mjs';
import { checkCancellationWorkerAdmission } from './helpers/terminal-goal-worker-admission.mjs';
import { flushAuditWrites } from '../src/audit.js';
import { flushLocalAnalytics } from '../src/localAnalytics.js';
import { clearCancelledSessionPolicy, clearSessionPolicy } from '../src/policyResolver.js';
import { setStateMeta, stateDatabasePath, withStateDatabase } from '../src/stateDatabase.ts';
import { isProcessTreeAlive } from '../src/process.ts';
import { stopAllManagedProcesses } from '../src/processManager.js';
import { repositoryIntelligence } from '../src/repository/intelligence/service.js';
import { flushTaskHistoryPersistence, withTaskHistoryPersistenceBarrier } from '../src/taskHistoryStore.ts';
import { resetTaskHistoryCaches } from '../src/taskHistoryStorage.ts';
import { OPERATION_IDS as OP } from '../src/tools/operationIds.js';
import { isTerminalTaskReference } from '../src/tools/task.js';
import { createOutputSpillWriter } from '../src/outputSpill.js';
import { createToolActivityTracker, resetToolActivity } from '../src/toolActivity.js';

let now = 1000;
const phases = [];
const tracker = createToolActivityTracker({ idleMs: 60_000, now: () => now });
tracker.onToolActivity(event => phases.push(event.phase));
const start = tracker.beginConnectorToolCall({ tool: 'relai_work', internalOperation: 'work.begin', workspace: 'repo', createTask: true });
const taskId = start.taskId;
start({ ok: true });
now = 2000;
const active = tracker.beginConnectorToolCall({ tool: 'relai_validate', internalOperation: 'validate.checks', workspace: 'repo', taskId });
active.update({
  status: 'validating',
  currentStage: 'Validating 1 of 3',
  currentActivity: 'First check passed.',
  progress: { mode: 'determinate', completedUnits: 1, totalUnits: 3, source: 'validation', label: '1 of 3 checks' }
});
assert.equal(active.signal.aborted, false);
assert.throws(() => tracker.cancelTask('unrelated-task', { reason: 'wrong task' }), error => error?.code === 'TASK_NOT_FOUND');
now = 3000;
const cancelled = tracker.cancelTask(taskId, { reason: 'Stop token=synthetic-cancel-secret now.', initiator: 'test' });
assert.equal(cancelled.status, 'cancelling');
assert.equal(cancelled.duplicate, false);
assert.equal(cancelled.progress.completedUnits, 1);
assert.equal(cancelled.progress.totalUnits, 3);
assert.equal(cancelled.endedAt, null, 'cancellation must not publish a terminal timestamp before owned work settles');
assert.equal(cancelled.cancelledAt, null, 'cancellation must not claim completion while an operation is still stopping');
assert.equal(active.signal.aborted, true);
assert.doesNotMatch(cancelled.terminalReason, /synthetic-cancel-secret/);
assert.equal(tracker.cancelTask(taskId, { reason: 'duplicate' }).duplicate, true);
assert.throws(() => active.requestCompletion({ summary: 'must not complete' }), error => error?.code === 'INVALID_TASK_STATE');
assert.throws(
  () => tracker.beginConnectorToolCall({ tool: 'relai_read', internalOperation: OP.READ, workspace: 'repo', taskId }),
  error => error?.code === 'INVALID_TASK_STATE',
  'new task work must not start after cancellation is requested'
);
active({ ok: false, error: 'Operation cancelled.', activity: { status: 'cancelled', summary: 'Validation cancelled.' } });
const final = tracker.getToolActivity();
assert.equal(final.state, 'idle');
assert.equal(final.lastTask.status, 'cancelled');
assert.equal(final.lastTask.endReason, 'explicit_cancellation');
assert.equal(final.lastTask.endedAt, 3000);
assert.equal(final.lastTask.cancelledAt, 3000);
assert.equal(final.lastTask.progress.completedUnits, 1);
assert.equal(final.lastTask.progress.totalUnits, 3);
assert.equal(phases.filter(phase => phase === 'cancelled').length, 1, 'cancellation must emit one terminal lifecycle transition');

const stopTracker = createToolActivityTracker({ idleMs: 60_000, now: () => now });
const stopStart = stopTracker.beginConnectorToolCall({ tool: 'relai_work', internalOperation: OP.WORK_BEGIN, workspace: 'repo', createTask: true });
const stopTaskId = stopStart.taskId;
stopStart({ ok: true });
const firstOperation = stopTracker.beginConnectorToolCall({ tool: 'relai_exec', internalOperation: OP.EXEC, workspace: 'repo', taskId: stopTaskId });
const secondOperation = stopTracker.beginConnectorToolCall({ tool: 'relai_read', internalOperation: OP.READ, workspace: 'repo', taskId: stopTaskId });
const stoppedOne = stopTracker.stopTaskOperations(stopTaskId, { operationId: firstOperation.operationId, reason: 'Stop only the hanging command.' });
assert.equal(stoppedOne.stoppedOperationCount, 1);
assert.deepEqual(stoppedOne.stoppedOperationIds, [firstOperation.operationId]);
assert.equal(firstOperation.signal.aborted, true);
assert.equal(secondOperation.signal.aborted, false, 'stopping one operation must not abort sibling operations or the task');
assert.notEqual(stopTracker.getToolActivity().tasks.find(task => task.taskId === stopTaskId)?.status, 'cancelled');
firstOperation({ ok: false, cancelled: true });
const stoppedRest = stopTracker.stopTaskOperations(stopTaskId, { reason: 'Stop remaining finite work.' });
assert.equal(stoppedRest.stoppedOperationCount, 1);
assert.equal(secondOperation.signal.aborted, true);
secondOperation({ ok: false, cancelled: true });

const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-task-cancellation-'));
const workspace = path.join(temp, 'workspace');
const stateDir = path.join(temp, 'state');
const configPath = path.join(temp, 'config.json');
const previousConfig = process.env.REL_AI_MCP_CONFIG;
assert.equal(isTerminalTaskReference({ status: 'cancelled' }, OP.PROCESS_STOP), true);
assert.equal(isTerminalTaskReference({ status: 'completed' }, OP.UI, { action: 'stop' }), true);
assert.equal(isTerminalTaskReference({ status: 'cancelled' }, OP.UI, { action: 'snapshot' }), false);
assert.equal(isTerminalTaskReference({ status: 'completed' }, OP.READ, { outputRef: 'spill_fixture' }), true);
assert.equal(isTerminalTaskReference({ status: 'cancelled' }, OP.READ, { outputRef: 'spill_fixture', byteOffset: 0 }), true);
for (const args of [{}, { outputRef: '' }, { outputRef: ' ' }, { paths: ['package.json'] },
  { outputRef: 'spill_fixture', paths: ['package.json'] }, { outputRef: 'spill_fixture', skill: 'fixture' },
  { outputRef: 'spill_fixture', ranges: [] }, { outputRef: 'spill_fixture', root: '.' }]) {
  assert.equal(isTerminalTaskReference({ status: 'completed' }, OP.READ, args), false);
}
fs.mkdirSync(workspace, { recursive: true });
fs.writeFileSync(path.join(workspace, 'package.json'), JSON.stringify({ name: 'cancel-fixture' }));
fs.writeFileSync(configPath, JSON.stringify({
  version: 3,
  stateDir,
  auditLogPath: path.join(stateDir, 'audit.jsonl'),
  workspaces: { app: { path: workspace, commands: {}, testCommands: {} } }
}, null, 2));
process.env.REL_AI_MCP_CONFIG = configPath;
// Assume 16 GiB total / 12 GiB available; test cancellation, not host pressure.
const restoreMemory = installDeterministicHostMemory();

async function checkCancellationMarkerContention() {
  const config = { stateDir: path.join(temp, 'policy-contention') };
  withStateDatabase(config, db => {
    setStateMeta(db, 'session_policies_legacy_migrated_v1', '1');
    const seed = db.prepare('INSERT INTO session_policies(workspace,task_id,updated_at_ms,payload) VALUES(?,?,?,?)');
    for (const id of ['cancelled', 'other']) seed.run('app', id, Date.now(), '{}');
  }, { transaction: true });
  const holder = new DatabaseSync(stateDatabasePath(config));
  const busy = error => (error.errcode & 0xff) === 5;
  try {
    holder.exec('PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE');
    // A cold marker read really is BUSY, not an absent migration or a no-op.
    assert.throws(() => clearSessionPolicy(config, 'app', 'cancelled'), busy);
    await assert.rejects(clearCancelledSessionPolicy(config, 'app', 'cancelled'), busy);
    assert.equal(holder.prepare('SELECT count(*) AS n FROM session_policies').get().n, 2);
    const pending = clearCancelledSessionPolicy(config, 'app', 'cancelled');
    holder.close();
    assert.deepEqual(await pending, { cleared: true });
    const kept = withStateDatabase(config, db => db.prepare('SELECT task_id FROM session_policies').all(), { readonly: true });
    assert.deepEqual(kept.map(row => row.task_id), ['other']);
  } finally {
    if (holder.isOpen) holder.close();
  }
}

try {
  await checkCancellationMarkerContention();
  checkCancellationWorkerAdmission(path.join(temp, 'policy-worker-admission'));
  const { callTool: rawCallTool } = await import('../src/tools.js');
  const callTool = (name, args, context = {}) => rawCallTool(name, args, { principal: 'local:trusted', ...context });
  const { readTaskHistorySession } = await import('../src/taskHistoryStore.ts');
  const { readAudit } = await import('../src/audit.js');
  const { fallbackExecutionStatus, startFallbackExecution } = await import('../src/mcp/fallbackExecutions.js');
  resetToolActivity();
  const context = { publicHttpOnly: true, requestId: 'cancel-test' };
  const started = await callTool('relai_work', { mode: 'normal', action: 'begin', workspace: 'app', title: 'Cancelable task' }, context);
  assert.equal(started.status, 'planning');
  await callTool('relai_work', { action: 'plan', workspace: 'app', work_id: started.work_id,
    steps: [{ id: 'retain-output', title: 'Retain task output', status: 'in_progress' }] }, context);
  const outputWriter = createOutputSpillWriter({ stateDir }, started.work_id);
  outputWriter.start(Buffer.from('retained cancellation output'));
  const retainedOutput = await outputWriter.finish();
  assert.ok(retainedOutput.outputRef);
  const managed = await callTool('relai_process', {
    action: 'start',
    workspace: 'app',
    work_id: started.work_id,
    executable: process.execPath,
    argv: ['-e', 'setInterval(() => {}, 1000)'],
    kind: 'service',
    purpose: 'Verify terminal task cleanup.',
    startupWaitMs: 20
  }, context);
  assert.equal(managed.status, 'running');
  let fallbackAbortObserved = false;
  let releaseFallback = null;
  const fallbackConfig = { stateDir, auditLogPath: path.join(stateDir, 'audit.jsonl') };
  // Match production admission even when the managed process call left a
  // task-history worker write in flight.
  const fallback = await withTaskHistoryPersistenceBarrier(fallbackConfig, started.work_id, () => startFallbackExecution({
    config: fallbackConfig,
    workId: started.work_id,
    tool: 'relai_validate',
    workspace: 'app',
    signature: 'task-cancellation-fallback',
    run: signal => new Promise(resolve => {
      releaseFallback = () => resolve({ isError: true, structuredContent: { ok: false, cancelled: true } });
      const observeAbort = () => { fallbackAbortObserved = true; };
      if (signal.aborted) observeAbort();
      else signal.addEventListener('abort', observeAbort, { once: true });
    })
  }));
  const result = await callTool('relai_work', { action: 'cancel',
    workspace: 'app',
    work_id: started.work_id,
    reason: 'User stopped this work.'
  }, context);
  assert.equal(result.ok, true);
  assert.equal(result.work_id, started.work_id);
  assert.equal(result.status, 'cancelling');
  assert.equal(result.duplicate, false);
  assert.equal(result.endReason, 'cancellation_requested');
  assert.equal(result.endedAt, undefined, 'nonterminal cancellation must not publish a terminal timestamp');
  assert.equal(fallbackAbortObserved, true, 'relai_work cancel must abort detached fallback execution, not only the logical task tracker');
  const stoppingFallback = fallbackExecutionStatus(started.work_id);
  assert.equal(stoppingFallback.status, 'running', 'task cancellation must remain nonterminal while detached work has not settled');
  assert.equal(stoppingFallback.stopping, true);
  releaseFallback();
  await fallback.record.promise;
  await Promise.resolve();
  assert.equal(fallbackExecutionStatus(started.work_id).status, 'cancelled');
  const stopped = await callTool('relai_process', {
    action: 'stop',
    workspace: 'app',
    work_id: started.work_id,
    processId: managed.processId,
    graceMs: 0
  }, context);
  assert.equal(stopped.status, 'stopped', 'terminal task identity must remain usable for owned resource cleanup');
  assert.equal(isProcessTreeAlive(stopped.pid), false, 'managed process stop must not report stopped while its PID is still alive');

  const persisted = readTaskHistorySession({ stateDir, auditLogPath: path.join(stateDir, 'audit.jsonl') }, started.work_id);
  assert.equal(persisted.status, 'cancelled');
  assert.equal(persisted.endReason, 'explicit_cancellation');
  assert.ok(persisted.endedAt);
  assert.equal(persisted.progress.percentage === 100, false, 'cancelled work must not be fabricated as complete');

  const duplicate = await callTool('relai_work', { action: 'cancel',
    workspace: 'app', work_id: started.work_id, reason: 'Retry'
  }, context);
  assert.equal(duplicate.duplicate, true);
  await flushTaskHistoryPersistence();
  const retried = readTaskHistorySession(fallbackConfig, started.work_id);
  for (const key of ['endedAt', 'cancelledAt', 'terminalReason', 'endReason', 'durationMs', 'plan']) {
    assert.deepEqual(retried[key], persisted[key], 'duplicate cancellation must preserve ' + key);
  }
  const completedTask = await callTool('relai_work', { mode: 'normal', action: 'begin', workspace: 'app', title: 'Retained completed output' }, context);
  await callTool('relai_work', { action: 'plan', workspace: 'app', work_id: completedTask.work_id,
    steps: [{ id: 'retain-output', title: 'Retain task output', status: 'completed' }] }, context);
  const completedWriter = createOutputSpillWriter({ stateDir }, completedTask.work_id);
  completedWriter.start(Buffer.from('retained completion output'));
  const completedOutput = await completedWriter.finish();
  await callTool('relai_work', { action: 'finish', workspace: 'app', work_id: completedTask.work_id,
    summary: 'Retained output fixture complete.' }, context);
  for (const [workId, outputRef, expectedStatus, expectedContent] of [
    [started.work_id, retainedOutput.outputRef, 'cancelled', 'retained cancellation output'],
    [completedTask.work_id, completedOutput.outputRef, 'completed', 'retained completion output']
  ]) {
    const beforeRead = readTaskHistorySession(fallbackConfig, workId);
    const retained = await callTool('relai_read', { workspace: 'app', work_id: workId, outputRef,
      byteOffset: 0, maxBytes: 1024, guidanceMode: 'none' }, context);
    assert.equal(retained.items[0].content, expectedContent);
    await flushTaskHistoryPersistence();
    const afterRead = readTaskHistorySession(fallbackConfig, workId);
    assert.equal(afterRead.status, expectedStatus, 'reading retained output must not revive terminal work');
    for (const field of ['endedAt', 'completedAt', 'cancelledAt', 'durationMs', 'plan']) {
      assert.deepEqual(afterRead[field], beforeRead[field], `retained output reads must preserve ${field}`);
    }
    await assert.rejects(() => callTool('relai_read', { workspace: 'app', work_id: workId, outputRef,
      taskProgress: { id: 'retain-output', status: 'pending' }
    }, context), error => error.code === 'INVALID_TASK_STATE');
    await flushTaskHistoryPersistence();
    const afterRejectedProgress = readTaskHistorySession(fallbackConfig, workId);
    for (const field of ['status', 'endedAt', 'completedAt', 'cancelledAt', 'durationMs', 'plan']) {
      assert.deepEqual(afterRejectedProgress[field], beforeRead[field], `rejected terminal progress must preserve ${field}`);
    }
    await assert.rejects(() => callTool('relai_read', { workspace: 'app', work_id: workId, outputRef },
      { ...context, principal: 'different-owner' }), error => error.code === 'TASK_NOT_FOUND');
    await assert.rejects(() => callTool('relai_read', { workspace: 'app', work_id: workId, paths: ['package.json'] }, context),
      error => error.code === 'INVALID_TASK_STATE');
  }
  await assert.rejects(
    () => callTool('relai_read', { workspace: 'app', work_id: started.work_id, paths: ['package.json'] }, context),
    error => error?.code === 'INVALID_TASK_STATE'
  );
  await assert.rejects(
    () => callTool('relai_work', { action: 'cancel', workspace: 'app', work_id: 'unknown-task', reason: 'Wrong target' }, context),
    error => error?.code === 'TASK_NOT_FOUND'
  );
  let cancellationRequestedAudit = false;
  let cancellationCommittedAudit = false;
  for (let index = 0; index < 100 && !cancellationCommittedAudit; index += 1) {
    await flushAuditWrites();
    const audit = readAudit({ stateDir, auditLogPath: path.join(stateDir, 'audit.jsonl') }, { limit: 100 });
    cancellationRequestedAudit = audit.entries.some(entry => entry.taskId === started.work_id && entry.eventType === 'task.cancellation.requested');
    cancellationCommittedAudit = audit.entries.some(entry => entry.taskId === started.work_id && entry.eventType === 'task.cancellation.committed');
    if (!cancellationCommittedAudit) await new Promise(resolve => setTimeout(resolve, 10));
  }
  assert.equal(cancellationRequestedAudit, true, 'two-phase cancellation must preserve the initial cancellation-request audit event');
  assert.equal(cancellationCommittedAudit, true, 'deferred task cancellation must persist a terminal cancellation audit event after owned work settles');
} finally {
  try {
    await stopAllManagedProcesses({ stateDir }).catch(() => {});
    await flushAuditWrites();
    await flushTaskHistoryPersistence();
    await flushLocalAnalytics();
    await repositoryIntelligence.shutdown();
    resetTaskHistoryCaches();
    resetToolActivity();
    if (previousConfig == null) delete process.env.REL_AI_MCP_CONFIG;
    else process.env.REL_AI_MCP_CONFIG = previousConfig;
    await fs.promises.rm(temp, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  } finally {
    restoreMemory();
  }
}

console.log('Explicit logical-task cancellation is exact, idempotent, terminal, persistent, and preserves partial progress.');

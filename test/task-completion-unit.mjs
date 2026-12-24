import { callTool as rawCallTool } from "../src/tools.js";
import { getToolActivity, onToolActivity, resetToolActivity, runWithToolActivity } from "../src/toolActivity.js";
import { readConfig } from "../src/config.js";
import { flushAuditWrites, getAuditPath, readAudit } from "../src/audit.js";
import { flushLocalAnalytics, readLocalUsageSnapshot } from "../src/localAnalytics.js";
import { repositoryIntelligence } from "../src/repository/intelligence/service.js";
import { resetTaskHistoryCaches } from "../src/taskHistoryStorage.ts";
import { flushTaskHistoryPersistence, readTaskHistorySessionRecord, withTaskHistoryPersistenceBarrier } from "../src/taskHistoryStore.ts";
import { startFallbackExecution, resetFallbackExecutions } from "../src/mcp/fallbackExecutions.js";
import { principalFingerprint } from "../src/mcp/principal.ts";
import { toolResult } from "../src/mcp/results.js";
import { invokeRelaiTool } from '../src/mcp/toolInvocation.js';
import { validateToolOutput } from '../src/tools/outputValidation.js';
import { readSessionPolicy } from "../src/policyResolver.js";
import { readTaskIntegrity, recordTaskIntegrityEvent } from '../src/taskIntegrity.ts';
import { taskEphemeralDirectory } from '../src/taskEphemeral.ts';
import { openStateDatabase, StateJournalModeBusyError, stateDatabasePath, withStateDatabase, withStateDatabaseAfterJournalReady } from '../src/stateDatabase.ts';
import { observeTaskHistoryClearRevision, readCommittedTaskHistoryAuthority } from '../src/taskHistoryStorage.ts';
import { DatabaseSync } from 'node:sqlite';
import { registerHooks } from 'node:module';
import { HANDLERS } from '../src/tools/handlers.js';
import { checkTerminalGoalWorkerAdmission } from './helpers/terminal-goal-worker-admission.mjs';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const callTool = (name, args, context = {}) => rawCallTool(name, args, { principal: 'local:trusted', ...context });

const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-task-completion-'));
const workspace = path.join(temp, 'workspace');
const plainWorkspace = path.join(temp, 'plain-workspace');
const stateDir = path.join(temp, 'state');
const configPath = path.join(temp, 'config.json');
const previousConfig = process.env.REL_AI_MCP_CONFIG;

fs.mkdirSync(path.join(workspace, 'src'), { recursive: true });
fs.mkdirSync(path.join(plainWorkspace, 'src'), { recursive: true });
fs.writeFileSync(path.join(workspace, 'src', 'index.js'), 'console.log("ready");\n', 'utf8');
fs.writeFileSync(path.join(plainWorkspace, 'src', 'index.js'), 'console.log("plain");\n', 'utf8');
fs.writeFileSync(path.join(plainWorkspace, 'package.json'), JSON.stringify({ scripts: { check: 'node --check src/index.js' } }, null, 2), 'utf8');
fs.writeFileSync(path.join(workspace, 'package.json'), JSON.stringify({
  scripts: { check: 'node --check src/index.js' }
}, null, 2), 'utf8');
execFileSync('git', ['init'], { cwd: workspace, stdio: 'ignore' });
execFileSync('git', ['config', 'user.email', 'relai@example.test'], { cwd: workspace });
execFileSync('git', ['config', 'user.name', 'RelAI Test'], { cwd: workspace });
execFileSync('git', ['add', '.'], { cwd: workspace });
execFileSync('git', ['commit', '-m', 'fixture'], { cwd: workspace, stdio: 'ignore' });
fs.writeFileSync(configPath, JSON.stringify({
  version: 2,
  stateDir,
  workspaces: {
    app: {
      path: workspace,
      commands: {},
      testCommands: { check: 'npm run check' }
    },
    plain: {
      path: plainWorkspace
    }
  }
}, null, 2), 'utf8');
process.env.REL_AI_MCP_CONFIG = configPath;

async function checkTerminalGoalConnectionAdmission() {
  const config = { stateDir: path.join(temp, 'journal-admission') };
  const other = { stateDir: path.join(temp, 'post-open-contender') };
  // Create only the two disposable test databases. Hold the real SQLite
  // EXCLUSIVE lock before each test opens its transaction connection.
  assert.equal(stateDatabasePath(config), path.join(config.stateDir, 'durable-state.sqlite'));
  const lock = state => {
    const db = openStateDatabase(state);
    try { db.exec('PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE'); return db; }
    catch (error) { db.close(); throw error; }
  };
  const row = db => db.prepare("SELECT value FROM state_meta WHERE key='goal-admission-fixture'").get()?.value;
  const write = (db, value) => db.prepare("INSERT OR REPLACE INTO state_meta (key,value) VALUES ('goal-admission-fixture',?)").run(value);
  withStateDatabase(config, db => write(db, 'before'));
  const holder = lock(config);
  let mutations = 0;
  let released = false;
  let release;
  try {
    assert.throws(() => openStateDatabase(config), error => error.errcode === 5,
      'ordinary open must encounter the actual journal-mode contention');
    const pending = withStateDatabaseAfterJournalReady(config, db => {
      assert.equal(db.isTransaction, true);
      assert.equal(row(db), 'before');
      ++mutations;
      write(db, 'committed once');
    }, { beforeTransaction() { assert.equal(released, true); } });
    assert.equal(mutations, 0);
    release = setImmediate(() => { holder.close(); released = true; });
    await pending;
  } finally {
    clearImmediate(release);
    if (holder.isOpen) holder.close();
  }
  assert.equal(mutations, 1);
  assert.equal(withStateDatabase(config, row, { readonly: true }), 'committed once');

  let preparations = 0;
  let postOpenWriter;
  try {
    await assert.rejects(withStateDatabaseAfterJournalReady(config, () => { ++mutations; }, {
      beforeTransaction() {
        ++preparations;
        postOpenWriter = new DatabaseSync(stateDatabasePath(config), { timeout: 0 });
        postOpenWriter.exec('BEGIN IMMEDIATE');
      }
    }), error => error.errcode === 5 && !(error instanceof StateJournalModeBusyError));
    assert.equal(preparations, 1, 'a busy BEGIN after successful open must not restart preparation');
    assert.equal(mutations, 1, 'busy BEGIN must not enter the writer');
  } finally { postOpenWriter?.close(); }

  const otherHolder = lock(other);
  const contended = new DatabaseSync(stateDatabasePath(other), { timeout: 0 });
  try {
    await assert.rejects(withStateDatabaseAfterJournalReady(config, db => {
      ++mutations;
      write(db, 'must roll back');
      // A real SQLite busy after BEGIN and a write must not replay the callback.
      contended.prepare('PRAGMA journal_mode').get();
    }), error => error.errcode === 5 && !(error instanceof StateJournalModeBusyError));
    assert.equal(mutations, 2);
    assert.equal(withStateDatabase(config, row, { readonly: true }), 'committed once');
  } finally { contended.close(); otherHolder.close(); }

  const stillLocked = lock(config);
  const controller = new AbortController();
  const aborted = new Error('Synthetic Goal caller aborted while waiting to open state.');
  try {
    const pending = withStateDatabaseAfterJournalReady(config, () => { ++mutations; }, { signal: controller.signal });
    controller.abort(aborted);
    await assert.rejects(pending, error => error === aborted);
    await assert.rejects(withStateDatabaseAfterJournalReady(config, () => { ++mutations; }, {
      deadlineAtMs: Date.now() + 80
    }), error => error.name === 'TimeoutError' || error instanceof StateJournalModeBusyError);
    assert.equal(mutations, 2, 'abort and exhaustion must never enter a Goal transaction');
  } finally { stillLocked.close(); }
}

try {
  await checkTerminalGoalConnectionAdmission();
  checkTerminalGoalWorkerAdmission(path.join(temp,'terminal-goal-worker'));






  async function startTask(scopeId) {
    const result = await callTool('relai_work', { mode: 'normal', action: 'begin', workspace: 'app' }, {
      publicHttpOnly: true,
      requestId: `${scopeId}:start`,
      transportType: 'test',
      transportSessionId: 'shared-test-transport'
    });
    assert.ok(result.work_id, 'task start must return an opaque work_id');
    return result.work_id;
  }

  resetToolActivity();
  const plainReadTask = await callTool('relai_work', {
    action: 'begin', workspace: 'plain', bootstrap: 'none'
  }, { publicHttpOnly: true });
  assert.equal(plainReadTask.modeAcknowledgement.effective, 'normal', 'omitted mode must create an ordinary task');
  // Re-admit the same planned task under a real competing SQLite writer. An
  // immediate grant would race the lock; only yield after the handler starts.
  assert.equal((await flushTaskHistoryPersistence()).ok, true);
  const state = readConfig(), writer = new DatabaseSync(stateDatabasePath(state), { timeout: 200 });
  try {
    writer.exec('BEGIN IMMEDIATE');
    const admission = runWithToolActivity({ taskId: plainReadTask.work_id }, () =>
      HANDLERS.startTask(state, { mode: 'normal' }, { principal: 'local:trusted' }));
    writer.exec('ROLLBACK');
    assert.equal((await admission).modeAcknowledgement.effective, 'normal');
  } finally { writer.close(); }
  const authorityConfig = readConfig();
  const authorityEpoch = observeTaskHistoryClearRevision(authorityConfig);
  const oldAuthority = readCommittedTaskHistoryAuthority(authorityConfig, plainReadTask.work_id, authorityEpoch);
  assert.ok(oldAuthority && oldAuthority.status !== 'completed');
  let sawOldRowRevoked = false;
  const stopObserving = onToolActivity(activity => {
    if (activity.task?.id !== plainReadTask.work_id && activity.taskId !== plainReadTask.work_id) return;
    withStateDatabase(authorityConfig, connection => {
      const row = connection.prepare('SELECT payload FROM task_history WHERE id=?').get(plainReadTask.work_id);
      const pending = connection.prepare('SELECT value FROM state_meta WHERE key=?')
        .get('task_history_read_pending_v1:' + plainReadTask.work_id);
      if (pending && row && JSON.parse(row.payload).status !== 'completed'
        && readCommittedTaskHistoryAuthority(authorityConfig, plainReadTask.work_id, authorityEpoch) === null) {
        sawOldRowRevoked = true;
      }
    }, { readonly: true, transaction: true });
  });
  // Acquire the competing SQLite lock at the epoch read, not at the
  // earlier Work lookup (which already has its own busy guard).
  const control = 'relai-test-finish-epoch-lock', key = Symbol.for(control);
  const lock = { holder: null, release: null, reads: 0 };
  const moduleUrl = new URL('../src/tools/callTool.js?finish-epoch-lock', import.meta.url);
  const historyUrl = new URL('../src/taskHistoryStorage.ts', import.meta.url).href;
  const contendedHistory = 'data:text/javascript,' + encodeURIComponent(`
    export * from ${JSON.stringify(historyUrl)};
    import { observeTaskHistoryClearRevision as observe } from ${JSON.stringify(historyUrl)};
    export function observeTaskHistoryClearRevision(config) {
      globalThis[Symbol.for(${JSON.stringify(control)})](config);
      return observe(config);
    }`);
  const hooks = registerHooks({resolve(specifier, context, next) {
    if (context.parentURL === moduleUrl.href && specifier === '../taskHistoryStorage.ts') {
      return {url:contendedHistory,shortCircuit:true};
    }
    return next(specifier, context);
  }});
  let plainReadCompletion;
  try {
    globalThis[key] = config => {
      assert.equal(config.stateDir, authorityConfig.stateDir);
      if (++lock.reads !== 1) return;
      lock.holder = openStateDatabase(config);
      lock.holder.exec('PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE');
      assert.throws(() => observeTaskHistoryClearRevision(config), error => error.errcode === 5);
      lock.release = setImmediate(() => lock.holder.close());
    };
    const {callTool: callContendedFinish} = await import(moduleUrl.href);
    plainReadCompletion = await callContendedFinish('relai_work', {
      action: 'finish', workspace: 'plain', work_id: plainReadTask.work_id,
      summary: 'Read-only non-Git task completed.'
    }, { publicHttpOnly: true, principal: 'local:trusted' });
    assert.ok(lock.reads > 1, 'the real epoch read must yield and be reattempted after a transient lock');
    assert.equal(lock.holder.isOpen, false, 'Finish must wait for the competing SQLite lock before effects');
  } finally {
    hooks.deregister();
    delete globalThis[key];
    clearImmediate(lock.release);
    if (lock.holder?.isOpen) lock.holder.close();
    stopObserving();
  }
  assert.ok(sawOldRowRevoked, 'the real terminal handler must revoke the settled active row before its effect');
  assert.equal(plainReadCompletion.completionKnown, true, 'read-only work in a non-Git project must finish normally');
  const settled = readCommittedTaskHistoryAuthority(authorityConfig, plainReadTask.work_id, authorityEpoch);
  assert.equal(settled?.status, 'completed', 'public Work finish must wait for its real SQLite authority to commit');
  assert.equal(settled?.principalFingerprint, principalFingerprint('local:trusted'));
  assert.equal(settled?.workspace, 'plain');
  assert.equal(plainReadCompletion.residualState, 'clean');

  // A real repository check with complete:true ends only the Loop iteration.
  // Explicit complete reuses that check evidence and closes the same work_id.
  resetToolActivity();
  const validatedLoop = await callTool('relai_work', {
    action: 'begin', mode: 'loop', strategy: 'fixed', workspace: 'app',
    objective: 'Validate a one-time fixture and close', brief: 'One validation only',
    steps: [{ id: 'verify', title: 'Verify the checked source', status: 'completed' }]
  }, { publicHttpOnly: true });
  const iterationValidation = await callTool('relai_validate', {
    action: 'checks', workspace: 'app', work_id: validatedLoop.work_id,
    check: 'node --check src/index.js', complete: true,
    summary: 'One repository check passed.'
  }, { publicHttpOnly: true });
  assert.equal(iterationValidation.validationStatus, 'passed');
  assert.equal(iterationValidation.iterationCompleted, true);
  assert.equal(iterationValidation.completionKnown, false);
  assert.notEqual(readTaskHistorySessionRecord(readConfig(), validatedLoop.work_id)?.status, 'completed');
  const stopValidatedLoop = await callTool('relai_work', {
    action: 'goal_stop', work_id: validatedLoop.work_id
  }, { publicHttpOnly: true });
  assert.equal(stopValidatedLoop.goalActive, false);
  assert.equal(stopValidatedLoop.objectiveAchieved, false, 'Stop alone is not achievement');
  const finalValidatedLoop = await callTool('relai_work', {
    action: 'complete', work_id: validatedLoop.work_id,
    summary: 'The single repository check passed; no further iteration is necessary.'
  }, { publicHttpOnly: true });
  assert.equal(finalValidatedLoop.completionKnown, true, JSON.stringify(finalValidatedLoop));
  assert.equal(finalValidatedLoop.validationStatus, 'passed', 'completion must preserve current validation evidence');
  assert.equal(readTaskHistorySessionRecord(readConfig(), validatedLoop.work_id)?.status, 'completed');
  const { loadGoal: loadDurableGoal } = await import('../src/chatgptGoalState.js');
  const persistedLoop = loadDurableGoal(readConfig(), validatedLoop.work_id);
  assert.equal(persistedLoop.state, 'finished');
  assert.equal(persistedLoop.revision, stopValidatedLoop.revision + 1, 'terminal Goal update must commit one revision');
  assert.equal(persistedLoop.objectiveAchieved, true);
  assert.equal(persistedLoop.active, false);
  resetTaskHistoryCaches();
  assert.equal(readTaskHistorySessionRecord(readConfig(), validatedLoop.work_id)?.status, 'completed',
    'successful terminal state must survive a history-cache reset');

  resetToolActivity();
  const racingLoop = await callTool('relai_work', {
    action: 'begin', mode: 'loop', strategy: 'fixed', workspace: 'app',
    brief: 'One concurrency fixture', objective: 'Close once',
    steps: [{ id: 'check', title: 'Check concurrency', status: 'completed' }]
  }, { publicHttpOnly: true });
  const [raceFinish, raceComplete] = await Promise.allSettled([
    callTool('relai_work', { action: 'finish', work_id: racingLoop.work_id,
      summary: 'Concurrent milestone only.' }, { publicHttpOnly: true }),
    callTool('relai_work', { action: 'complete', work_id: racingLoop.work_id,
      summary: 'Concurrent success with no external side effects.' }, { publicHttpOnly: true })
  ]);
  assert.ok([raceFinish, raceComplete].some(result =>
    result.status === 'fulfilled' && result.value.completionKnown === true),
  'one concurrent lifecycle request must commit task completion');
  assert.equal(readTaskHistorySessionRecord(readConfig(), racingLoop.work_id)?.status, 'completed');
  assert.equal(loadDurableGoal(readConfig(), racingLoop.work_id)?.active, false);
  assert.ok(loadDurableGoal(readConfig(), racingLoop.work_id)?.iterationCount <= 1);

  resetToolActivity();
  const plainEditTask = await callTool('relai_work', { mode: 'normal',
    action: 'begin', workspace: 'plain', bootstrap: 'none'
  }, { publicHttpOnly: true });
  let durableBeginning;
  const readDeadline = performance.now() + 500;
  for (;;) {
    try {
      durableBeginning = withStateDatabase(readConfig(), db =>
        db.prepare('SELECT payload FROM task_history WHERE id=?').get(plainEditTask.work_id),
      { readonly: true });
      break;
    } catch (error) {
      if ((Number(error?.errcode) & 0xff) !== 5 || performance.now() >= readDeadline) throw error;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
  }
  assert.ok(durableBeginning, 'a successful begin must persist the work_id before another call can use it');
  await callTool('relai_edit', {
    workspace: 'plain', work_id: plainEditTask.work_id, path: 'src/index.js',
    content: 'console.log("plain updated");\n'
  }, { publicHttpOnly: true });
  const plainEditCompletion = await callTool('relai_validate', {
    action: 'checks', workspace: 'plain', work_id: plainEditTask.work_id,
    check: 'node --check src/index.js', complete: true,
    summary: 'Validated non-Git task completed.'
  }, { publicHttpOnly: true });
  assert.equal(plainEditCompletion.completionKnown, true, 'validated edits in a non-Git project must finish normally');
  assert.equal(plainEditCompletion.residualState, 'preserved_uncommitted');
  assert.deepEqual(plainEditCompletion.residualChangedFiles, ['src/index.js'], 'non-Git task-owned edits must be preserved conservatively');
  assert.equal(getToolActivity().lastTask?.status, 'completed');

  resetToolActivity();
  const unvalidatedTask = await startTask('completion-without-validation');
  const readOnlyCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: unvalidatedTask,
    summary: 'Read-only task completed without validation.'
  }, { publicHttpOnly: true });
  assert.equal(readOnlyCompletion.ok, true);
  assert.equal(readOnlyCompletion.work_id, unvalidatedTask);
  assert.equal(readOnlyCompletion.validationStatus, 'not_required');
  assert.equal(readOnlyCompletion.completionKnown, true);
  assert.deepEqual(readOnlyCompletion.changedFiles || [], [], 'read-only completion must not claim ambient repository changes');

  const duplicateReadArgs = { action: 'finish', work_id: unvalidatedTask, summary: 'Confirm existing completion.' };
  const duplicateReadCompletion = await invokeRelaiTool({
    config: readConfig(), name: 'relai_work', args: duplicateReadArgs,
    context: { publicHttpOnly: true, principal: 'local:trusted' },
    validateOutput: output => validateToolOutput(readConfig(), 'relai_work', duplicateReadArgs, output)
  });
  assert.equal(duplicateReadCompletion.isError, false, 'a duplicate finish without validation must pass MCP response validation');
  assert.equal(duplicateReadCompletion.structuredContent.completionKnown, true);
  assert.equal(duplicateReadCompletion.structuredContent.duplicate, true);
  assert.equal(duplicateReadCompletion.structuredContent.validationStatus, 'not_required');
  assert.equal(duplicateReadCompletion.structuredContent.validationAt, '', 'completion time must not be presented as validation evidence');

  // Reading a retained result must not reopen or revise a terminal task.
  let retainedRuns = 0;
  // Completion activity can still be queued for the history worker. Admit in
  // the same turn that the production barrier observes no outstanding write.
  const retained = await withTaskHistoryPersistenceBarrier(readConfig(), unvalidatedTask, () => startFallbackExecution({
    config: readConfig(), workId: unvalidatedTask, noticeScope: principalFingerprint('local:trusted'),
    workspace: 'app', tool: 'relai_read', signature: 'terminal-observation-fixture',
    run: async () => { retainedRuns += 1; return toolResult({ ok: true, summary: 'Retained read fixture.' }, false); }
  }));
  await retained.record.promise;
  await flushAuditWrites();
  assert.equal((await flushTaskHistoryPersistence()).ok, true);
  const terminalFields = record => Object.fromEntries([
    'status', 'calls', 'toolCallCount', 'successfulToolCallCount', 'failedToolCallCount',
    'failures', 'completedAt', 'endedAt', 'updatedAt', 'lastActivityAt', 'durationMs'
  ].map(key => [key, record[key]]));
  const originalTerminal = terminalFields(readTaskHistorySessionRecord(readConfig(), unvalidatedTask));
  const originalEvents = readTaskHistorySessionRecord(readConfig(), unvalidatedTask).events.map(event => event.eventId);
  for (let attempt = 0; attempt < 2; attempt += 1) {
    const retrieved = await callTool('relai_work', {
      action: 'result', workspace: 'app', work_id: unvalidatedTask, operationId: retained.record.operationId
    }, { publicHttpOnly: true });
    assert.equal(retrieved.ok, true);
    assert.equal(retrieved.backgroundOperation.operationId, retained.record.operationId);
    const history = await callTool('relai_work', {
      action: 'history', workspace: 'app', kind: 'activity', taskId: unvalidatedTask
    }, { publicHttpOnly: true });
    assert.equal(history.ok, true);
    await flushAuditWrites();
    assert.equal((await flushTaskHistoryPersistence()).ok, true);
    const observed = readTaskHistorySessionRecord(readConfig(), unvalidatedTask);
    assert.deepEqual(terminalFields(observed), originalTerminal, 'result/history reads preserve terminal counters and timestamps');
    assert.deepEqual(observed.events.map(event => event.eventId), originalEvents, 'observation does not append task activity');
  }
  assert.equal(retainedRuns, 1, 'repeated result retrieval must not repeat its original operation');


  resetToolActivity();
  const scratchTask = await startTask('ephemeral-cleanup');
  const scratchPath = 'task-cleanup.tmp';
  const scratchExec = await callTool('relai_exec', {
    workspace: 'app',
    work_id: scratchTask,
    executable: process.execPath,
    argv: ['-e', [
      "const fs=require('node:fs');",
      "const path=require('node:path');",
      `fs.writeFileSync(${JSON.stringify(scratchPath)}, 'workspace scratch\\n');`,
      "fs.writeFileSync(path.join(process.env.REL_AI_EPHEMERAL_DIR, 'outside.tmp'), 'outside scratch\\n');"
    ].join(' ')],
    ephemeralPaths: [scratchPath]
  }, { publicHttpOnly: true });
  assert.deepEqual(scratchExec.ephemeralChangedFiles, [scratchPath]);
  const scratchDirectory = taskEphemeralDirectory(readConfig(), scratchTask, workspace);
  assert.equal(fs.existsSync(path.join(workspace, scratchPath)), true);
  assert.equal(fs.existsSync(path.join(scratchDirectory, 'outside.tmp')), true);
  assert.deepEqual(readTaskIntegrity(readConfig(), scratchTask, 'app').ephemeralWorkspaceFiles.map(item => item.path), [scratchPath]);
  const scratchCheckpoint = await callTool('relai_changes', {
    action: 'checkpoint', workspace: 'app', work_id: scratchTask
  }, { publicHttpOnly: true });
  assert.equal(scratchCheckpoint.ok, true);
  assert.ok(!(scratchCheckpoint.reviewedFiles || []).includes(scratchPath));
  assert.doesNotMatch(scratchCheckpoint.diff || '', /workspace scratch/);
  const savedScratchReview = await callTool('relai_changes', {
    action: 'replay', workspace: 'app', checkpointId: scratchCheckpoint.checkpointId
  }, { publicHttpOnly: true });
  assert.equal(savedScratchReview.ok, true);
  assert.ok(!(savedScratchReview.reviewedFiles || []).includes(scratchPath));
  assert.doesNotMatch(savedScratchReview.diff || '', /workspace scratch/);
  const scratchHasRedirectedAncestor = path.resolve(fs.realpathSync(scratchDirectory)) !== path.resolve(scratchDirectory);
  const scratchCompletion = await callTool('relai_work', {
    action: 'finish', workspace: 'app', work_id: scratchTask,
    summary: 'Disposable task artifacts were cleaned safely.'
  }, { publicHttpOnly: true });
  assert.equal(scratchCompletion.completionKnown, true);
  assert.deepEqual(scratchCompletion.changedFiles || [], [], 'unchanged scratch must not be reported as deliverable task output');
  assert.equal(fs.existsSync(path.join(workspace, scratchPath)), false, 'unchanged untracked task scratch must be removed at finish');
  if (process.platform === 'win32') {
    assert.equal(fs.existsSync(path.join(scratchDirectory, 'outside.tmp')), true, 'Windows scratch must be retained until reparse-safe cleanup is available');
    assert.match(scratchCompletion.message, /Task scratch retained:.*Windows.*reparse-point.*disk space/);
    assert.equal(JSON.parse(fs.readFileSync(path.join(scratchDirectory, '.relai-ephemeral.json'), 'utf8')).cleanupEligible, false, 'retention must not schedule an age-based retry');
  } else {
    assert.equal(fs.existsSync(scratchDirectory), scratchHasRedirectedAncestor, 'ordinary direct scratch is removed; redirected ancestors are retained');
    if (scratchHasRedirectedAncestor) assert.match(scratchCompletion.message, /Task scratch retained:/);
  }
  assert.match(scratchCompletion.message, /1 proven-ephemeral workspace file removed/);

  resetToolActivity();
  const preservedScratchTask = await startTask('ephemeral-preserve-changed');
  const preservedScratchPath = 'task-preserved.tmp';
  await callTool('relai_exec', {
    workspace: 'app',
    work_id: preservedScratchTask,
    executable: process.execPath,
    argv: ['-e', `require('node:fs').writeFileSync(${JSON.stringify(preservedScratchPath)}, 'initial scratch\\n')`],
    ephemeralPaths: [preservedScratchPath]
  }, { publicHttpOnly: true });
  fs.writeFileSync(path.join(workspace, preservedScratchPath), 'changed after declaration\n');
  const changedScratchReview = await callTool('relai_changes', {
    action: 'diff', workspace: 'app', work_id: preservedScratchTask
  }, { publicHttpOnly: true });
  assert.ok(changedScratchReview.reviewedFiles.includes(preservedScratchPath), 'changed bytes no longer qualify as verified scratch');
  const preservedScratchCompletion = await callTool('relai_work', {
    action: 'finish', workspace: 'app', work_id: preservedScratchTask,
    summary: 'Changed scratch is preserved instead of deleted.'
  }, { publicHttpOnly: true });
  assert.equal(fs.existsSync(path.join(workspace, preservedScratchPath)), true, 'changed scratch must never be deleted automatically');
  assert.ok(preservedScratchCompletion.changedFiles.includes(preservedScratchPath), 'changed scratch must fall back to normal task output');
  assert.match(preservedScratchCompletion.message, /preserved because ownership, hash, or Git state changed/);
  fs.rmSync(path.join(workspace, preservedScratchPath), { force: true });

  const terminalProcessList = await callTool('relai_process', {
    action: 'list',
    workspace: 'app',
    work_id: unvalidatedTask
  }, { publicHttpOnly: true });
  assert.equal(terminalProcessList.ok, true, 'safe process observation may reuse a completed work_id');
  await assert.rejects(
    () => callTool('relai_edit', {
      workspace: 'app',
      work_id: unvalidatedTask,
      path: 'src/must-not-reopen.js',
      content: 'console.log("must stay terminal");\n'
    }, { publicHttpOnly: true }),
    error => error?.code === 'INVALID_TASK_STATE'
  );

  resetToolActivity();
  const missingAuthorityTask = await startTask('missing-authority-fail-closed');
  const runtimeConfig = readConfig();
  assert.ok(readTaskIntegrity(runtimeConfig, missingAuthorityTask, 'app'), 'task start must create authoritative integrity state');
  withStateDatabase(runtimeConfig, db => {
    db.prepare('DELETE FROM task_integrity_tasks WHERE task_id=?').run(missingAuthorityTask);
  }, { transaction: true });
  assert.equal(readTaskIntegrity(runtimeConfig, missingAuthorityTask, 'app'), null, 'test sabotage must remove authoritative integrity state');
  const blockedMutationPath = path.join(workspace, 'src', 'missing-authority-mutation.js');
  await assert.rejects(
    () => callTool('relai_edit', {
      workspace: 'app',
      work_id: missingAuthorityTask,
      path: 'src/missing-authority-mutation.js',
      content: 'throw new Error("must not be written");\n'
    }, { publicHttpOnly: true }),
    error => error?.code === 'TASK_INTEGRITY_STATE_MISSING'
  );
  assert.equal(fs.existsSync(blockedMutationPath), false, 'missing authority must block mutation before handler execution');
  const missingAuthorityCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: missingAuthorityTask,
    summary: 'Missing mutation authority does not prevent closing a non-mutating durable task.'
  }, { publicHttpOnly: true });
  assert.equal(missingAuthorityCompletion.completionKnown, true);
  assert.equal(missingAuthorityCompletion.validationStatus, 'not_run');

  resetToolActivity();
  const cancelledTask = await startTask('explicit-cancellation-terminal');
  const cancellation = await callTool('relai_work', { action: 'cancel',
    workspace: 'app',
    work_id: cancelledTask,
    reason: 'Cancellation must remain terminal.'
  }, { publicHttpOnly: true });
  assert.equal(cancellation.status, 'cancelled');
  await assert.rejects(
    () => callTool('relai_work', { action: 'finish',
      workspace: 'app',
      work_id: cancelledTask,
      summary: 'A cancelled task must not transition to completed.'
    }, { publicHttpOnly: true }),
    error => error?.code === 'INVALID_TASK_STATE'
  );

  resetToolActivity();
  const lowRiskTask = await startTask('low-risk-documentation-without-validation');
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: lowRiskTask,
    path: 'README.md',
    content: '# Fixture documentation\n'
  }, { publicHttpOnly: true });
  const lowRiskCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: lowRiskTask,
    summary: 'Documentation-only task completed without ceremonial validation.'
  }, { publicHttpOnly: true });
  assert.equal(lowRiskCompletion.ok, true);
  assert.equal(lowRiskCompletion.validationStatus, 'not_run');
  assert.deepEqual(lowRiskCompletion.changedFiles, ['README.md']);

  resetToolActivity();
  const failedLowRiskTask = await startTask('low-risk-documentation-with-failed-check');
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: failedLowRiskTask,
    path: 'docs/failed-check.md',
    content: '# Documentation with an explicit failed check\n'
  }, { publicHttpOnly: true });
  const failedLowRiskValidation = await callTool('relai_validate', { action: 'checks',
    workspace: 'app',
    work_id: failedLowRiskTask,
    check: 'node -e "process.exit(1)"'
  }, { publicHttpOnly: true });
  assert.equal(failedLowRiskValidation.validationStatus, 'failed');
  const failedLowRiskCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: failedLowRiskTask,
    summary: 'The agent may finish while Rel.AI truthfully records the failed validation.'
  }, { publicHttpOnly: true });
  assert.equal(failedLowRiskCompletion.completionKnown, true);
  assert.equal(failedLowRiskCompletion.validationStatus, 'failed');

  resetToolActivity();
  const unvalidatedMutationTask = await startTask('mutation-without-validation');
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: unvalidatedMutationTask,
    path: 'src/unvalidated.js',
    content: 'console.log("unvalidated mutation");\n'
  }, { publicHttpOnly: true });
  const unvalidatedMutationCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: unvalidatedMutationTask,
    summary: 'The agent finished this mutation without running repository validation.'
  }, { publicHttpOnly: true });
  assert.equal(unvalidatedMutationCompletion.completionKnown, true);
  assert.equal(unvalidatedMutationCompletion.validationStatus, 'not_run');
  assert.equal(getToolActivity().lastTask?.status, 'completed');

  resetToolActivity();
  const missingSummaryTask = await startTask('atomic-completion-without-summary');
  const generatedSummaryCompletion = await callTool('relai_validate', { action: 'checks',
    workspace: 'app',
    work_id: missingSummaryTask,
    level: 'standard',
    complete: true
  }, { publicHttpOnly: true });
  assert.equal(generatedSummaryCompletion.completionKnown, true, 'complete:true must atomically close the durable task after successful validation');
  assert.match(generatedSummaryCompletion.summary, /completed|validation passed/i, 'default completion must derive a non-empty summary');

  resetToolActivity();
  const failedAtomicTask = await startTask('failed-atomic-completion');
  const failedAtomic = await callTool('relai_validate', { action: 'checks',
    workspace: 'app',
    work_id: failedAtomicTask,
    check: 'node -e "process.exit(1)"',
    complete: true,
    summary: 'This failed validation must not close the task.'
  }, { publicHttpOnly: true });
  assert.equal(failedAtomic.ok, false);
  assert.equal(failedAtomic.validationStatus, 'failed');
  assert.notEqual(failedAtomic.completionKnown, true);
  const failedTaskState = getToolActivity().tasks.find(task => task.id === failedAtomicTask);
  assert.equal(failedTaskState?.status, 'validation_failed');
  assert.equal(failedTaskState?.failures, 0, 'ordinary failed checks must not terminally fail the logical task');
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: failedAtomicTask,
    path: 'src/recovered-after-validation.js',
    content: 'console.log("recovered");\n'
  }, { publicHttpOnly: true });
  const recoveredFailedValidation = await callTool('relai_validate', { action: 'checks',
    workspace: 'app',
    work_id: failedAtomicTask,
    level: 'standard',
    complete: true,
    summary: 'Recovered from a failed validation under the original logical task ID.'
  }, { publicHttpOnly: true });
  assert.equal(recoveredFailedValidation.ok, true);
  assert.equal(recoveredFailedValidation.work_id, undefined, 'routine validation completion must not echo the caller-supplied work_id');
  assert.equal(recoveredFailedValidation.completionKnown, true);
  resetToolActivity();

  const atomicContext = { publicHttpOnly: true };
  const atomicTaskId = await startTask('shared-atomic-transport');
  const atomicCompletion = await callTool('relai_validate', { action: 'checks',
    workspace: 'app',
    work_id: atomicTaskId,
    level: 'standard',
    complete: true,
    summary: 'Validated and completed atomically.'
  }, atomicContext);
  assert.equal(atomicCompletion.ok, true);
  assert.equal(atomicCompletion.work_id, undefined, 'atomic validation completion keeps task attribution without a redundant work_id echo');
  assert.equal(atomicCompletion.validationStatus, 'passed');
  assert.equal(atomicCompletion.completionKnown, true);
  assert.equal(atomicCompletion.endReason, 'explicit_completion');
  assert.equal(atomicCompletion.completionSource, 'relai_validate:checks');
  assert.equal(atomicCompletion.summary, undefined, 'atomic completion must not echo the caller-owned summary');
  assert.match(atomicCompletion.nextAction, /completion was accepted/i);
  assert.equal(readSessionPolicy(readConfig(), 'app', atomicTaskId), null, 'atomic completion must clear this task ownership state');
  const atomicStatus = getToolActivity();
  assert.equal(atomicStatus.state, 'idle');
  assert.equal(atomicStatus.lastTask.status, 'completed');
  assert.equal(atomicStatus.lastTask.summary, 'Validated and completed atomically.');
  const atomicAudit = readAudit(readConfig(), { limit: 100 });
  const atomicEvent = atomicAudit.entries.find(entry => entry.taskId === atomicTaskId && entry.tool === 'validate.checks' && entry.completionSource === 'relai_validate:checks');
  assert.ok(atomicEvent, 'atomic validation completion must be persisted under the exact task ID');
  assert.equal(atomicEvent.completionKnown, true);
  assert.equal(atomicEvent.taskIdentityVersion, 2);
  assert.equal(atomicEvent.taskSummary, 'Validated and completed atomically.');

  resetToolActivity();
  const context = { publicHttpOnly: true };
  const busyTaskId = await startTask('completion-in-progress');
  const busyExec = callTool('relai_exec', {
    workspace: 'app',
    work_id: busyTaskId,
    executable: process.execPath,
    argv: ['-e', 'setTimeout(() => process.exit(0), 800)']
  }, context);
  await new Promise(resolve => setTimeout(resolve, 100));
  const busyFinishStartedAt = Date.now();
  await assert.rejects(
    callTool('relai_work', {
      action: 'finish',
      workspace: 'app',
      work_id: busyTaskId,
      summary: 'Must not wait behind this task active execution.'
    }, context),
    error => error?.code === 'TASK_COMPLETION_IN_PROGRESS' && error?.retryable === true
  );
  assert.ok(
    Date.now() - busyFinishStartedAt < 500,
    'work.finish must reject promptly when the same task still has active work instead of waiting in its workspace queue'
  );
  const busyExecResult = await busyExec;
  assert.equal(busyExecResult.commandSucceeded, true);
  const busyCompletion = await callTool('relai_work', {
    action: 'finish',
    workspace: 'app',
    work_id: busyTaskId,
    summary: 'Task completed after its active execution settled.'
  }, context);
  assert.equal(busyCompletion.completionKnown, true);

  resetToolActivity();
  const completionContext = { publicHttpOnly: true };
  const taskId = await startTask('shared-standalone-transport');
  const validation = await callTool('relai_validate', { action: 'checks',
    workspace: 'app',
    work_id: taskId,
    level: 'standard'
  }, completionContext);
  assert.equal(validation.ok, true);
  assert.equal(validation.work_id, undefined, 'successful validation evidence must not redundantly echo the caller-supplied work_id');
  assert.equal(validation.validationStatus, 'passed');
  assert.equal(validation.completionKnown, undefined, 'successful validation must not complete a durable task unless complete:true is explicit');
  assert.ok(getToolActivity().tasks.some(task => (task.id || task.taskId) === taskId), 'validation without complete:true must leave the durable task open');
  assert.match(validation.nextAction, /recorded|repository state/i);

  const analyticsMonth = new Date().toISOString().slice(0, 7);
  const completedTasksBefore = readLocalUsageSnapshot(readConfig(), analyticsMonth).taskIntents.reduce((sum, row) => sum + Number(row.tasks || 0), 0);

  const completion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: taskId,
    summary: 'Implemented and validated the requested code changes.'
  }, completionContext);
  assert.equal(completion.ok, true);
  assert.equal(completion.work_id, taskId);
  assert.equal(completion.completionKnown, true);
  assert.equal(completion.endReason, 'explicit_completion');
  assert.equal(completion.validationStatus, 'passed');
  await flushLocalAnalytics(readConfig());
  const completedTasksAfter = readLocalUsageSnapshot(readConfig(), analyticsMonth).taskIntents.reduce((sum, row) => sum + Number(row.tasks || 0), 0);
  assert.equal(completedTasksAfter, completedTasksBefore + 1, 'accepted task completion must increment local work-type analytics exactly once');
  assert.equal(readSessionPolicy(readConfig(), 'app', taskId), null, 'explicit completion must clear only this task ownership state');

  const status = getToolActivity();
  assert.equal(status.state, 'idle');
  assert.equal(status.lastTask.status, 'completed');
  assert.equal(status.lastTask.completionKnown, true);
  assert.equal(status.lastTask.endReason, 'explicit_completion');
  assert.equal(status.lastTask.summary, 'Implemented and validated the requested code changes.');

  const audit = readAudit(readConfig(), { limit: 100 });
  const completionEvent = audit.entries.find(entry => entry.taskId === taskId && entry.tool === 'work.finish' && entry.ok === true);
  assert.ok(completionEvent, 'completion must be persisted under the requested task ID');
  assert.equal(completionEvent.eventType, 'task.completion.committed');
  assert.equal(completionEvent.completionKnown, true);
  assert.equal(completionEvent.endReason, 'explicit_completion');
  assert.equal(completionEvent.taskSummary, 'Implemented and validated the requested code changes.');

  const duplicateCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: taskId,
    summary: 'A retry must not create another completion.'
  }, context);
  assert.equal(duplicateCompletion.ok, true);
  assert.equal(duplicateCompletion.work_id, taskId);
  assert.equal(duplicateCompletion.duplicate, true);
  assert.equal(duplicateCompletion.summary, 'Implemented and validated the requested code changes.');
  assert.equal(duplicateCompletion.validationAt, completion.validationAt, 'duplicate completion must preserve the original validation evidence');
  await validateToolOutput(readConfig(), 'relai_work', { action: 'finish', work_id: taskId, summary: 'Confirm existing completion.' }, duplicateCompletion);
  const completedTasksAfterDuplicate = readLocalUsageSnapshot(readConfig(), analyticsMonth).taskIntents.reduce((sum, row) => sum + Number(row.tasks || 0), 0);
  assert.equal(completedTasksAfterDuplicate, completedTasksAfter, 'duplicate completion must not inflate work-type analytics');

  resetToolActivity();
  const rotatedValidationContext = { publicHttpOnly: true };
  const restartTaskId = await startTask('validation-before-restart');
  await callTool('relai_validate', { action: 'checks',
    workspace: 'app',
    work_id: restartTaskId,
    level: 'standard',
    complete: false
  }, rotatedValidationContext);
  resetToolActivity();
  const recoveredCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: restartTaskId,
    summary: 'Recovered the same explicit task after the in-memory tracker restarted.'
  }, { publicHttpOnly: true });
  assert.equal(recoveredCompletion.ok, true);
  assert.equal(recoveredCompletion.work_id, restartTaskId);

  resetToolActivity();

  // Recovered ownership can contain many removed paths. Seed that prior work
  // directly: the exercise here is the real check -> durable authority -> finish.
  const largeScope = Array.from({ length: 1001 }, (_, i) => 'removed-' + String(i).padStart(4, '0') + '.txt');
  for (const changed of [false, true]) {
    const largeTask = await startTask('large-validation-scope-' + changed);
    await recordTaskIntegrityEvent(readConfig(), { taskIdentityVersion: 2, taskId: largeTask, workspace: 'app',
      tool: 'exec', ok: true, mutationEffect: 'applied', changedFiles: largeScope });
    const check = await callTool('relai_validate', { action: 'checks', workspace: 'app', work_id: largeTask,
      check: 'node --check src/index.js' }, { publicHttpOnly: true });
    assert.equal(check.validationStatus, 'passed');
    await flushTaskHistoryPersistence();
    resetToolActivity();
    resetTaskHistoryCaches();
    const lastPath = path.join(workspace, largeScope.at(-1));
    if (changed) fs.writeFileSync(lastPath, 'a removed input came back');
    try {
      const completed = await callTool('relai_work', { action: 'finish', workspace: 'app', work_id: largeTask,
        summary: 'Compare the complete persisted input set.' }, { publicHttpOnly: true });
      assert.equal(completed.validationStatus, changed ? 'stale' : 'passed',
        'diagnostic display limits must not alter factual freshness after recovery');
      const fullScope = readTaskIntegrity(readConfig(), largeTask, 'app').validationScope;
      assert.ok(fullScope.includes(largeScope.at(-1)));
      await flushAuditWrites();
      const checkAudit = readAudit(readConfig(), { taskId: largeTask, fullScan: true }).entries.find(event => event.tool === 'validate.checks');
      assert.ok(checkAudit.validationScope.length < fullScope.length, 'diagnostic scope should remain bounded separately');
    } finally {
      if (changed) fs.rmSync(lastPath, { force: true });
    }
  }
  const longAuditTaskId = await startTask('completion-after-long-audit-tail');
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: longAuditTaskId,
    path: 'src/long-audit.js',
    content: 'console.log("long audit");\n'
  }, { publicHttpOnly: true });
  await callTool('relai_validate', { action: 'checks', workspace: 'app', work_id: longAuditTaskId, level: 'standard', complete: false }, { publicHttpOnly: true });
  const filler = Array.from({ length: 10050 }, (_, index) => JSON.stringify({ ts: new Date().toISOString(), tool: 'noise', index })).join('\n');
  fs.appendFileSync(getAuditPath(readConfig()), `${filler}\n`, 'utf8');
  const longAuditCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: longAuditTaskId,
    summary: 'Completion integrity survived more than ten thousand later audit entries.'
  }, { publicHttpOnly: true });
  assert.equal(longAuditCompletion.ok, true);
  assert.deepEqual(longAuditCompletion.changedFiles, ['src/long-audit.js']);

  resetToolActivity();
  const externalMutationTaskId = await startTask('external-content-after-validation');
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: externalMutationTaskId,
    path: 'src/external-fingerprint.js',
    content: 'console.log("validated content");\n'
  }, { publicHttpOnly: true });
  await callTool('relai_validate', { action: 'checks', workspace: 'app', work_id: externalMutationTaskId, level: 'standard', complete: false }, { publicHttpOnly: true });
  fs.writeFileSync(path.join(workspace, 'src', 'external-fingerprint.js'), 'console.log("changed outside the task ledger");\n');
  const externalCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: externalMutationTaskId,
    summary: 'The agent finished after external content changed; Rel.AI reports validation as stale.'
  }, { publicHttpOnly: true });
  assert.equal(externalCompletion.completionKnown, true);
  assert.equal(externalCompletion.validationStatus, 'stale');

  resetToolActivity();
  const changedContext = { publicHttpOnly: true };
  const changedTaskId = await startTask('changed-after-validation');
  await callTool('relai_validate', { action: 'checks', workspace: 'app', work_id: changedTaskId, level: 'standard', complete: false }, changedContext);
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: changedTaskId,
    path: 'src/index.js',
    oldText: 'console.log("ready");',
    newText: 'console.log("changed after validation");'
  }, changedContext);
  const changedCompletion = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: changedTaskId,
    summary: 'The agent finished after a post-validation edit; Rel.AI records stale evidence.'
  }, changedContext);
  assert.equal(changedCompletion.ok, true);
  assert.equal(changedCompletion.completionKnown, true);
  assert.equal(changedCompletion.validationStatus, 'stale');
  assert.equal(getToolActivity().lastTask?.status, 'completed');

  resetToolActivity();
  const sharedScope = { publicHttpOnly: true };
  const taskA = await startTask('one-shared-client-connection');
  const taskB = await startTask('one-shared-client-connection');
  assert.notEqual(taskA, taskB);
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: taskB,
    path: 'src/task-b.js',
    content: 'console.log("task b mutation");\n'
  }, sharedScope);
  await callTool('relai_validate', { action: 'checks', workspace: 'app', work_id: taskA, level: 'standard', complete: false }, sharedScope);
  const unvalidatedB = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: taskB,
    summary: 'Task B does not borrow task A validation; its own evidence remains not_run.'
  }, sharedScope);
  assert.equal(unvalidatedB.validationStatus, 'not_run');
  const completedA = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: taskA,
    summary: 'Task A completes independently.'
  }, sharedScope);
  assert.equal(completedA.work_id, taskA);
  assert.deepEqual(completedA.changedFiles || [], [], 'task A must not claim task B mutations');
  resetToolActivity();
  const sharedWorkspaceScope = { publicHttpOnly: true };
  const taskE = await startTask('shared-workspace-conflict');
  const taskF = await startTask('shared-workspace-conflict');
  await callTool('relai_validate', { action: 'checks', workspace: 'app', work_id: taskE, level: 'standard', complete: false }, sharedWorkspaceScope);
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: taskF,
    path: 'src/index.js',
    oldText: 'console.log("changed after validation");',
    newText: 'console.log("changed by another task");'
  }, sharedWorkspaceScope);
  const completedE = await callTool('relai_work', { action: 'finish',
    workspace: 'app',
    work_id: taskE,
    summary: 'Task E stays valid because task F changed content outside task E validation scope.'
  }, sharedWorkspaceScope);
  assert.equal(completedE.work_id, taskE);
  assert.equal(getToolActivity().tasks.some(task => task.taskId === taskF), true, 'task F must remain active after task E completes');
  await callTool('relai_work', {
    action: 'cancel', workspace: 'app', work_id: taskF, reason: 'Unrelated shared-workspace coverage complete.'
  }, sharedWorkspaceScope);

  resetToolActivity();
  const overlapScope = { publicHttpOnly: true };
  const taskG = await startTask('overlapping-task-scope');
  await callTool('relai_edit', {
    workspace: 'app', work_id: taskG, path: 'src/overlap.js', content: 'export const owner = "task-g";\n'
  }, overlapScope);
  const taskH = await startTask('overlapping-task-scope');
  await callTool('relai_validate', { action: 'checks', workspace: 'app', work_id: taskG, level: 'standard', complete: false }, overlapScope);
  await callTool('relai_edit', {
    workspace: 'app',
    work_id: taskH,
    path: 'src/overlap.js',
    oldText: 'export const owner = "task-g";',
    newText: 'export const owner = "task-h";'
  }, overlapScope);
  const completedG = await callTool('relai_work', { action: 'finish',
    workspace: 'app', work_id: taskG,
    summary: 'Overlapping work made the previous validation stale; the agent may still close its durable session.'
  }, overlapScope);
  assert.equal(completedG.completionKnown, true);
  assert.equal(completedG.validationStatus, 'stale');
  assert.equal(getToolActivity().tasks.some(task => task.taskId === taskH), true, 'the overlapping task must remain active');
  await callTool('relai_work', {
    action: 'cancel', workspace: 'app', work_id: taskH, reason: 'Overlap reconciliation coverage complete.'
  }, overlapScope);

  console.log('Task-scoped atomic, standalone, retry, restart, unrelated-concurrency, overlap, and multi-chat completion tests passed.');
} finally {
  await flushAuditWrites();
  await flushTaskHistoryPersistence();
  resetFallbackExecutions();
  await flushLocalAnalytics();
  resetToolActivity();
  await repositoryIntelligence.shutdown();
  resetTaskHistoryCaches();
  if (previousConfig == null) delete process.env.REL_AI_MCP_CONFIG;
  else process.env.REL_AI_MCP_CONFIG = previousConfig;
  fs.rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
}

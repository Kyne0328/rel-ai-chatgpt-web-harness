import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Worker } from 'node:worker_threads';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { DatabaseSync } from 'node:sqlite';
import { registerHooks } from 'node:module';
import { clearTaskHistory, commitInstalledReadWorkScope, flushTaskHistoryPersistence, readTaskHistory, readTaskHistoryPage, readRecentTaskHistoryEvents, readRecentTaskHistoryEventsPage, recordTaskActivityEvent, recordTaskBackgroundOperation, recordTaskHistoryEvent, readInstalledWorkObservation } from '../src/taskHistoryStore.ts';
import { openStateDatabase } from '../src/stateDatabase.ts';
import { checkWorkWriterLifetime } from './helpers/work-writer-lifetime.mjs';
import {
  clearTaskHistory as clearStoredTaskHistory, listSessionSummaries, listSessionSummaryPage, observeTaskHistoryClearRevision,
  pruneSessionsAsync, readCommittedTaskHistoryAuthority, readSession, removeWorkspaceSessions,
  reserveTaskHistoryReadChange, settleTaskHistoryReadChange, writeSession
} from '../src/taskHistoryStorage.ts';
import { matchesDrainedExecCancellation } from '../src/tools/task.js';
import { readTaskIntegrity } from '../src/taskIntegrity.ts';
import { beginConnectorToolCall, createToolActivityTracker, getToolActivity, installedWorkObservationOf } from '../src/toolActivity.js';
import { installTaskHistoryReadFences } from '../src/taskHistoryPersistence.ts';
import {
  acquireWorkReadLease as acquireUnrecoverableWorkReadLease, adoptWorkWriterCompatibility, assertWorkMutationAllowed,
  installWorkReadHandoffStorage, releaseWorkReadLease, verifyWorkWriterCompatibility
} from '../src/workReadHandoffStorage.ts';

// These pre-existing storage fixtures intentionally model a claim without OS custody.
const acquireWorkReadLease = (db, workId, token) => acquireUnrecoverableWorkReadLease(db,workId,token,null);

const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-history-projections-'));
const db = openStateDatabase({ stateDir });
try {
  await checkWorkWriterLifetime(stateDir);
  const previousClaimFormat = new DatabaseSync(':memory:');
  try {
    previousClaimFormat.exec(`CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) STRICT;
      INSERT INTO state_meta VALUES('schema_version','2'),('extension_schema_version','6');
      CREATE TABLE work_read_handoff_leases_v1(work_id TEXT PRIMARY KEY,token TEXT NOT NULL UNIQUE) STRICT;
      INSERT INTO work_read_handoff_leases_v1 VALUES('old-claim','11111111-1111-4111-8111-111111111111');`);
    assert.throws(() => installWorkReadHandoffStorage(previousClaimFormat), {code:'TASK_HISTORY_HANDOFF_UNAVAILABLE'},
      'an unsupported earlier table cannot be silently rewritten into recoverable custody');
    assert.equal(previousClaimFormat.prepare('SELECT token FROM work_read_handoff_leases_v1 WHERE work_id=?')
      .get('old-claim').token,'11111111-1111-4111-8111-111111111111');
  } finally { previousClaimFormat.close(); }

  // The installed parent's bounded Read claim excludes ordinary Work writers
  // across two connections without retaining a SQLite writer transaction for
  // the file effect. Only fresh, test-owned Work rows are used here.
  const handoffConfig = {stateDir:path.join(stateDir,'handoff')};
  let ownerDb = openStateDatabase(handoffConfig);
  const peerDb = openStateDatabase(handoffConfig);
  const earlierWriter = new DatabaseSync(path.join(handoffConfig.stateDir,'durable-state.sqlite'));
  const workId = 'handoff-work', otherId = 'handoff-other';
  const requestId = '11111111-1111-4111-8111-111111111111';
  const peerRequestId = '22222222-2222-4222-8222-222222222222';
  const historyRow = (id, summary) => JSON.stringify({version:3,id,taskId:id,sessionId:id,
    workspace:'app',status:'running',summary,events:[]});
  const row = id => peerDb.prepare('SELECT payload FROM task_history WHERE id=?').get(id)?.payload;
  const meta = key => peerDb.prepare('SELECT value FROM state_meta WHERE key=?').get(key)?.value;
  const putMeta = (key, value) => peerDb.prepare(`INSERT INTO state_meta(key,value) VALUES(?,?)
    ON CONFLICT(key) DO UPDATE SET value=excluded.value`).run(key,value);
  try {
    installTaskHistoryReadFences(ownerDb);
    for (const id of [workId,otherId]) ownerDb.prepare('INSERT INTO task_history(id,updated_at_ms,payload) VALUES(?,?,?)')
      .run(id,Date.now(),historyRow(id,'before'));
    ownerDb.prepare('INSERT INTO task_integrity_tasks(task_id,updated_at_ms,payload) VALUES(?,?,?)')
      .run(workId,Date.now(),'{}');
    ownerDb.prepare('INSERT INTO session_policies(workspace,task_id,updated_at_ms,payload) VALUES(?,?,?,?)')
      .run('app',workId,Date.now(),'{}');
    assert.throws(() => acquireWorkReadLease(ownerDb,workId,requestId), {code:'TASK_HISTORY_HANDOFF_UNAVAILABLE'});
    ownerDb.exec('BEGIN IMMEDIATE');
    installWorkReadHandoffStorage(ownerDb);
    assert.equal(ownerDb.isTransaction,true,'owner schema setup must not commit its caller transaction');
    ownerDb.exec('ROLLBACK');
    assert.equal(ownerDb.prepare("SELECT 1 FROM sqlite_schema WHERE name='work_read_handoff_leases_v1'").get(),undefined);
    installWorkReadHandoffStorage(ownerDb);
    assert.equal(verifyWorkWriterCompatibility(ownerDb),false,'schema setup alone is not an adopted writer cohort');
    assert.throws(() => acquireWorkReadLease(ownerDb,workId,requestId), {code:'TASK_HISTORY_HANDOFF_UNAVAILABLE'});
    const earlierWrite = earlierWriter.prepare('UPDATE task_history SET payload=? WHERE id=?');
    const historical = row(workId);
    ownerDb.exec('BEGIN IMMEDIATE');
    adoptWorkWriterCompatibility(ownerDb);
    assert.equal(ownerDb.isTransaction,true);
    ownerDb.exec('ROLLBACK');
    assert.equal(verifyWorkWriterCompatibility(ownerDb),false,'an abandoned adoption transaction leaves no marker or guards');
    earlierWrite.run(historical,workId);
    ownerDb.exec('BEGIN IMMEDIATE');
    adoptWorkWriterCompatibility(ownerDb);
    ownerDb.exec('COMMIT');
    assert.equal(verifyWorkWriterCompatibility(peerDb),true);
    assert.equal(row(workId),historical,'explicit compatibility adoption preserves exact historical Work bytes');
    assert.throws(() => earlierWrite.run(historyRow(workId,'earlier-writer'),workId),/relai_work_writer_epoch_v1/,
      'an already-open earlier publisher must not write after adoption, including through a prepared statement');
    const reopenedEarlierWriter = new DatabaseSync(path.join(handoffConfig.stateDir,'durable-state.sqlite'));
    try {
      assert.equal(reopenedEarlierWriter.prepare('SELECT payload FROM task_history WHERE id=?').get(workId).payload,historical);
      assert.throws(() => reopenedEarlierWriter.prepare('UPDATE task_history SET payload=? WHERE id=?')
        .run(historyRow(workId,'reopened-earlier-writer'),workId),/relai_work_writer_epoch_v1/);
      reopenedEarlierWriter.prepare('INSERT INTO analytics_months(month,updated_at_ms,payload) VALUES(?,?,?)')
        .run('2026-11',Date.now(),'{}');
    } finally { reopenedEarlierWriter.close(); }
    assert.equal(meta('task_history_read_settlement_v1'),undefined,'installing guards does not announce cutover readiness');
    assert.equal(meta('task_history_read_authority_v1:'+workId),'invalidated','installing guards does not seal legacy rows');
    assert.equal(acquireWorkReadLease(ownerDb,'not-created',requestId),false);
    putMeta('task_history_read_pending_v1:'+workId,JSON.stringify(['v1:'+peerRequestId]));
    assert.equal(acquireWorkReadLease(ownerDb,workId,requestId),false,'an existing accepted mutation must settle first');
    peerDb.prepare('DELETE FROM state_meta WHERE key=?').run('task_history_read_pending_v1:'+workId);
    assert.equal(acquireWorkReadLease(ownerDb,workId,requestId),true);
    assert.equal(ownerDb.isTransaction,false,'the Read effect must not hold a SQLite writer transaction');
    assert.equal(acquireWorkReadLease(peerDb,workId,peerRequestId),false);
    assert.equal(acquireWorkReadLease(peerDb,otherId,requestId),false,'one private request token cannot claim two Works');
    assert.equal(releaseWorkReadLease(peerDb,workId,peerRequestId),false);
    installWorkReadHandoffStorage(peerDb);
    assert.equal(meta('task_history_read_settlement_v1'),undefined);
    assert.equal(meta('task_history_read_authority_v1:'+workId),'invalidated','claim acquisition also does not create authority');

    const before = row(workId);
    const busy = operation => assert.throws(operation,/TASK_HISTORY_READ_IN_PROGRESS/);
    busy(() => peerDb.prepare('UPDATE task_history SET payload=? WHERE id=?').run(historyRow(workId,'changed'),workId));
    busy(() => peerDb.prepare('DELETE FROM task_history WHERE id=?').run(workId));
    busy(() => peerDb.prepare('UPDATE task_history_summaries SET status=? WHERE id=?').run('completed',workId));
    busy(() => peerDb.prepare('UPDATE task_integrity_tasks SET payload=? WHERE task_id=?').run('{"changed":true}',workId));
    busy(() => peerDb.prepare('UPDATE session_policies SET payload=? WHERE task_id=?').run('{"changed":true}',workId));
    busy(() => peerDb.prepare('DELETE FROM session_policies WHERE task_id=?').run(workId));
    busy(() => putMeta('task_history_read_pending_v1:'+workId,JSON.stringify(['v1:'+peerRequestId])));
    busy(() => putMeta('task_history_read_authority_v1:'+workId,'changed'));
    busy(() => putMeta('task_history_clear_revision_v1','1'));
    busy(() => putMeta('task_history_read_settlement_v1','1'));
    busy(() => putMeta('session_policies_legacy_migrated_v1','1'));
    busy(() => putMeta('extension_schema_version','6'));
    assert.equal(row(workId),before);
    assert.equal(meta('task_history_read_pending_v1:'+workId),undefined);

    peerDb.exec('BEGIN IMMEDIATE');
    try {
      assert.throws(() => assertWorkMutationAllowed(peerDb,workId), {code:'TASK_HISTORY_READ_IN_PROGRESS'});
      assertWorkMutationAllowed(peerDb,otherId);
      // The ordinary clear-revision seed remains a no-op, not a blocked write
      // to the shared clear fence, when another Work owns a claim.
      installTaskHistoryReadFences(peerDb);
      putMeta('task_history_read_pending_v1:'+otherId,JSON.stringify(['v1:'+peerRequestId]));
      peerDb.prepare('UPDATE task_history SET payload=? WHERE id=?').run(historyRow(otherId,'other-progress'),otherId);
      peerDb.exec('COMMIT');
    } catch (error) { peerDb.exec('ROLLBACK'); throw error; }
    assert.equal(JSON.parse(row(otherId)).summary,'other-progress');
    peerDb.prepare('INSERT INTO analytics_months(month,updated_at_ms,payload) VALUES(?,?,?)').run('2026-12',Date.now(),'{}');
    assert.equal(row(workId),before,'unrelated durable writes must not alter the claimed Work');
    // Deletes advance the shared clear revision; even another Work's deletion
    // waits until this claim ends, and its attempted projections roll back.
    busy(() => peerDb.prepare('DELETE FROM task_history WHERE id=?').run(otherId));
    assert.equal(JSON.parse(row(otherId)).summary,'other-progress');
    assert.throws(() => assertWorkMutationAllowed(peerDb,otherId), {code:'TASK_HISTORY_HANDOFF_UNAVAILABLE'});

    ownerDb.close();
    ownerDb = openStateDatabase(handoffConfig);
    assert.equal(acquireWorkReadLease(ownerDb,workId,peerRequestId),false,'closing a connection never expires an abandoned claim');
    assert.equal(releaseWorkReadLease(ownerDb,workId,requestId),true);
    assert.equal(releaseWorkReadLease(ownerDb,workId,requestId),false);
    peerDb.prepare('UPDATE task_history SET payload=? WHERE id=?').run(historyRow(workId,'after-close'),workId);
    assert.equal(JSON.parse(row(workId)).summary,'after-close','ordinary parent audit can resume after matched child-close release');
    assert.equal(acquireWorkReadLease(ownerDb,workId,peerRequestId),true);
    assert.equal(releaseWorkReadLease(ownerDb,workId,requestId),false,'an earlier request must not clear a successor claim');
    assert.equal(releaseWorkReadLease(ownerDb,workId,peerRequestId),true);

    // Inject only process observations into an isolated module instance. This
    // proves claim recovery without signalling or inspecting real processes.
    if (process.platform === 'linux') {
      const custodyUrl = new URL('../src/workReadProcessCustody.ts',import.meta.url).href + '?custody-fixture';
      const storageUrl = new URL('../src/workReadHandoffStorage.ts',import.meta.url).href + '?custody-fixture';
      const fixtureKey = '__relaiWorkReadCustodyFixture';
      const fixture = {boot:{platform:'linux',host:'a'.repeat(64),boot:'b'.repeat(64)},
        namespace:'pid:[42]',identities:new Map(),beforeIdentity:null};
      globalThis[fixtureKey] = fixture;
      const moduleUrl = source => 'data:text/javascript,' + encodeURIComponent(source);
      const dependencies = new Map([
        ['./process.ts',moduleUrl(`export async function readProcessCreationIdentity(pid) {
          const f = globalThis.${fixtureKey}; if (f.beforeIdentity) f.beforeIdentity(pid);
          return f.identities.get(pid) || '';
        }`)],
        ['./mutationBootIdentity.js',moduleUrl(`export async function currentMutationBootIdentity() {
          return globalThis.${fixtureKey}.boot;
        }`)],
        ['node:fs',moduleUrl(`export const readlinkSync = () => globalThis.${fixtureKey}.namespace;
          export function statSync(path) {
            const value = globalThis.${fixtureKey}.identities.get(Number(path.split('/').at(-1)));
            if (value === null) throw Object.assign(new Error('fixture absent'),{code:'ENOENT'});
            if (value === undefined) throw Object.assign(new Error('fixture unreadable'),{code:'EACCES'});
            return {};
          }`)]
      ]);
      const hooks = registerHooks({resolve(specifier,context,nextResolve) {
        if (context.parentURL === storageUrl && specifier === './workReadProcessCustody.ts')
          return {url:custodyUrl,shortCircuit:true};
        if (context.parentURL === custodyUrl && dependencies.has(specifier))
          return {url:dependencies.get(specifier),shortCircuit:true};
        return nextResolve(specifier,context);
      }});
      try {
        const custody = await import(custodyUrl), recovery = await import(storageUrl);
        const childPid = 1_048_593;
        fixture.identities.set(process.pid,'linux:100');
        fixture.identities.set(childPid,'linux:200');
        const receipt = await custody.captureWorkReadProcessCustody(childPid,requestId);
        assert.throws(() => recovery.acquireWorkReadLease(ownerDb,workId,peerRequestId,receipt),
          {code:'TASK_HISTORY_HANDOFF_UNAVAILABLE'},'process custody is bound to the same private request');
        assert.equal(recovery.acquireWorkReadLease(ownerDb,workId,requestId,receipt),true);
        const preserved = row(workId);
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),false,'live parent and child retain the claim');
        fixture.identities.set(process.pid,null);
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),false,'parent death alone is not child termination');
        fixture.identities.delete(childPid);
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),false,'unreadable identity is not termination');
        fixture.identities.set(childPid,null);
        fixture.namespace = 'pid:[43]';
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),false,'other PID namespace is not absence proof');
        fixture.namespace = 'pid:[42]';
        fixture.boot.host = 'c'.repeat(64);
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),false,'other host is not death proof');
        fixture.boot.host = 'a'.repeat(64);
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),true);
        assert.equal(row(workId),preserved,'recovery must not mutate or re-attest historical Work');
        assert.equal(meta('task_history_read_authority_v1:'+workId),'invalidated');
        assert.equal(peerDb.prepare('SELECT 1 FROM work_read_handoff_leases_v1 WHERE work_id=? AND token=?')
          .get(workId,requestId),undefined,'the former Rust child cannot reuse its matched claim');
        assert.equal(acquireWorkReadLease(ownerDb,workId,requestId),true);
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),false,'legacy null custody never authorizes recovery');
        assert.equal(releaseWorkReadLease(ownerDb,workId,requestId),true);

        fixture.identities.set(process.pid,'linux:100');
        fixture.identities.set(childPid,'linux:200');
        const next = await custody.captureWorkReadProcessCustody(childPid,peerRequestId);
        assert.equal(recovery.acquireWorkReadLease(ownerDb,workId,peerRequestId,next),true);
        // A concurrent recovery can release the old row and a subsequent
        // request can acquire a new one while OS observations are pending.
        fixture.identities.set(process.pid,null);
        fixture.identities.set(childPid,null);
        fixture.beforeIdentity = () => {
          fixture.beforeIdentity = null;
          assert.equal(releaseWorkReadLease(ownerDb,workId,peerRequestId),true);
          assert.equal(acquireWorkReadLease(ownerDb,workId,requestId),true);
        };
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),false,'CAS recovery must preserve the successor claim');
        assert.equal(releaseWorkReadLease(ownerDb,workId,requestId),true);
        fixture.identities.set(process.pid,'linux:100');
        fixture.identities.set(childPid,'linux:200');
        const reusedPidReceipt = await custody.captureWorkReadProcessCustody(childPid,requestId);
        assert.equal(recovery.acquireWorkReadLease(ownerDb,workId,requestId,reusedPidReceipt),true);
        fixture.identities.set(process.pid,'linux:101');
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),false,'one replaced identity cannot stand for both');
        fixture.identities.set(childPid,'linux:201');
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),true,'different creation identities prove both recorded processes ended');
        fixture.identities.set(process.pid,'linux:100');
        fixture.identities.set(childPid,'linux:200');
        const rebootReceipt = await custody.captureWorkReadProcessCustody(childPid,peerRequestId);
        assert.equal(recovery.acquireWorkReadLease(ownerDb,workId,peerRequestId,rebootReceipt),true);
        fixture.boot.boot = 'd'.repeat(64);
        assert.equal(await recovery.recoverAbandonedWorkReadLease(peerDb,workId),true,'a verified later kernel boot on the same host ends both lifetimes');
      } finally { hooks.deregister(); delete globalThis[fixtureKey]; }
    }
  } finally { ownerDb.close(); peerDb.close(); earlierWriter.close(); }

  const session = { version: 3, id: 'large', taskId: 'large', sessionId: 'large', status: 'completed', workspace: 'app',
    events: [{ eventId: 'one', timestamp: '2026-10-01T00:00:00Z', metadata: { text: 'x'.repeat(1024 * 1024) } },
      { eventId: 'two', timestamp: '2026-10-02T00:00:00Z' }] };
  const insert = db.prepare('INSERT INTO task_history(id,updated_at_ms,payload) VALUES(?,?,?)');
  insert.run(session.id, Date.now(), JSON.stringify(session));
  function assertAccounting(store = db) {
    const counted = store.prepare('SELECT SUM(bytes) AS bytes FROM task_history_storage_usage').get().bytes;
    const actual = store.prepare(`SELECT
      (SELECT COALESCE(SUM(length(CAST(payload AS BLOB))),0) FROM task_history) +
      (SELECT COALESCE(SUM(length(CAST(payload AS BLOB))),0) FROM task_history_events) AS bytes`).get().bytes;
    assert.equal(counted, actual, 'insert, update and delete must keep retained-byte counters exact');
  }
  assertAccounting();
  const summary = db.prepare('SELECT payload FROM task_history_summaries WHERE id=?').get(session.id).payload;
  assert.ok(summary.length < 1024, 'dashboard summaries must not contain multi-event timeline payloads');
  const snapshotHistoryDirectory = path.join(stateDir, 'sessions');
  assert.equal(listSessionSummaries(snapshotHistoryDirectory, 100)[0].id, 'large');
  assert.equal(listSessionSummaries(snapshotHistoryDirectory, 100)[0].recordedEventCount, 2,
    'summary tool-call count must come from the persisted Activity index, not the lifecycle counter');
  assert.equal(listSessionSummaryPage(snapshotHistoryDirectory, { workspace: 'app' }).items[0].recordedEventCount, 2);
  session.events = [session.events[1], { eventId: 'three', timestamp: '2026-10-03T00:00:00Z', summary: 'latest' }];
  db.prepare('UPDATE task_history SET payload=?,updated_at_ms=? WHERE id=?').run(JSON.stringify(session), Date.now(), session.id);
  assertAccounting();
  // Retained indexed events survive timeline rotation and remain counted.
  assert.equal(db.prepare('SELECT COUNT(*) AS n FROM task_history_events').get().n, 3);
  assert.equal(listSessionSummaries(snapshotHistoryDirectory, 100)[0].recordedEventCount, 3);
  assert.equal(listSessionSummaryPage(snapshotHistoryDirectory, { workspace: 'app' }).items[0].recordedEventCount, 3);
  db.exec('BEGIN IMMEDIATE');
  db.prepare('DELETE FROM task_history WHERE id=?').run(session.id);
  assertAccounting();
  db.exec('ROLLBACK');
  assertAccounting();
  db.prepare('INSERT INTO task_integrity_tasks(task_id,updated_at_ms,payload) VALUES(?,?,?)')
    .run('large', Date.now(), JSON.stringify({ version: 1, taskId: 'large', workspace: 'app', taskOwnedChangedFiles: [] }));
  assert.ok(readTaskIntegrity({ stateDir }, 'large', 'app'));

  // Maintenance waits in the worker while the service event loop remains usable.
  const blocker = new Worker(`
    const { parentPort, workerData } = require('node:worker_threads');
    const { DatabaseSync } = require('node:sqlite');
    const db = new DatabaseSync(workerData); db.exec('BEGIN IMMEDIATE');
    parentPort.postMessage('locked');
    parentPort.once('message', () => { db.exec('ROLLBACK'); db.close(); });
  `, { eval: true, workerData: path.join(stateDir, 'durable-state.sqlite') });
  const exited = once(blocker, 'exit');
  try {
    await once(blocker, 'message');
    const maintenance = pruneSessionsAsync(path.join(stateDir, 'sessions'));
    let timerFired = false;
    await new Promise(resolve => setTimeout(() => { timerFired = true; resolve(); }, 30));
    assert.equal(timerFired, true);
    assert.equal(listSessionSummaries(path.join(stateDir, 'sessions'), 100).length, 1,
      'summary readers must continue while another connection owns the writer lock');
    assert.equal(readSession(path.join(stateDir, 'sessions'), 'large').id, 'large');
    assert.equal(readTaskIntegrity({ stateDir }, 'large', 'app').taskId, 'large',
      'task authorization reads must remain available under writer contention');
    blocker.postMessage('release');
    await exited;
    await maintenance;
  } finally { await blocker.terminate(); }
  db.prepare('DELETE FROM task_history WHERE id=?').run(session.id);
  assertAccounting();
  assert.equal(db.prepare('SELECT COUNT(*) AS n FROM task_history_summaries').get().n, 0);


  // A failing synchronous save must not consume an earlier, already-staged
  // event. An explicit retry may save the new event; the failed call must not.
  for (const recovery of ['flush', 'retry']) {
    const id = 'sync-write-recovery-' + recovery;
    const record = (eventId, defer = false) => recordTaskActivityEvent({ stateDir }, {
      task: { id, workspace: 'app', status: 'planning' },
      activityEvent: { eventId, timestamp: '2026-10-01T00:00:00Z', summary: eventId }
    }, { defer });
    const ids = () => readSession(snapshotHistoryDirectory, id).events.map(event => event.eventId);
    record('base');
    record('accepted', true);
    db.exec("CREATE TRIGGER fail_sync_save BEFORE UPDATE ON task_history BEGIN SELECT RAISE(ABORT,'fixture transient write'); END");
    try {
      for (let attempt = 0; attempt < 2; attempt++) assert.throws(() => record('new'), /fixture transient write/);
      assert.deepEqual(ids(), ['base'], 'the rejected synchronous attempts must not have committed');
    } finally {
      db.exec('DROP TRIGGER fail_sync_save');
    }
    if (recovery === 'retry') record('new');
    assert.equal((await flushTaskHistoryPersistence()).ok, true);
    assert.deepEqual(ids(), recovery === 'retry' ? ['base', 'accepted', 'new'] : ['base', 'accepted'],
      'recovery must preserve earlier accepted history exactly once, without replaying a rejected save or overwriting a successful retry');
  }

  const clearConfig = { stateDir: path.join(stateDir, 'clear-boundary') };
  const historyDirectory = path.join(clearConfig.stateDir, 'sessions');
  const stage = (id, eventId) => recordTaskActivityEvent(clearConfig, {
    task: { id, taskId: id, sessionId: id, workspace: 'app', status: 'planning', title: eventId, startedAt: new Date().toISOString() },
    activityEvent: { eventId, timestamp: new Date().toISOString(), summary: eventId }
  }, { defer: true });

  stage('old-task', 'old-event');
  const oldFlush = flushTaskHistoryPersistence();
  const clearing = clearTaskHistory(clearConfig);
  assert.equal(clearTaskHistory(clearConfig), clearing, 'overlapping clears must share one bounded deletion');
  await clearing;
  await oldFlush;
  assert.equal(readSession(historyDirectory, 'old-task'), null, 'an already-posted worker write must not resurrect cleared history');

  stage('same-task', 'before-clear');
  const oldSameTaskFlush = flushTaskHistoryPersistence();
  const clearWithFreshEvents = clearTaskHistory(clearConfig);
  stage('same-task', 'after-clear');
  stage('fresh-task', 'fresh-event');
  await clearWithFreshEvents;
  await oldSameTaskFlush;
  await flushTaskHistoryPersistence();
  const sameTask = readSession(historyDirectory, 'same-task');
  assert.ok(sameTask.events.some(event => event.eventId === 'after-clear'), 'fresh events must persist after deletion');
  assert.equal(sameTask.events.some(event => event.eventId === 'before-clear'), false, 'fresh events must not merge cleared timeline data back in');
  assert.ok(readSession(historyDirectory, 'fresh-task'), 'new tasks accepted during clear must survive');

  const staleTime = new Date(Date.now() - 24 * 60 * 60 * 1000).toISOString();
  for (const [name, read] of [
    ['page', () => readTaskHistoryPage(clearConfig, { activeTaskIds: [] }).tasks],
    ['full', () => readTaskHistory(clearConfig, {}, { activeTaskIds: [] })],
    ['summary', () => readTaskHistory(clearConfig, {}, { activeTaskIds: [], summary: true })]
  ]) {
    await clearTaskHistory(clearConfig);
    writeSession(historyDirectory, {
      id: 'stale-reader-task', taskId: 'stale-reader-task', sessionId: 'stale-reader-task',
      workspace: 'app', title: 'Persisted stale task', status: 'planning', state: 'planning',
      startedAt: staleTime, updatedAt: staleTime, lastActivityAt: staleTime,
      events: [{ eventId: 'stale-reader-event', timestamp: staleTime, summary: 'Old event' }]
    });
    const readerClear = clearTaskHistory(clearConfig);
    stage('fresh-reader-task', `fresh-${name}`);
    assert.equal(read().some(task => task.id === 'stale-reader-task'), false, `${name} reader must not reconcile a pre-clear stored row back into pending history`);
    assert.deepEqual(readRecentTaskHistoryEvents(clearConfig), [], 'storage event readers must respect the clear boundary');
    assert.deepEqual(readRecentTaskHistoryEventsPage(clearConfig).entries, [], 'paged event readers must respect the clear boundary');
    await readerClear;
    await flushTaskHistoryPersistence();
    assert.equal(readSession(historyDirectory, 'stale-reader-task'), null, `${name} reader must not resurrect cleared history after flushing`);
    assert.ok(readSession(historyDirectory, 'fresh-reader-task'), `${name} reader must preserve legitimate post-clear events`);
  }

  const originalExec = DatabaseSync.prototype.exec;
  DatabaseSync.prototype.exec = function(sql) {
    if (sql === 'DELETE FROM task_history') throw new Error('fixture history deletion failure');
    return originalExec.call(this, sql);
  };
  try {
    stage('pending-only', 'unsaved-before-failed-clear');
    const failedClear = clearTaskHistory(clearConfig);
    stage('pending-only', 'fresh-during-failed-clear');
    await assert.rejects(failedClear, /fixture history deletion failure/, 'durable deletion failures must reach the caller');
    assert.ok(readSession(historyDirectory, 'fresh-reader-task'), 'failed deletion must not claim persisted history was removed');
  } finally {
    DatabaseSync.prototype.exec = originalExec;
  }
  await flushTaskHistoryPersistence();
  const restoredPending = readSession(historyDirectory, 'pending-only');
  assert.ok(restoredPending.events.some(event => event.eventId === 'unsaved-before-failed-clear'), 'failed clear must restore unposted pre-clear events');
  assert.ok(restoredPending.events.some(event => event.eventId === 'fresh-during-failed-clear'), 'rollback must merge rather than overwrite fresh same-task events');

  // A posted write can commit after a fresh event took its snapshot.
  // Hold just that message until the fresh event has been staged; the
  // original worker must acknowledge the old write before DELETE runs.
  const post = Worker.prototype.postMessage;
  const rollbackId = 'posted-rollback';
  const epoch = observeTaskHistoryClearRevision(clearConfig);
  const peer = readCommittedTaskHistoryAuthority(clearConfig, 'pending-only', epoch);
  assert.ok(peer);
  let deferred = false;
  const readTimeouts = [];
  Worker.prototype.postMessage = function(message, ...args) {
    if (!deferred && message?.action === 'write' && message.session?.id === rollbackId) {
      deferred = true;
      queueMicrotask(() => post.call(this, message, ...args));
      return;
    }
    return post.call(this, message, ...args);
  };
  DatabaseSync.prototype.exec = function(sql) {
    if (sql === 'BEGIN') readTimeouts.push(this.prepare('PRAGMA busy_timeout').get().timeout);
    if (sql === 'DELETE FROM task_history') {
      const { payload } = this.prepare('SELECT payload FROM task_history WHERE id=?').get(rollbackId);
      assert.deepEqual(JSON.parse(payload).events.map(event => event.eventId), ['posted-old']);
      throw new Error('fixture posted deletion failure');
    }
    return originalExec.call(this, sql);
  };
  try {
    stage(rollbackId, 'posted-old');
    const draining = flushTaskHistoryPersistence();
    const failed = clearTaskHistory(clearConfig);
    stage(rollbackId, 'during');
    assert.equal(deferred, true);
    await assert.rejects(failed, /fixture posted deletion failure/);
    await draining;
  } finally {
    DatabaseSync.prototype.exec = originalExec;
    Worker.prototype.postMessage = post;
  }
  assert.equal((await flushTaskHistoryPersistence()).ok, true);
  assert.equal(observeTaskHistoryClearRevision(clearConfig), epoch);
  const recovered = readCommittedTaskHistoryAuthority(clearConfig, rollbackId, epoch);
  assert.deepEqual(recovered?.events.map(event => event.eventId), ['posted-old', 'during'],
    'rollback after a posted write must keep both events exactly once with their restored seal');
  assert.deepEqual(readCommittedTaskHistoryAuthority(clearConfig, 'pending-only', epoch), peer);
  assert.deepEqual(readTimeouts, [0, 25], 'only the read under the local clear may wait briefly for the worker');
  const rollbackDb = openStateDatabase(clearConfig);
  try {
    assert.equal(rollbackDb.prepare('SELECT COUNT(*) AS n FROM task_history_events WHERE task_id=?').get(rollbackId).n, 2);
    assertAccounting(rollbackDb);
  } finally { rollbackDb.close(); }
  await clearTaskHistory(clearConfig);
  assert.equal(readSession(historyDirectory, 'fresh-reader-task'), null, 'a subsequent clear must recover after a failed deletion');
  assert.equal(readSession(historyDirectory, 'pending-only'), null, 'a subsequent successful clear must delete restored pending history');

  // Work authority is tied to the exact row, not an installed DB marker or a
  // stamp assigned after a stale worker finally reaches the database.
  const authorityConfig = { stateDir: path.join(stateDir, 'work-read-authority') };
  const authorityDir = path.join(authorityConfig.stateDir, 'sessions');
  const authorityDb = openStateDatabase(authorityConfig);
  try {
    const id = 'fresh-owned-work';
    const principalFingerprint = 'stock-fixture-principal';
    const base = {
      id, workspace: 'app', principalFingerprint, status: 'running',
      plan: { revision: 1, steps: [{ id: 'one', title: 'Read an authorized file', status: 'in_progress' }] }
    };
    const stageAuthority = (task, defer = false) => recordTaskActivityEvent(authorityConfig, { task }, { defer });
    const readAuthority = (epoch = observeTaskHistoryClearRevision(authorityConfig)) =>
      readCommittedTaskHistoryAuthority(authorityConfig, id, epoch);
    const marker = (rowId = id) => authorityDb.prepare("SELECT value FROM state_meta WHERE key=?").get('task_history_read_authority_v1:' + rowId)?.value;
    const legacyRow = () => authorityDb.prepare('SELECT payload,updated_at_ms FROM task_history WHERE id=?').get(id);
    const selectedOwner = { principalFingerprint, workspace: 'app' };

    // Merely reading or updating pre-existing stock Work cannot prove
    // another supported older caller has drained its in-memory authority.
    // Its legitimate ordinary Work lifecycle remains visible and settles.
    const stockId = 'stock-work';
    writeSession(authorityDir, {...base,id:stockId});
    const stockEpoch = observeTaskHistoryClearRevision(authorityConfig);
    const stockPending = reserveTaskHistoryReadChange(authorityConfig,stockId,stockEpoch,selectedOwner);
    assert.equal(marker(stockId), undefined);
    stageAuthority({...base,id:stockId,plan:{revision:2,steps:[{id:'one',title:'Stock owner updated Work',status:'completed'}]}});
    settleTaskHistoryReadChange(authorityConfig,stockPending,record =>
      record.principalFingerprint === principalFingerprint && record.plan.revision === 2);
    assert.equal(readSession(authorityDir,stockId).plan.revision,2);
    assert.equal(marker(stockId),'invalidated');
    assert.equal(readCommittedTaskHistoryAuthority(authorityConfig,stockId,stockEpoch),null);

    // A newly written, fenced Work owns its receipt across further updates.
    stageAuthority(base);
    assert.equal(readAuthority()?.principalFingerprint, principalFingerprint);
    assert.match(marker(), /^v1:[0-9]+:[a-f0-9]{64}$/);
    const storage = new URL('../src/taskHistoryStorage.ts', import.meta.url).href;
    const reloaded = execFileSync(process.execPath, ['--input-type=module', '--eval', `
      import { observeTaskHistoryClearRevision, readCommittedTaskHistoryAuthority } from ${JSON.stringify(storage)};
      const config = JSON.parse(process.argv[1]);
      const item = readCommittedTaskHistoryAuthority(config, ${JSON.stringify(id)}, observeTaskHistoryClearRevision(config));
      process.stdout.write(JSON.stringify(item && { workspace: item.workspace, status: item.status }));
    `, JSON.stringify(authorityConfig)], { encoding: 'utf8' });
    assert.deepEqual(JSON.parse(reloaded), { workspace: 'app', status: 'running' },
      'another process must observe committed, not in-memory, Work authority');

    const declaredEpoch = observeTaskHistoryClearRevision(authorityConfig);
    const firstPending = reserveTaskHistoryReadChange(authorityConfig, id, declaredEpoch, selectedOwner);
    const secondPending = reserveTaskHistoryReadChange(authorityConfig, id, declaredEpoch, selectedOwner);
    assert.equal(readAuthority(), null, 'a valid old receipt must not admit a concurrent read');
    settleTaskHistoryReadChange(authorityConfig, firstPending, 'unchanged');
    assert.equal(readAuthority(), null, 'one successful operation cannot release a different pending operation');
    settleTaskHistoryReadChange(authorityConfig, secondPending, record => record.principalFingerprint === principalFingerprint);
    assert.equal(readAuthority()?.status, 'running');

    // A normal cancellation can be overtaken by its own finite Exec drain.
    // Exercise both writer encodings and the original reservation, not handler output.
    for (const retainingOutput of [false,true]) {
      const workId = retainingOutput ? 'exec-cancel-retained' : 'exec-cancel-after-drain', now = Date.now() - 100;
      const iso = delta => new Date(now + delta).toISOString();
      const active = {...base, id:workId, sessionId:workId, createdAt:iso(0), updatedAt:iso(0),
        currentOperations:[{id:'fixture-exec',internalOperation:'exec'}],activeCalls:1};
      const request = {taskId:workId, taskIdentityVersion:2, taskIdExplicit:true, taskHistoryEligible:true,
        operationId:'request-event',eventId:'request-event',auditId:'request-audit',workspace:base.workspace,ok:true,
        tool:'work.cancel', action:'work.cancel', eventType:'task.cancellation.requested',
        taskCancellationStatus:'cancelling',ts:iso(1)};
      const terminal = {...active,status:'cancelled',endReason:'explicit_cancellation',terminalReason:'Stop fixture',
        activeCalls:0,currentOperations:[],cancellationInitiator:'connector_client',
        cancelledAt:now+2,endedAt:now+2,updatedAt:iso(2)};
      const committed = {...request,operationId:'',eventId:'commit-event',auditId:'commit-audit',ts:iso(3),action:'cancel',
        eventType:'task.cancellation.committed',taskCancellationStatus:'cancelled',endReason:'explicit_cancellation'};
      stageAuthority(active);
      const reservation = reserveTaskHistoryReadChange(authorityConfig, workId, declaredEpoch, selectedOwner);
      assert.equal(reservation.requiresReadAuthority,true);
      recordTaskHistoryEvent(authorityConfig,request);
      // The handler may have left the tracker while its fallback still holds
      // cancellation open to retain output. Commit that producer before the
      // live cancellation and deferred audit, in their real writer order.
      const retaining = {...active,activeCalls:0,currentOperations:[],cancellationInitiator:'connector_client'};
      const witness = {cancelId:request.operationId,operationId:'fixture-exec',startedAt:iso(0),
        cancellationRequestedAt:iso(1),revision:2,principalFingerprint,createdAt:active.createdAt,plan:active.plan};
      const exec = {operationId:witness.operationId,workId,workspace:base.workspace,noticeScope:principalFingerprint,
        tool:'relai_exec',startedAt:iso(0),cancellationRequestedAt:iso(1),cancellationReason:terminal.terminalReason,
        completedAt:iso(2),status:'cancelled',phase:'result-ready',revision:3,result:{cancelled:true,terminationConfirmed:true}};
      if (retainingOutput) recordTaskBackgroundOperation(authorityConfig,workId,exec);
      stageAuthority(terminal);
      const accepts = (row, audit = request) => matchesDrainedExecCancellation(
        retainingOutput ? retaining : active,terminal,row,audit,retainingOutput ? witness : null);
      assert(accepts(readSession(authorityDir,workId)),'numeric terminal snapshot must match the exact live producer');
      recordTaskHistoryEvent(authorityConfig,committed);
      const row = readSession(authorityDir,workId);
      assert.equal(row.endedAt,committed.ts);
      assert(accepts(row),'the deferred commit must match its own exact ISO stamp');
      if (retainingOutput) {
        assert.equal(matchesDrainedExecCancellation(retaining,terminal,row,request),false,'no status-only acceptance');
        for (const mismatch of [{cancelId:'old-cancel'}, {operationId:'old-exec'}, {principalFingerprint:'other-owner'},
          {createdAt:iso(-1)}, {plan:{...base.plan,revision:2}}, {startedAt:iso(-1)}, {cancellationRequestedAt:iso(0)}]) {
          assert.equal(matchesDrainedExecCancellation(retaining,terminal,row,request,{...witness,...mismatch}),false);
        }
        for (const mismatch of [{workId:'other-work'}, {workspace:'elsewhere'}, {noticeScope:'other-owner'},
          {tool:'relai_read'}, {revision:witness.revision}, {completedAt:iso(4)}, {cancellationReason:'different'},
          {status:'running'}, {phase:'stopping'}, {result:{cancelled:true,terminationConfirmed:false}}]) {
          assert.equal(accepts({...row,backgroundOperations:[{...exec,...mismatch}]}),false);
        }
        assert.equal(accepts({...row,backgroundOperations:[exec,exec]}),false);
        assert.equal(accepts({...row,backgroundOperations:[]}),false);
        assert.equal(accepts(row,{...request,duplicateRequest:true}),false);
      }
      for (const mismatch of [{eventId:'old-event'}, {auditId:'old-audit'}, {taskId:'other-task'}]) {
        assert.equal(accepts(row,{...request,...mismatch}),false);
      }
      for (const mismatch of [{id:'other-task'}, {workspace:'elsewhere'}, {principalFingerprint:'other-owner'},
        {createdAt:iso(-1)}, {plan:{...base.plan, revision:2}}, {plan:{...base.plan, steps:[]}},
        {status:'completed',completedAt:iso(3)}, {completionKnown:true}, {endReason:'explicit_completion'},
        {endedAt:iso(4),updatedAt:iso(4),cancelledAt:iso(4)}, {events:row.events.filter(e => e.eventId !== committed.eventId)},
        {events:row.events.map(e => e.eventId === committed.eventId ? {...e,taskId:'other-task'} : e)}]) {
        assert.equal(accepts({...row,...mismatch}),false);
      }
      const pending = () => authorityDb.prepare('SELECT value FROM state_meta WHERE key=?')
        .get('task_history_read_pending_v1:' + workId)?.value;
      const reject = change => assert.throws(() => settleTaskHistoryReadChange(authorityConfig,change,accepts),
        /no longer owns its history fence|accepted Work scope was not committed/);
      reject({...reservation,token:'v1:00000000-0000-4000-8000-000000000000'});
      reject({...reservation,fence:{...reservation.fence,clearRevision:'invalid-epoch'}});
      reject({...reservation,fence:{...reservation.fence,stamp:Number.MAX_SAFE_INTEGER}});
      assert.deepEqual(JSON.parse(pending()),[reservation.token]);
      assert.equal(readCommittedTaskHistoryAuthority(authorityConfig,workId,declaredEpoch),null);
      if (retainingOutput) {
        assert.throws(() => settleTaskHistoryReadChange(authorityConfig,reservation,stored =>
          matchesDrainedExecCancellation(retaining,terminal,stored,request,{...witness,cancelId:'old-cancel'})),
          /accepted Work scope was not committed/);
        assert.deepEqual(JSON.parse(pending()),[reservation.token]);
      }
      settleTaskHistoryReadChange(authorityConfig,reservation,accepts);
      assert.equal(pending(),undefined);
      assert.equal(readCommittedTaskHistoryAuthority(authorityConfig,workId,declaredEpoch)?.status,'cancelled');
      reject(reservation);
    }

    stageAuthority({ ...base, title: 'queued before old writer' }, true);
    const before = legacyRow();
    const terminal = JSON.stringify({ ...JSON.parse(before.payload), status: 'completed', state: 'ended',
      completionKnown: true, completedAt: new Date().toISOString(), endedAt: new Date().toISOString() });
    // Old writers do not know the metadata protocol; the DB trigger must
    // erase the authority even if a separate app still holds the same WAL.
    authorityDb.prepare('UPDATE task_history SET payload=?,updated_at_ms=? WHERE id=?').run(terminal, before.updated_at_ms + 1, id);
    assert.equal(marker(), 'invalidated');
    assert.equal(readAuthority(), null);
    assert.equal((await flushTaskHistoryPersistence()).ok, false, 'the old queued snapshot must conflict');
    assert.equal(legacyRow().payload, terminal);
    assert.equal(readSession(authorityDir, id).status, 'completed');

    const epoch = observeTaskHistoryClearRevision(authorityConfig);
    const legacySettlement = reserveTaskHistoryReadChange(authorityConfig,id,epoch,selectedOwner);
    stageAuthority({...JSON.parse(terminal),currentActivity:'A later owned observation'},true);
    assert.equal((await flushTaskHistoryPersistence()).ok,true);
    settleTaskHistoryReadChange(authorityConfig,legacySettlement,record =>
      record.principalFingerprint === principalFingerprint && record.status === 'completed');
    assert(legacyRow().updated_at_ms > before.updated_at_ms + 1,'the actual ordinary worker wrote again');
    assert.equal(marker(),'invalidated','later ordinary work must not re-attest a stock-mutated row');
    assert.equal(readAuthority(epoch),null);

    const erasedPending = reserveTaskHistoryReadChange(authorityConfig, id, epoch, selectedOwner);
    stageAuthority({ ...base, id: 'queued-before-clear' }, true);
    authorityDb.prepare('DELETE FROM task_history WHERE id=?').run(id);
    assert.notEqual(observeTaskHistoryClearRevision(authorityConfig), epoch);
    assert.equal(marker(), undefined, 'erasing a row must erase its task-specific authority metadata');
    assert.equal(readAuthority(epoch), null);
    assert.throws(() => settleTaskHistoryReadChange(authorityConfig, erasedPending, () => true), /no longer owns its history fence/);
    assert.equal((await flushTaskHistoryPersistence()).ok, false, 'a pending insert from the erased epoch must conflict');
    assert.equal(readSession(authorityDir, 'queued-before-clear'), null);

    const emptyEpoch = observeTaskHistoryClearRevision(authorityConfig);
    stageAuthority({ ...base, id: 'queued-before-empty-clear' }, true);
    assert.notEqual(clearStoredTaskHistory(authorityConfig), emptyEpoch);
    assert.equal((await flushTaskHistoryPersistence()).ok, false, 'clearing empty history must also fence pending inserts');
    assert.equal(readSession(authorityDir, 'queued-before-empty-clear'), null);
    assert.equal(authorityDb.prepare("SELECT value FROM state_meta WHERE key='task_history_read_settlement_v1'").get(), undefined,
      'a writer prerequisite must not enable native Read promotion by itself');

    const workRoot = path.join(authorityConfig.stateDir, 'work-project');
    fs.mkdirSync(workRoot, { mode:0o700 });
    const scopeConfig = { ...authorityConfig, workspaces:{ project:{path:workRoot} } };
    const owner = 'R'.repeat(43);
    const operation = beginConnectorToolCall({tool:'relai_work', createTask:true, connector:false,
      principalFingerprint:owner, workspace:''});
    try {
      const workId = operation.taskId;
      const firstPlan = {revision:1, steps:[{id:'one', title:'Inspect project', status:'in_progress'}]};
      operation.update({plan:firstPlan});
      const session = getToolActivity().tasks.find(item => item.id === workId);
      assert.equal(session.principalFingerprint, owner);
      recordTaskActivityEvent(scopeConfig, {task:session});
      const raw = () => authorityDb.prepare('SELECT payload,updated_at_ms FROM task_history WHERE id=?').get(workId);
      const intentFor = ({workspace, fingerprint = owner, progress}) => {
        const before = raw();
        return {
          workId, principalFingerprint:fingerprint, updatedAtMs:before.updated_at_ms,
          clearRevision:Number(observeTaskHistoryClearRevision(scopeConfig)),
          payloadSha256:createHash('sha256').update(before.payload).digest('hex'),
          previousWorkspace:workspace, targetAlias:'project', ...(progress ? {taskProgress:progress} : {})
        };
      };
      const intent = intentFor({workspace:null,progress:{id:'one',status:'completed',detail:'Fixture confirmed'}});
      await assert.rejects(commitInstalledReadWorkScope(scopeConfig, intent), { code:'TASK_HISTORY_WRITE_CONFLICT' });
      // Test only: simulate the future shipped authority protocol admission;
      // production startup still must not enable this marker.
      authorityDb.prepare("INSERT INTO state_meta(key,value) VALUES('task_history_read_settlement_v1','1')").run();
      const original = raw();
      await assert.rejects(commitInstalledReadWorkScope(scopeConfig, {...intent,payloadSha256:'0'.repeat(64)}));
      await assert.rejects(commitInstalledReadWorkScope(scopeConfig, {...intent,principalFingerprint:'S'.repeat(43)}));
      await assert.rejects(commitInstalledReadWorkScope(scopeConfig, {...intent,taskProgress:{id:'not-a-step',status:'completed'}}));
      const blocked = reserveTaskHistoryReadChange(scopeConfig, workId, String(intent.clearRevision),
        {principalFingerprint:owner,workspace:''});
      await assert.rejects(commitInstalledReadWorkScope(scopeConfig, intent), { code:'TASK_HISTORY_WRITE_CONFLICT' });
      settleTaskHistoryReadChange(scopeConfig, blocked, 'unchanged');
      assert.deepEqual(raw(), original);
      assert.equal(readTaskIntegrity(scopeConfig, workId), null);

      // Direct Read may update a genuinely unbound Work plan, but it
      // must never bind the display alias or create repository integrity.
      const direct = beginConnectorToolCall({tool:'relai_work',createTask:true,connector:false,
        principalFingerprint:owner,workspace:''});
      try {
        direct.update({plan:firstPlan});
        const directSession = getToolActivity().tasks.find(item => item.id === direct.taskId);
        recordTaskActivityEvent(scopeConfig,{task:directSession});
        const selectDirect = () => authorityDb.prepare('SELECT payload,updated_at_ms FROM task_history WHERE id=?').get(direct.taskId);
        const directRaw = selectDirect();
        const directIntent = {workId:direct.taskId,principalFingerprint:owner,clearRevision:intent.clearRevision,
          updatedAtMs:directRaw.updated_at_ms,payloadSha256:createHash('sha256').update(directRaw.payload).digest('hex'),
          previousWorkspace:null,targetAlias:'',taskProgress:{id:'one',status:'completed'}};
        await assert.rejects(commitInstalledReadWorkScope(scopeConfig,{...directIntent,targetAlias:'@filesystem'}));
        const directAck = await commitInstalledReadWorkScope(scopeConfig,directIntent);
        const directStored = JSON.parse(selectDirect().payload);
        assert.equal(directStored.workspace,'');
        assert.equal(directStored.plan.revision,2);
        assert.equal(directStored.plan.steps[0].status,'completed');
        assert.equal(directAck.planRevision,2);
        assert.equal(readTaskIntegrity(scopeConfig,direct.taskId),null);
        assert.equal(getToolActivity().tasks.find(item => item.id === direct.taskId).workspace,'');
      } finally { direct({ok:true}); }

      const ack = await commitInstalledReadWorkScope(scopeConfig, intent);
      assert.deepEqual(ack, {clearRevision:intent.clearRevision,updatedAtMs:raw().updated_at_ms,
        payloadSha256:createHash('sha256').update(raw().payload).digest('hex'),planRevision:2});
      const persisted = readCommittedTaskHistoryAuthority(scopeConfig, workId, String(ack.clearRevision));
      assert.equal(persisted.workspace, 'project');
      assert.deepEqual(persisted.plan, {revision:2,steps:[{id:'one',title:'Inspect project',status:'completed',detail:'Fixture confirmed'}]});
      assert.equal(readTaskIntegrity(scopeConfig, workId).workspacePath, workRoot);
      assert.equal(readTaskIntegrity(scopeConfig, workId).baseline.pending, true);
      const live = getToolActivity().tasks.find(item => item.id === workId);
      assert.equal(live.workspace, 'project');
      assert.deepEqual(live.plan, persisted.plan);
      await assert.rejects(commitInstalledReadWorkScope(scopeConfig, intent), { code:'TASK_HISTORY_WRITE_CONFLICT' });
      const repeat = intentFor({workspace:'project',progress:{id:'one',status:'completed',detail:'Fixture confirmed'}});
      assert.deepEqual(await commitInstalledReadWorkScope(scopeConfig, repeat), ack,
        'an exact no-op must retain the existing durable row');
      // A late old in-memory snapshot cannot erase the one-time binding or
      // prefer its old plan to the scope committed through the normal writer.
      recordTaskActivityEvent(scopeConfig, {task:{ ...session, workspace:'', plan:firstPlan }});
      assert.equal(JSON.parse(raw().payload).workspace, 'project');
      assert.equal(JSON.parse(raw().payload).plan.revision, 2);
      const stale = intentFor({workspace:'project',progress:{id:'one',status:'blocked'}});
      const observation = Object.freeze({workId,principalFingerprint:owner,workspace:'project',
        clearRevision:stale.clearRevision,terminal:false});
      const tracker = createToolActivityTracker();
      const emitted = [];
      tracker.onToolActivity(event => emitted.push(event));
      const running = tracker.beginConnectorToolCall({
        tool:'relai_read',taskId:workId,workspace:'project',connector:false,
        installedWorkObservation:observation,resumeTask:readInstalledWorkObservation(scopeConfig, observation)
      });
      const began = emitted.at(-1);
      assert.equal(began.phase,'started');
      assert.equal(installedWorkObservationOf(began),observation);
      assert(!Object.hasOwn(began,'installedWorkObservation'),'private generation must not become public activity data');
      recordTaskActivityEvent(scopeConfig,began,{installedWorkObservation:installedWorkObservationOf(began)});
      clearStoredTaskHistory(scopeConfig);
      running({ok:false,error:'The Work read was revoked.'});
      const completed = emitted.at(-1);
      assert.equal(completed.phase,'finished');
      assert.equal(installedWorkObservationOf(completed),observation);
      assert.throws(() => recordTaskActivityEvent(scopeConfig,completed,
        {installedWorkObservation:installedWorkObservationOf(completed)}),{code:'TASK_HISTORY_WRITE_CONFLICT'});
      assert.throws(() => recordTaskHistoryEvent(scopeConfig,{
        taskId:workId,taskIdentityVersion:2,taskIdExplicit:true,taskHistoryEligible:true,tool:'relai_read',ok:false
      },observation),{code:'TASK_HISTORY_WRITE_CONFLICT'});
      assert.throws(() => readInstalledWorkObservation(scopeConfig, observation),
        {code:'TASK_HISTORY_WRITE_CONFLICT'});
      await assert.rejects(commitInstalledReadWorkScope(scopeConfig, stale), { code:'TASK_HISTORY_WRITE_CONFLICT' });
      assert.equal(raw(), undefined, 'late Work activity and audit must not resurrect cleared Work');
    } finally {
      operation({ok:true});
    }
  } finally { authorityDb.close(); }

  const projectedDirectory = path.join(stateDir, 'sessions');
  writeSession(projectedDirectory, { id: 'remove-by-workspace', workspace: 'remove-me', status: 'completed', events: [{ eventId: 'remove-event' }] });
  writeSession(projectedDirectory, { id: 'keep-by-workspace', workspace: 'keep-me', status: 'completed', events: [{ eventId: 'keep-event' }] });
  assert.deepEqual(removeWorkspaceSessions({ stateDir }, 'remove-me'), ['remove-by-workspace'],
    'workspace cleanup must use the summary projection instead of materializing every canonical task payload');
  assert.equal(readSession(projectedDirectory, 'remove-by-workspace'), null);
  assert.ok(readSession(projectedDirectory, 'keep-by-workspace'));
} finally {
  db.close();
  fs.rmSync(stateDir, { recursive: true, force: true });
}
console.log('Task history projection and worker maintenance checks passed');

// Public Work requests can retire only their own positively dead Read claim.
// Package selection/descriptor and OS observations are inert fixture seams;
// authorization, Work lifecycle, reservations and SQLite guards are real.
if (process.platform === 'linux') {
  const { readConfig } = await import('../src/config.js');
  const { flushAuditWrites } = await import('../src/audit.js');
  const { flushLocalAnalytics } = await import('../src/localAnalytics.js');
  const { repositoryIntelligence } = await import('../src/repository/intelligence/service.js');
  const { resetToolActivity } = await import('../src/toolActivity.js');
  const { randomUUID } = await import('node:crypto');
  const directory = fs.mkdtempSync(path.join(os.tmpdir(),'relai-work-request-reap-'));
  const previousConfig = process.env.REL_AI_MCP_CONFIG;
  const project = path.join(directory,'project'), configPath = path.join(directory,'config.json');
  fs.mkdirSync(project,{mode:0o700});
  fs.writeFileSync(configPath,JSON.stringify({version:7,stateDir:path.join(directory,'state'),
    telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
    workspaces:{app:{path:project,commands:{},testCommands:{}}}}),{mode:0o600});
  process.env.REL_AI_MCP_CONFIG = configPath;
  const callUrl = new URL('../src/tools/callTool.js',import.meta.url).href + '?work-only-reap';
  const custodyUrl = new URL('../src/workReadProcessCustody.ts',import.meta.url).href + '?work-only-reap';
  const storageUrl = new URL('../src/workReadHandoffStorage.ts',import.meta.url).href + '?work-only-reap';
  const fixtureKey = '__relaiWorkOnlyReap';
  const fixture = {selected:false,ownerPresent:true,opened:0,borrowed:0,closed:0,
    boot:{platform:'linux',host:'a'.repeat(64),boot:'b'.repeat(64)},namespace:'pid:[42]',identities:new Map()};
  globalThis[fixtureKey] = fixture;
  const moduleUrl = source => 'data:text/javascript,' + encodeURIComponent(source);
  const dependencies = new Map([
    ['./process.ts',moduleUrl(`export async function readProcessCreationIdentity(pid) {
      return globalThis.${fixtureKey}.identities.get(pid) || '';
    }`)],
    ['./mutationBootIdentity.js',moduleUrl(`export async function currentMutationBootIdentity() {
      return globalThis.${fixtureKey}.boot;
    }`)],
    ['node:fs',moduleUrl(`export const readlinkSync = () => globalThis.${fixtureKey}.namespace;
      export function statSync(path) {
        const value=globalThis.${fixtureKey}.identities.get(Number(path.split('/').at(-1)));
        if(value===null) throw Object.assign(new Error('fixture absent'),{code:'ENOENT'});
        if(value===undefined) throw Object.assign(new Error('fixture unreadable'),{code:'EACCES'});
        return {};
      }`)]
  ]);
  const selectionUrl = moduleUrl(`export const isInstalledRustBinding = name =>
    name==='relai_read' && globalThis.${fixtureKey}.selected;
    export const hasInstalledWorkReader = () => isInstalledRustBinding('relai_read');
    export const hasInstalledWorkBegin = () => false;
    export const invokeInstalledWorkBegin = () => {throw new Error('No Begin dispatch in this Work fixture.');};
    export const invokeInstalledDefaultAction = () => {throw new Error('No Read dispatch in this Work fixture.');};`);
  const ownerUrl = moduleUrl(`export async function openInstalledActionOwner() {
    const fixture=globalThis.${fixtureKey}; fixture.opened++;
    if(!fixture.ownerPresent) throw Object.assign(new Error('Fixture installed owner unavailable.'),{code:'NATIVE_ACTION_UNAVAILABLE'});
    fixture.borrowed++; return {close:async()=>{fixture.closed++;}};
  }`);
  const hooks = registerHooks({resolve(specifier,context,nextResolve) {
    if(context.parentURL===callUrl && specifier==='../mcp/installedRustActions.ts') return {url:selectionUrl,shortCircuit:true};
    if(context.parentURL===callUrl && specifier==='../nativeOrdinaryRead.js') return {url:ownerUrl,shortCircuit:true};
    if(context.parentURL===callUrl && specifier==='../workReadHandoffStorage.ts') return {url:storageUrl,shortCircuit:true};
    if(context.parentURL===storageUrl && specifier==='./workReadProcessCustody.ts') return {url:custodyUrl,shortCircuit:true};
    if(context.parentURL===custodyUrl && dependencies.has(specifier)) return {url:dependencies.get(specifier),shortCircuit:true};
    return nextResolve(specifier,context);
  }});
  let database, workId='', token='';
  try {
    const { callTool } = await import(callUrl);
    const custody = await import(custodyUrl), storage = await import(storageUrl);
    const config=readConfig();
    const context={principal:'local:trusted',publicHttpOnly:true,requestId:'work-only-reap-fixture'};
    const call=(args,extra={})=>callTool('relai_work',args,{...context,...extra});
    const began=await call({mode:'normal',action:'begin',workspace:'app',bootstrap:'none',title:'Work-only claim recovery'});
    workId=began.work_id; assert.equal(typeof workId,'string');
    await flushTaskHistoryPersistence();
    database=openStateDatabase(config);
    installTaskHistoryReadFences(database); installWorkReadHandoffStorage(database);
    database.exec('BEGIN IMMEDIATE');
    adoptWorkWriterCompatibility(database); database.exec('COMMIT');
    const childPid=1_048_593;
    const claim=async()=>{
      fixture.identities.set(process.pid,'linux:100');fixture.identities.set(childPid,'linux:200');
      token=randomUUID();
      const receipt=await custody.captureWorkReadProcessCustody(childPid,token);
      assert.equal(storage.acquireWorkReadLease(database,workId,token,receipt),true);
    };
    const held=()=>database.prepare('SELECT token FROM work_read_handoff_leases_v1 WHERE work_id=?').get(workId)?.token;
    const gone=()=>{fixture.identities.set(process.pid,null);fixture.identities.set(childPid,null);};
    const status=()=>call({action:'status',work_id:workId});
    const plan=()=>call({action:'plan',work_id:workId,steps:[{id:'one',title:'Keep exact Work scope',status:'pending'}]});
    await claim(); gone();
    assert.equal((await status()).ok,true);
    assert.equal(held(),token,'source/unselected Work must not reap');
    assert.equal(fixture.opened,0);
    fixture.selected=true;
    const opened=fixture.opened;
    await assert.rejects(()=>call({action:'status',work_id:workId},{principal:'http:foreign'}));
    assert.equal(fixture.opened,opened,'foreign Work must be rejected before recovery');
    fixture.ownerPresent=false;
    assert.equal((await status()).ok,true,'read-only status remains visible without a verified current owner');
    assert.equal(held(),token);
    await assert.rejects(plan);
    assert.equal(held(),token,'a missing installed owner cannot release a claim for a writer');
    fixture.ownerPresent=true;
    assert.equal((await plan()).ok,true,'a Work plan call alone can recover proven-dead custody');
    assert.equal(held(),undefined);
    fixture.ownerPresent=false;
    assert.equal((await plan()).ok,true,'a missing Read executable alone must not block unleased Work');
    fixture.ownerPresent=true;
    await claim();
    assert.equal((await status()).ok,true,'live custody must not hide ordinary Work status');
    assert.equal(held(),token);
    const before=database.prepare('SELECT payload FROM task_history WHERE id=?').get(workId).payload;
    await assert.rejects(plan,error=>error?.code==='TASK_HISTORY_READ_IN_PROGRESS');
    assert.equal(database.prepare('SELECT payload FROM task_history WHERE id=?').get(workId).payload,before,
      'a live claim must deny a writer before accepting an in-memory or durable plan');
    fixture.identities.set(process.pid,null);
    assert.equal((await status()).ok,true); assert.equal(held(),token,'parent death alone is insufficient');
    fixture.identities.delete(childPid);
    assert.equal((await status()).ok,true); assert.equal(held(),token,'unreadable child identity is not death');
    gone();
    assert.equal((await status()).ok,true); assert.equal(held(),undefined,'status may retire exactly proven-dead custody');
    assert(fixture.borrowed>0);
    assert.equal(fixture.closed,fixture.borrowed,
      'every verified owner descriptor closes on observation, recovered, and refused paths');
  } finally {
    if(database && workId && token) releaseWorkReadLease(database,workId,token);
    database?.close();
    await flushAuditWrites(); await flushTaskHistoryPersistence(); await flushLocalAnalytics();
    await repositoryIntelligence.shutdown(); resetToolActivity();
    hooks.deregister();delete globalThis[fixtureKey];
    if(previousConfig===undefined) delete process.env.REL_AI_MCP_CONFIG;
    else process.env.REL_AI_MCP_CONFIG=previousConfig;
    fs.rmSync(directory,{recursive:true,force:true});
  }
  console.log('Work-only authorized requests recover dead Read custody without hiding status or bypassing live claims.');
}

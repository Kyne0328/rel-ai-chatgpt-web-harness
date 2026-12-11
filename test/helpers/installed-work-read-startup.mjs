import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import {
  initializeStateDatabase, maintainStateDatabase, openStateDatabase, stateDatabasePath
} from '../../src/stateDatabase.ts';
import { prepareInstalledWorkReadState } from '../../src/installedWorkReadStartup.ts';
import { verifyWorkWriterCompatibility } from '../../src/workReadHandoffStorage.ts';
import { taskHistoryReadAuthorityMatches, taskHistoryWriteFence, upsertTaskHistorySession }
  from '../../src/taskHistoryPersistence.ts';
import { getTaskHistoryDir, readSession } from '../../src/taskHistoryStorage.ts';

// Reused by the existing durability suite. Every database is a disposable
// profile; the test invokes production adoption rather than inserting readiness.
export function checkInstalledWorkReadStartup() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-work-startup-'));
  const key = 'task_history_read_settlement_v1';
  const payload = JSON.stringify({ version:3, id:'legacy', taskId:'legacy', sessionId:'legacy',
    status:'completed', workspace:'fixture', events:[] });
  const prepare = (db, context) => {
    assert.equal(db.prepare('PRAGMA query_only').get().query_only, 0);
    prepareInstalledWorkReadState(db, context);
  };
  const start = config => initializeStateDatabase(config, undefined, prepare);
  const read = (config, inspect) => {
    const db = openStateDatabase(config, { readonly:true });
    try { return inspect(db); } finally { db.close(); }
  };
  const seed = name => {
    const config = { stateDir:path.join(root,name) };
    initializeStateDatabase(config);
    const db = openStateDatabase(config);
    try {
      db.prepare('INSERT INTO task_history(id,updated_at_ms,payload) VALUES(?,?,?)').run('legacy',1,payload);
      assert.equal(verifyWorkWriterCompatibility(db), false);
      assert.equal(db.prepare('SELECT value FROM state_meta WHERE key=?').get(key), undefined);
    } finally { db.close(); }
    return config;
  };
  try {
    const fresh = { stateDir:path.join(root,'fresh') };
    let held;
    initializeStateDatabase(fresh, db => { held = db; }, prepare);
    try {
      assert.equal(held.prepare('PRAGMA query_only').get().query_only, 1);
      assert.equal(verifyWorkWriterCompatibility(held), true);
    } finally { held.close(); }

    const existing = seed('existing'), file = stateDatabasePath(existing);
    const beforePath = file + '.before-installed-read-v1.bak';
    start(existing);
    const backup = fs.readFileSync(beforePath);
    const original = new DatabaseSync(beforePath, { readOnly:true });
    try {
      assert.equal(verifyWorkWriterCompatibility(original), false);
      assert.equal(original.prepare('SELECT value FROM state_meta WHERE key=?').get(key), undefined);
      assert.equal(original.prepare("SELECT payload FROM task_history WHERE id='legacy'").get().payload, payload);
    } finally { original.close(); }
    start(existing);
    assert.deepEqual(fs.readFileSync(beforePath), backup, 'restart must preserve the pre-adoption snapshot');
    read(existing, db => {
      assert.equal(verifyWorkWriterCompatibility(db), true);
      assert.equal(db.prepare('SELECT value FROM state_meta WHERE key=?').get(key).value, '1');
      assert.equal(db.prepare("SELECT payload FROM task_history WHERE id='legacy'").get().payload, payload);
      assert.equal(db.prepare("SELECT value FROM state_meta WHERE key='task_history_read_authority_v1:legacy'").get(),
        undefined, 'adoption must not attest old Work');
    });

    // Use the real pre-cutover ordinary writer to create an attested Work,
    // then prove adoption revokes that derived receipt without altering data.
    const prior = seed('prior-receipt'), priorFile = stateDatabasePath(prior);
    const priorRecord = { version:3, id:'prior', taskId:'prior', sessionId:'prior',
      status:'running', workspace:'fixture', principalFingerprint:'AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE', events:[] };
    const write = (db, record) => {
      db.exec('BEGIN IMMEDIATE');
      try {
        const receipt = upsertTaskHistorySession(db, record, undefined, taskHistoryWriteFence(db, record.id));
        db.exec('COMMIT');
        return receipt;
      } catch (error) { db.exec('ROLLBACK'); throw error; }
    };
    const oldWriter = openStateDatabase(prior);
    let priorBytes;
    try {
      const receipt = write(oldWriter, priorRecord);
      priorBytes = oldWriter.prepare("SELECT payload FROM task_history WHERE id='prior'").get().payload;
      assert.equal(taskHistoryReadAuthorityMatches(oldWriter, 'prior', receipt.stamp, priorBytes), true);
    } finally { oldWriter.close(); }
    start(prior);
    assert.equal(readSession(getTaskHistoryDir(prior), 'prior').id, 'prior', 'old Work stays visible');
    const current = openStateDatabase(prior);
    try {
      assert.equal(current.prepare("SELECT payload FROM task_history WHERE id='prior'").get().payload, priorBytes);
      assert.equal(current.prepare("SELECT value FROM state_meta WHERE key='task_history_read_authority_v1:prior'").get().value,
        'invalidated');
      const ordinaryUpdate = write(current, { ...priorRecord, title:'A later ordinary status update' });
      const changed = current.prepare("SELECT payload FROM task_history WHERE id='prior'").get().payload;
      assert.equal(taskHistoryReadAuthorityMatches(current, 'prior', ordinaryUpdate.stamp, changed), false,
        'ordinary update cannot re-attest pre-cutover Work');
      const created = write(current, { ...priorRecord, id:'fresh-work', taskId:'fresh-work', sessionId:'fresh-work' });
      const freshBytes = current.prepare("SELECT payload FROM task_history WHERE id='fresh-work'").get().payload;
      assert.equal(taskHistoryReadAuthorityMatches(current, 'fresh-work', created.stamp, freshBytes), true);
    } finally { current.close(); }
    const priorBackup = new DatabaseSync(priorFile + '.before-installed-read-v1.bak', { readOnly:true });
    try {
      assert.equal(priorBackup.prepare("SELECT payload FROM task_history WHERE id='prior'").get().payload, priorBytes);
      assert.match(priorBackup.prepare("SELECT value FROM state_meta WHERE key='task_history_read_authority_v1:prior'").get().value,
        /^v1:/, 'the pre-cutover snapshot retains the original derived receipt');
    } finally { priorBackup.close(); }

    const busy = seed('pending-before-backup'), busyFile = stateDatabasePath(busy);
    const producer = openStateDatabase(busy);
    try {
      producer.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)')
        .run('task_history_read_pending_v1:legacy', 'fixture-pending-owner');
      assert.throws(() => start(busy), { code:'INSTALLED_WORK_READ_RECOVERY_REQUIRED' });
      assert.equal(fs.existsSync(busyFile + '.before-installed-read-v1.bak'), false,
        'known pending work must refuse before creating the persistent backup');
      assert.equal(producer.prepare('SELECT value FROM state_meta WHERE key=?').get(key), undefined);
      // Only the owning test producer completes its own pending mutation.
      // Startup must neither clear it nor require a backup-latch cleanup.
      producer.prepare('DELETE FROM state_meta WHERE key=?').run('task_history_read_pending_v1:legacy');
    } finally { producer.close(); }
    start(busy);
    read(busy, db => assert.equal(verifyWorkWriterCompatibility(db), true));

    const markerOnly = seed('marker-without-guard'), markerFile = stateDatabasePath(markerOnly);
    const markerWriter = openStateDatabase(markerOnly);
    try { markerWriter.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)').run(key, '1'); }
    finally { markerWriter.close(); }
    assert.throws(() => start(markerOnly), { code:'INSTALLED_WORK_READ_RECOVERY_REQUIRED' });
    assert.equal(fs.existsSync(markerFile + '.before-installed-read-v1.bak'), false,
      'a bare readiness value is not an adopted owner');

    const racing = seed('pending-after-backup'), racingFile = stateDatabasePath(racing);
    assert.throws(() => initializeStateDatabase(racing, undefined, (db, context) => {
      prepareInstalledWorkReadState(db, { ...context, preserveBeforeOwnerAdoption() {
        context.preserveBeforeOwnerAdoption();
        db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)')
          .run('task_history_read_pending_v1:legacy', 'fixture-later-owner');
      } });
    }), { code:'INSTALLED_WORK_READ_RECOVERY_REQUIRED' });
    assert.equal(fs.existsSync(racingFile + '.before-installed-read-v1.bak'), true);
    read(racing, db => {
      assert.equal(verifyWorkWriterCompatibility(db), false);
      assert.equal(db.prepare('SELECT value FROM state_meta WHERE key=?').get(key), undefined);
    });

    const blocked = seed('backup-failed'), blockedFile = stateDatabasePath(blocked);
    fs.mkdirSync(blockedFile + '.before-installed-read-v1.bak');
    assert.throws(() => start(blocked), { code:'INSTALLED_WORK_READ_RECOVERY_REQUIRED' });
    read(blocked, db => {
      assert.equal(verifyWorkWriterCompatibility(db), false);
      assert.equal(db.prepare('SELECT value FROM state_meta WHERE key=?').get(key), undefined);
      assert.equal(db.prepare("SELECT payload FROM task_history WHERE id='legacy'").get().payload, payload);
    });

    const oldRecovery = seed('old-backup'), oldFile = stateDatabasePath(oldRecovery);
    maintainStateDatabase(oldRecovery); // The ordinary recovery copy predates adoption.
    start(oldRecovery);
    const preserved = fs.readFileSync(oldFile + '.before-installed-read-v1.bak');
    fs.writeFileSync(oldFile, 'disposable corruption fixture');
    assert.throws(() => start(oldRecovery), { code:'INSTALLED_WORK_READ_RECOVERY_REQUIRED' });
    assert.throws(() => start(oldRecovery), { code:'INSTALLED_WORK_READ_RECOVERY_REQUIRED' },
      'a second startup cannot silently adopt the restored pre-cutover backup');
    read(oldRecovery, db => {
      assert.equal(verifyWorkWriterCompatibility(db), false);
      assert.equal(db.prepare('SELECT value FROM state_meta WHERE key=?').get(key), undefined);
      assert.equal(db.prepare("SELECT payload FROM task_history WHERE id='legacy'").get().payload, payload);
    });
    assert.deepEqual(fs.readFileSync(oldFile + '.before-installed-read-v1.bak'), preserved);

    maintainStateDatabase(existing); // A verified post-adoption backup may restart normally.
    fs.writeFileSync(file, 'disposable corruption fixture');
    assert.equal(start(existing).recovered, true);
    read(existing, db => assert.equal(verifyWorkWriterCompatibility(db), true));
    assert.deepEqual(fs.readFileSync(beforePath), backup);
    return { fresh:true, preservedHistory:true, restart:true, backupFailure:true,
      oldBackupRemainsUnadopted:true, repeatedRecoveryRefused:true, guardedRecovery:true,
      oldWorkVisibleWithoutReadAuthority:true, onlyNewWorkAttested:true, pendingPreflightRetry:true, markerOnlyRefused:true, racingPendingRefused:true };
  } finally {
    fs.rmSync(root, { recursive:true, force:true });
  }
}

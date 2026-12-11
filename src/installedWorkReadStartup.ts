import type { DatabaseSync } from 'node:sqlite';
import type { StateOwnerStartupContext } from './stateDatabase.ts';
import { installTaskHistoryReadFences, READ_PENDING_PREFIX } from './taskHistoryPersistence.ts';
import {
  adoptWorkWriterCompatibility, installWorkReadHandoffStorage, verifyWorkWriterCompatibility
} from './workReadHandoffStorage.ts';

const SETTLEMENT = 'task_history_read_settlement_v1';
const REFUSED = 'INSTALLED_WORK_READ_RECOVERY_REQUIRED';
function unavailable(): Error {
  return Object.assign(new Error('Installed Work Read state adoption could not be verified.'), { code: REFUSED });
}

function assertNoPendingWork(db: DatabaseSync): void {
  if (db.prepare('SELECT 1 FROM state_meta WHERE key GLOB ? LIMIT 1').get(READ_PENDING_PREFIX + '*')) {
    throw unavailable();
  }
  const claims = db.prepare('SELECT type FROM sqlite_schema WHERE name=?').get('work_read_handoff_leases_v1');
  if (claims && (claims.type !== 'table'
    || db.prepare('SELECT 1 FROM work_read_handoff_leases_v1 LIMIT 1').get())) throw unavailable();
}

/** Called once by the selected, descriptor-verified installed package before
 * producers or transports start. This establishes a writer protocol, never
 * authority for old Work: historical rows are not rewritten. Pre-adoption
 * derived authority is revoked, never re-attested. Pending work prevents
 * adoption. Normal restart only verifies the already-installed contract.
 */
export function prepareInstalledWorkReadState(db: DatabaseSync, context: StateOwnerStartupContext): void {
  const ready = () => db.prepare('SELECT value FROM state_meta WHERE key=?').get(SETTLEMENT)?.value;
  if (verifyWorkWriterCompatibility(db)) {
    if (ready() !== '1') throw unavailable();
    return;
  }
  // An old recovery backup or a marker with no complete protocol is not a
  // fresh installation. In particular, retries must never bless old state.
  if (context.recovered || ready() !== undefined) throw unavailable();
  // A currently busy producer must not leave a permanent recovery latch.
  // This is only a preflight; the same condition is checked under the lock.
  assertNoPendingWork(db);
  context.preserveBeforeOwnerAdoption();
  db.exec('BEGIN IMMEDIATE');
  try {
    if (verifyWorkWriterCompatibility(db)) {
      if (ready() !== '1') throw unavailable();
    } else {
      if (ready() !== undefined) throw unavailable();
      assertNoPendingWork(db);
      installTaskHistoryReadFences(db);
      installWorkReadHandoffStorage(db);
      adoptWorkWriterCompatibility(db);
      // A prior process may have a valid derived receipt but unpublished
      // in-memory changes. The writer guard fences its later SQL commits;
      // revoke only old derived authority rather than pretending to drain it.
      db.prepare("UPDATE state_meta SET value='invalidated' WHERE key GLOB ?")
        .run('task_history_read_authority_v1:*');
      db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)').run(SETTLEMENT, '1');
    }
    db.exec('COMMIT');
  } catch (error) {
    try { db.exec('ROLLBACK'); } catch {}
    throw error;
  }
}

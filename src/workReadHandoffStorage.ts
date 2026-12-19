import type { DatabaseSync } from 'node:sqlite';
import { inspectWorkWriterV2, isWorkWriterV2 } from './workWriterEpoch.ts';
import { serializeWorkReadProcessCustody, workReadProcessesGone, type WorkReadProcessCustody } from './workReadProcessCustody.ts';

// A request-scoped handoff, not a new Work writer or an authorization seal.
// The ordinary Work owner settles first; its installed parent holds this row
// until the canonical read-only child has closed. There is no clock-based
// expiry or unverified takeover. Recovery requires positive recorded process
// death; claims without recorded custody remain unavailable.
const LEASE_TABLE = 'work_read_handoff_leases_v1';
const UNAVAILABLE = 'TASK_HISTORY_HANDOFF_UNAVAILABLE';
const BUSY = 'TASK_HISTORY_READ_IN_PROGRESS';
const PENDING_PREFIX = 'task_history_read_pending_v1:';
const AUTHORITY_PREFIX = 'task_history_read_authority_v1:';
const WRITER_EPOCH_KEY = 'work_writer_compatibility_v1';
const WRITER_EPOCH_FUNCTION = 'relai_work_writer_epoch_v1';
const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const GLOBAL_KEYS = [
  'schema_version', 'extension_schema_version', 'task_history_clear_revision_v1',
  'task_history_read_settlement_v1', 'session_policies_legacy_migrated_v1'
] as const;
type SchemaEntry = Readonly<{ type: 'table' | 'trigger'; name: string; sql: string }>;

function guard(name: string, event: string, table: string, condition: string): SchemaEntry {
  return { type: 'trigger', name, sql: `CREATE TRIGGER ${name}
BEFORE ${event} ON ${table}
WHEN ${condition}
BEGIN
  SELECT RAISE(ABORT,'${BUSY}');
END` };
}

const schema: readonly SchemaEntry[] = [
  { type: 'table', name: LEASE_TABLE, sql: `CREATE TABLE ${LEASE_TABLE}(
  work_id TEXT PRIMARY KEY,
  token TEXT NOT NULL UNIQUE,
  custody TEXT
) STRICT` },
  ...([
    ['task_history', 'id'], ['task_history_summaries', 'id'],
    ['session_policies', 'task_id'], ['task_integrity_tasks', 'task_id'],
    ['task_history_events', 'task_id']
  ] as const).flatMap(([table, column]) => [
    guard(`work_read_handoff_${table}_insert_v1`, 'INSERT', table,
      `EXISTS (SELECT 1 FROM ${LEASE_TABLE} WHERE work_id=NEW.${column})`),
    guard(`work_read_handoff_${table}_update_v1`, 'UPDATE', table,
      `EXISTS (SELECT 1 FROM ${LEASE_TABLE} WHERE work_id IN (OLD.${column},NEW.${column}))`),
    guard(`work_read_handoff_${table}_delete_v1`, 'DELETE', table,
      `EXISTS (SELECT 1 FROM ${LEASE_TABLE} WHERE work_id=OLD.${column})`)
  ]),
  ...(['INSERT', 'UPDATE', 'DELETE'] as const).map(event => {
    const rows = event === 'INSERT' ? ['NEW'] : event === 'DELETE' ? ['OLD'] : ['OLD', 'NEW'];
    const keys = rows.map(row => `${row}.key`);
    const protectedKey = keys.map(key => `(${key} IN (${GLOBAL_KEYS.map(value => `'${value}'`).join(',')})
    OR ${key}='${PENDING_PREFIX}' || work_id OR ${key}='${AUTHORITY_PREFIX}' || work_id)`).join(' OR ');
    return guard(`work_read_handoff_state_meta_${event.toLowerCase()}_v1`, event, 'state_meta',
      `EXISTS (SELECT 1 FROM ${LEASE_TABLE} WHERE ${protectedKey})`);
  })
];

// This is a product-version compatibility fence, not a secret or a defense
// against an arbitrary same-user database editor. Earlier official openers
// do not register this function, so SQLite refuses their protected writes.
// Registration alone never adopts a profile or makes old Work authoritative.
const compatibilitySchema: readonly SchemaEntry[] = [
  'task_history', 'task_history_summaries', 'session_policies',
  'task_integrity_tasks', 'task_history_events', LEASE_TABLE, 'state_meta'
].flatMap(table => (['INSERT', 'UPDATE', 'DELETE'] as const).map(event => {
  const name = `work_writer_epoch_${table}_${event.toLowerCase()}_v1`;
  const rows = event === 'INSERT' ? ['NEW'] : event === 'DELETE' ? ['OLD'] : ['OLD', 'NEW'];
  const keys = [...GLOBAL_KEYS, WRITER_EPOCH_KEY].map(value => `'${value}'`).join(',');
  const relevant = table !== 'state_meta' ? '' : ` AND (${rows.map(row =>
    `${row}.key IN (${keys}) OR ${row}.key GLOB '${PENDING_PREFIX}*' OR ${row}.key GLOB '${AUTHORITY_PREFIX}*'`
  ).join(' OR ')})`;
  return { type: 'trigger', name, sql: `CREATE TRIGGER ${name}
BEFORE ${event} ON ${table}
WHEN ${WRITER_EPOCH_FUNCTION}() IS NOT 1${relevant}
BEGIN
  SELECT RAISE(ABORT,'${UNAVAILABLE}');
END` };
}));

function unavailable(): Error {
  return Object.assign(new Error(UNAVAILABLE), { code: UNAVAILABLE });
}

function assertWorkId(workId: string): void {
  if (typeof workId !== 'string' || workId.length < 1 || workId.length > 200
    || /[\u0000-\u001f\u007f]/.test(workId)) throw unavailable();
}

function assertInputs(workId: string, token: string): void {
  assertWorkId(workId);
  if (typeof token !== 'string' || !UUID_V4.test(token)) throw unavailable();
}

function immediate<T>(db: DatabaseSync, operation: () => T): T {
  if (db.isTransaction) throw unavailable();
  db.exec('BEGIN IMMEDIATE');
  try {
    const result = operation();
    db.exec('COMMIT');
    return result;
  } catch (error) {
    try { db.exec('ROLLBACK'); } catch {}
    throw error;
  }
}

function assertBaseSchema(db: DatabaseSync): void {
  const meta = db.prepare('SELECT value FROM state_meta WHERE key=?');
  if (meta.get('schema_version')?.value !== '2'
    || meta.get('extension_schema_version')?.value !== '6') throw unavailable();
}

function assertInstalled(db: DatabaseSync): void {
  assertBaseSchema(db);
  const lookup = db.prepare('SELECT type,sql FROM sqlite_schema WHERE name=?');
  for (const entry of schema) {
    const actual = lookup.get(entry.name);
    if (actual?.type !== entry.type || actual.sql !== entry.sql) throw unavailable();
  }
}

/** Only the current central state-database opener calls this. Read-only opens
 * stay read-only; this does not acquire a lease, install SQL, or adopt an epoch.
 */
export function registerWorkWriterConnection(db: DatabaseSync, writerCurrent?: () => boolean): void {
  // Adopted triggers recheck a retained producer before each durable Work mutation.
  db.function(WRITER_EPOCH_FUNCTION, { deterministic: !writerCurrent }, () => writerCurrent && !writerCurrent() ? 0 : 1);
}

/** Read-only inspection of the complete adopted contract, never just a marker.
 * A profile with no adoption returns false. Partial/unknown adoption fails.
 */
export function verifyWorkWriterCompatibility(db: DatabaseSync): boolean {
  const marker = db.prepare('SELECT value FROM state_meta WHERE key=?').get(WRITER_EPOCH_KEY)?.value;
  const lookup = db.prepare('SELECT type,sql FROM sqlite_schema WHERE name=?');
  const observed = compatibilitySchema.map(entry => lookup.get(entry.name));
  if (marker === undefined && observed.every(entry => entry === undefined)) return false;
  if (isWorkWriterV2(marker)) {
    assertInstalled(db);
    inspectWorkWriterV2(db, marker);
    return true;
  }
  if (marker !== '1') throw unavailable();
  assertInstalled(db);
  for (const [index, entry] of compatibilitySchema.entries()) {
    const actual = observed[index];
    if (actual?.type !== entry.type || actual.sql !== entry.sql) throw unavailable();
  }
  return true;
}

/** Part of the caller's explicit clean-cohort cutover transaction. No Work
 * row or historical receipt is changed. This is not called by ordinary open,
 * recovery, or lease acquisition; those paths may not adopt an old backup.
 */
export function adoptWorkWriterCompatibility(db: DatabaseSync): void {
  if (!db.isTransaction) throw unavailable();
  try {
    if (db.prepare(`SELECT ${WRITER_EPOCH_FUNCTION}() AS epoch`).get()?.epoch !== 1) throw unavailable();
  } catch { throw unavailable(); }
  assertInstalled(db);
  if (verifyWorkWriterCompatibility(db)) return;
  if (db.prepare(`SELECT 1 FROM ${LEASE_TABLE} LIMIT 1`).get()
    || db.prepare('SELECT 1 FROM state_meta WHERE key GLOB ? LIMIT 1').get(PENDING_PREFIX + '*')) throw unavailable();
  for (const entry of compatibilitySchema) db.exec(entry.sql);
  db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)').run(WRITER_EPOCH_KEY, '1');
  if (!verifyWorkWriterCompatibility(db)) throw unavailable();
}

/** Explicit owner setup only. Inside an existing BEGIN IMMEDIATE this does not
 * commit or roll back the caller's migration. Otherwise it owns a short setup
 * transaction. It does not publish settlement readiness or seal any Work.
 */
export function installWorkReadHandoffStorage(db: DatabaseSync): void {
  const install = () => {
    assertBaseSchema(db);
    const lookup = db.prepare('SELECT type,sql FROM sqlite_schema WHERE name=?');
    for (const entry of schema) {
      const actual = lookup.get(entry.name);
      if (!actual) db.exec(entry.sql);
      else if (actual.type !== entry.type || actual.sql !== entry.sql) throw unavailable();
    }
    assertInstalled(db);
  };
  if (db.isTransaction) install();
  else immediate(db, install);
}

/** The caller must finish the existing persistence barrier immediately before
 * this operation. The transaction serializes acquisition against ordinary
 * pending-token reservation; Rust still validates Work authority separately.
 */
export function acquireWorkReadLease(
  db: DatabaseSync, workId: string, token: string, custody: WorkReadProcessCustody | null
): boolean {
  assertInputs(workId, token);
  // Null is explicit retained-claim compatibility, never recoverable. An
  // omitted or caller-invented receipt is not admitted for a new owner.
  const serialized = custody === null ? null : serializeWorkReadProcessCustody(custody, token);
  return immediate(db, () => {
    assertInstalled(db);
    if (!verifyWorkWriterCompatibility(db)) throw unavailable();
    if (!db.prepare('SELECT 1 FROM task_history WHERE id=?').get(workId)
      || db.prepare('SELECT 1 FROM state_meta WHERE key=?').get(PENDING_PREFIX + workId)
      || db.prepare(`SELECT 1 FROM ${LEASE_TABLE} WHERE work_id=? OR token=?`).get(workId, token)) return false;
    db.prepare(`INSERT INTO ${LEASE_TABLE}(work_id,token,custody) VALUES(?,?,?)`).run(workId, token, serialized);
    return true;
  });
}

/** Release only after the matching child has closed, before resolving its
 * effect promise (the ordinary parent audit is another Work writer). An
 * unmatched or already-released token never changes the current claim.
 */
export function releaseWorkReadLease(db: DatabaseSync, workId: string, token: string): boolean {
  assertInputs(workId, token);
  return immediate(db, () => {
    assertInstalled(db);
    return db.prepare(`DELETE FROM ${LEASE_TABLE} WHERE work_id=? AND token=?`).run(workId, token).changes === 1;
  });
}

/** Opt-in crash recovery, not startup adoption or a timeout takeover. OS
 * observations run without a SQLite transaction. Proven death is monotonic;
 * the short transaction then compare-deletes only that exact durable receipt.
 * Work data, seals, pending mutations and the clear revision are untouched.
 */
export async function recoverAbandonedWorkReadLease(db: DatabaseSync, workId: string): Promise<boolean> {
  assertWorkId(workId);
  if (db.isTransaction) throw unavailable();
  assertInstalled(db);
  if (!verifyWorkWriterCompatibility(db)) throw unavailable();
  const row = db.prepare(`SELECT token,custody FROM ${LEASE_TABLE} WHERE work_id=?`).get(workId);
  if (typeof row?.token !== 'string' || typeof row.custody !== 'string') return false;
  const { token, custody } = row;
  assertInputs(workId, token);
  if (!await workReadProcessesGone(custody, token)) return false;
  return immediate(db, () => {
    assertInstalled(db);
    if (!verifyWorkWriterCompatibility(db)) throw unavailable();
    return db.prepare(`DELETE FROM ${LEASE_TABLE} WHERE work_id=? AND token=? AND custody=?`)
      .run(workId, token, custody).changes === 1;
  });
}

/** Optional early check inside the ordinary owner's existing write transaction,
 * before it accepts an in-memory change. The existing pending-token write must
 * stay in that same transaction; the SQL guards are the cross-process backstop.
 */
export function assertWorkMutationAllowed(db: DatabaseSync, workId: string): void {
  assertWorkId(workId);
  if (!db.isTransaction) throw unavailable();
  assertInstalled(db);
  if (db.prepare(`SELECT 1 FROM ${LEASE_TABLE} WHERE work_id=?`).get(workId)) {
    throw Object.assign(new Error(BUSY), { code: BUSY });
  }
}

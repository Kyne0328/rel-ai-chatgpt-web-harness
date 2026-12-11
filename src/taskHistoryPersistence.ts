import { createHash } from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';

type StoredSession = Record<string, unknown> & { id: string };

const CLEAR_REVISION_KEY = 'task_history_clear_revision_v1';
const READ_AUTHORITY_PREFIX = 'task_history_read_authority_v1:';
const READ_PENDING_PREFIX = 'task_history_read_pending_v1:';
const WRITE_CONFLICT = 'TASK_HISTORY_WRITE_CONFLICT';

type TaskHistoryWriteFence = Readonly<{ clearRevision: string; stamp: number | null }>;
type TaskHistoryWriteReceipt = { bytes: number; stamp: number; clearRevision: string };

function taskHistoryClearRevision(db: DatabaseSync): string {
  const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(CLEAR_REVISION_KEY);
  const value = row?.value ?? '0';
  if (typeof value !== 'string' || !/^(0|[1-9][0-9]{0,15})$/.test(value)
    || !Number.isSafeInteger(Number(value))) throw new Error('Task history write epoch is unavailable.');
  return value;
}

function taskHistoryWriteFence(db: DatabaseSync, id: string): TaskHistoryWriteFence {
  const row = db.prepare('SELECT updated_at_ms FROM task_history WHERE id=?').get(id);
  const stamp = row ? Number(row.updated_at_ms) : null;
  if (stamp !== null && (!Number.isSafeInteger(stamp) || stamp < 0)) {
    throw new Error('Task history write revision is unavailable.');
  }
  return { clearRevision: taskHistoryClearRevision(db), stamp };
}

function taskHistoryReadAuthorityMatches(db: DatabaseSync, id: string, stamp: number, payload: string): boolean {
  const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(READ_AUTHORITY_PREFIX + id);
  return row?.value === taskHistoryReadAuthorityValue(stamp, payload);
}

function taskHistoryReadAuthorityValue(stamp: number, payload: string): string {
  return `v1:${stamp}:${createHash('sha256').update(payload, 'utf8').digest('hex')}`;
}

function assertTaskHistoryWriteFence(actual: TaskHistoryWriteFence, expected: TaskHistoryWriteFence): void {
  if (actual.stamp === expected.stamp && actual.clearRevision === expected.clearRevision) return;
  throw Object.assign(new Error('Task history changed before a queued write could be committed.'), { code: WRITE_CONFLICT });
}

function installTaskHistoryReadFences(db: DatabaseSync): void {
  // Additive at schema 2/extensions 6. Older app processes do not know this
  // protocol. SQLite must invalidate receipts on their writes as well, not
  // just on writes that enter this JavaScript function.
  db.exec(`
INSERT INTO state_meta(key,value)
  SELECT '${CLEAR_REVISION_KEY}','0' WHERE NOT EXISTS (SELECT 1 FROM state_meta WHERE key='${CLEAR_REVISION_KEY}');
CREATE TRIGGER IF NOT EXISTS task_history_read_fence_insert AFTER INSERT ON task_history
BEGIN
  INSERT INTO state_meta(key,value) VALUES('${READ_AUTHORITY_PREFIX}' || NEW.id,'invalidated')
    ON CONFLICT(key) DO UPDATE SET value=excluded.value;
END;
CREATE TRIGGER IF NOT EXISTS task_history_read_fence_update AFTER UPDATE ON task_history
BEGIN
  DELETE FROM state_meta WHERE OLD.id <> NEW.id
    AND key IN ('${READ_AUTHORITY_PREFIX}' || OLD.id, '${READ_PENDING_PREFIX}' || OLD.id);
  INSERT INTO state_meta(key,value) VALUES('${READ_AUTHORITY_PREFIX}' || NEW.id,'invalidated')
    ON CONFLICT(key) DO UPDATE SET value=excluded.value;
END;
CREATE TRIGGER IF NOT EXISTS task_history_read_fence_delete AFTER DELETE ON task_history
BEGIN
  DELETE FROM state_meta WHERE key IN ('${READ_AUTHORITY_PREFIX}' || OLD.id, '${READ_PENDING_PREFIX}' || OLD.id);
  UPDATE state_meta SET value=CAST(CAST(value AS INTEGER)+1 AS TEXT) WHERE key='${CLEAR_REVISION_KEY}';
END;`);
}

function advanceTaskHistoryClearRevision(db: DatabaseSync): string {
  installTaskHistoryReadFences(db);
  const revision = String(BigInt(taskHistoryClearRevision(db)) + 1n);
  if (!Number.isSafeInteger(Number(revision))) throw new Error('Task history clear epoch is unavailable.');
  db.prepare('UPDATE state_meta SET value=? WHERE key=?').run(revision, CLEAR_REVISION_KEY);
  return revision;
}

/** Runs inside the caller's existing write transaction. Only a fenced
 * production snapshot (not legacy import or an unguarded fixture) can publish
 * an authority receipt; the main cutover's global settlement marker is separate.
 */
function upsertTaskHistorySession(
  db: DatabaseSync,
  session: StoredSession,
  updatedAtMs: unknown = Date.now(),
  expected?: TaskHistoryWriteFence
): TaskHistoryWriteReceipt {
  if (expected && !db.isTransaction) throw new Error('A fenced Work write requires its owner transaction.');
  if (expected) installTaskHistoryReadFences(db);
  const observed = taskHistoryWriteFence(db, session.id);
  if (expected) assertTaskHistoryWriteFence(observed, expected);
  const previousPayload = expected && observed.stamp !== null
    ? db.prepare('SELECT payload FROM task_history WHERE id=?').get(session.id)?.payload : undefined;
  const carryReadAuthority = expected && (observed.stamp === null || (
    typeof previousPayload === 'string'
    && taskHistoryReadAuthorityMatches(db, session.id, observed.stamp, previousPayload)
  ));
  const stamp = Math.max(Math.floor(Number(updatedAtMs) || Date.now()), (observed.stamp ?? 0) + 1);
  if (!Number.isSafeInteger(stamp)) throw new Error('Task history write revision is unavailable.');
  const payload = JSON.stringify(session);
  db.prepare(`INSERT INTO task_history(id,updated_at_ms,payload) VALUES(?,?,?)
    ON CONFLICT(id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,payload=excluded.payload`)
    .run(session.id, stamp, payload);
  // The ordinary writer still records legacy Work, but cannot turn an
  // unsealed stock row or a legacy writer's invalidation into authority.
  // Only a fenced creation or an exact prior seal can publish a new seal.
  if (carryReadAuthority) {
    db.prepare('UPDATE state_meta SET value=? WHERE key=?')
      .run(taskHistoryReadAuthorityValue(stamp, payload), READ_AUTHORITY_PREFIX + session.id);
  }
  return { bytes: Buffer.byteLength(payload), stamp, clearRevision: observed.clearRevision };
}

export {
  advanceTaskHistoryClearRevision, assertTaskHistoryWriteFence, installTaskHistoryReadFences,
  READ_PENDING_PREFIX, taskHistoryClearRevision,
  taskHistoryReadAuthorityMatches, taskHistoryWriteFence,
  upsertTaskHistorySession, WRITE_CONFLICT, type TaskHistoryWriteFence, type TaskHistoryWriteReceipt
};

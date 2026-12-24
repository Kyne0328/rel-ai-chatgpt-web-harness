import { assertWorkWriterMembership, selectedWorkWriter, workWriterWorkerTicket } from './workWriterEpoch.ts';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import { Worker } from 'node:worker_threads';

import type { TaskDto } from './contracts/tasks.ts';
import { getStateDir } from './statePaths.js';
import { setStateMeta, stateMetaValue, withStateDatabase } from './stateDatabase.ts';
import { TASK_HISTORY_EVENT_SEARCH_SCHEMA_SQL } from './taskHistoryProjectionSchema.ts';
import { deriveTaskProgressPatch, normalizeTaskProgress, sanitizeTaskRecord } from './taskObservability.js';
import { isTerminalTaskStatus } from './taskState.js';
import { canonicalizeActivityEvents } from './taskEventIdentity.js';
import {
  advanceTaskHistoryClearRevision, assertTaskHistoryWriteFence, installTaskHistoryReadFences,
  READ_PENDING_PREFIX, taskHistoryClearRevision, WRITE_CONFLICT,
  taskHistoryReadAuthorityMatches, taskHistoryWriteFence, upsertTaskHistorySession,
  type TaskHistoryWriteFence, type TaskHistoryWriteReceipt
} from './taskHistoryPersistence.ts';

const MAX_HISTORY_QUERY_SESSIONS = 500;
const MAX_HISTORY_PAGE_SIZE = 500;
const TASK_HISTORY_RETENTION_DAYS = 180;
const TASK_HISTORY_STORAGE_BUDGET_BYTES = 1024 * 1024 * 1024;
const TASK_HISTORY_VERSION = 3;
const HISTORY_FORMAT_MARKER = '.task-history-v3';
const LEGACY_MIGRATION_KEY = 'task_history_legacy_migrated_v1';
const migratedStateDirs = new Set<string>();
const reportedRejectedHistory = new Set<string>();
let writeWorker: Worker | null = null;
let writeRequestSequence = 0;
const pendingWriteRequests = new Map<number, {
  directory: string; finished: Promise<void>; finish: () => void;
  resolve: (receipt: TaskHistoryWriteReceipt | undefined) => void; reject: (error: Error) => void;
}>();
let storageMetrics = { writes: 0, bytes: 0, durationMs: 0 };

type TaskHistoryConfig = Record<string, unknown> & { stateDir?: string };
type StoredTaskSession = TaskDto & Record<string, any>;

interface TaskHistoryRow {
  id: string;
  payload: string;
  updated_at_ms?: number;
}

interface TaskHistoryEventRow {
  id: string;
  workspace?: string;
  task_id?: string;
  session_id?: string;
  event_timestamp?: string;
  task_updated_at_ms?: number;
  event_index?: number;
  payload: string;
}

interface SessionPageCursor {
  updatedAtMs: number;
  id: string;
}

interface SessionPageOptions {
  includeCursors?: boolean;
  limit?: number;
  cursor?: SessionPageCursor | null;
  workspace?: string;
  principalFingerprint?: string;
}

interface EventPageCursor {
  eventTimestamp: string;
  taskUpdatedAtMs: number;
  taskId: string;
  eventIndex: number;
}

interface EventPageOptions {
  includeCursors?: boolean;
  limit?: number;
  cursor?: EventPageCursor | null;
  taskId?: string;
  workspace?: string;
  principalFingerprint?: string;
}

interface TaskHistoryRetentionOptions {
  retentionDays?: number;
  storageBudgetBytes?: number;
  nowMs?: number;
  timeoutMs?: number;
}

interface SessionTextSearchOptions {
  limit?: number;
  workspace?: string;
  excludeWorkspace?: string;
}

function getTaskHistoryDir(config: TaskHistoryConfig = {}): string {
  return path.join(getStateDir(config), 'sessions');
}

function configForDirectory(directory: string): TaskHistoryConfig {
  return { stateDir: path.dirname(path.resolve(directory)) };
}

function ensureCurrentHistory(config: TaskHistoryConfig = {}): void {
  migrateLegacyTaskHistory(config);
}

function listSessions(directory: string, limit = MAX_HISTORY_QUERY_SESSIONS): StoredTaskSession[] {
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  return withStateDatabase(config, (db: DatabaseSync) => {
    const rows = db.prepare('SELECT id,updated_at_ms,payload FROM task_history ORDER BY updated_at_ms DESC,id ASC LIMIT ?')
      .all(Math.max(0, Math.floor(Number(limit) || 0))) as unknown as TaskHistoryRow[];
    return parseSessionRows(db, rows);
  }, { transaction: true }) as StoredTaskSession[];
}

function listSessionSummaries(directory: string, limit = MAX_HISTORY_QUERY_SESSIONS): StoredTaskSession[] {
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  const invalid: string[] = [];
  const sessions = withStateDatabase(config, (db: DatabaseSync) => {
    const rows = db.prepare(`
      SELECT id,updated_at_ms,payload,
        (SELECT COUNT(*) FROM task_history_events WHERE task_id=task_history_summaries.id) AS activity_count
      FROM task_history_summaries
      ORDER BY updated_at_ms DESC,id ASC
      LIMIT ?
    `).all(Math.max(0, Math.floor(Number(limit) || 0))) as unknown as TaskHistoryRow[];
    const counts = new Map(rows.map(row => [row.id, Number((row as TaskHistoryRow & { activity_count?: number }).activity_count || 0)]));
    return parseSessionRows(db, rows, true, invalid).map(session => ({ ...session, recordedEventCount: counts.get(session.id) || 0 }));
  }, { readonly: true }) as StoredTaskSession[];
  removeInvalidSessions(config, invalid);
  return sessions;
}

function findSessionsContaining(directory: string, values: unknown, options: SessionTextSearchOptions = {}): StoredTaskSession[] {
  const needles = [...new Set((Array.isArray(values) ? values : [])
    .map(value => String(value || '').replace(/\p{Cc}+/gu, ' ').trim().toLowerCase())
    .filter(value => value.length >= 4)
    .map(value => value.slice(0, 500)))]
    .slice(0, 12);
  if (!needles.length) return [];
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  return withStateDatabase(config, (db: DatabaseSync) => {
    ensureTaskHistoryEventSearchProjection(db);
    const needleFilters = needles.map(() => `(
      instr(lower(summary.payload), ?) > 0
      OR instr(lower(summary.id), ?) > 0
      OR EXISTS (
        SELECT 1 FROM task_history_event_search AS event
        WHERE event.task_id = summary.id
          AND (
            instr(event.search_text, ?) > 0
            OR instr(lower(event.event_key), ?) > 0
            OR instr(lower(event.session_id), ?) > 0
          )
      )
    )`);
    const filters = [`(${needleFilters.join(' OR ')})`];
    const parameters: Array<string | number> = [];
    for (const needle of needles) parameters.push(needle, needle, needle, needle, needle);
    const workspace = String(options.workspace || '').trim();
    const excludeWorkspace = String(options.excludeWorkspace || '').trim();
    if (workspace) {
      filters.push('summary.workspace = ?');
      parameters.push(workspace);
    } else if (excludeWorkspace) {
      filters.push('summary.workspace <> ?');
      parameters.push(excludeWorkspace);
    }
    const limit = Math.min(MAX_HISTORY_QUERY_SESSIONS, Math.max(1, Math.floor(Number(options.limit) || 40)));
    parameters.push(limit);
    const rows = db.prepare(`
      WITH candidates AS (
        SELECT summary.id, summary.updated_at_ms
        FROM task_history_summaries AS summary
        WHERE ${filters.join(' AND ')}
        ORDER BY summary.updated_at_ms DESC, summary.id ASC
        LIMIT ?
      )
      SELECT history.id, history.updated_at_ms, history.payload
      FROM candidates
      JOIN task_history AS history ON history.id = candidates.id
      ORDER BY candidates.updated_at_ms DESC, candidates.id ASC
    `).all(...parameters) as unknown as TaskHistoryRow[];
    return parseSessionRows(db, rows);
  }, { transaction: true }) as StoredTaskSession[];
}

function findConversationSessions(directory: string, workspace: string, conversationId: string, limit = 24): StoredTaskSession[] {
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  return withStateDatabase(config, (db: DatabaseSync) => {
    const rows = db.prepare(`SELECT id,updated_at_ms,payload FROM task_history_summaries
      WHERE workspace=? AND conversation_id=? ORDER BY updated_at_ms DESC,id ASC LIMIT ?`)
      .all(workspace, conversationId, Math.min(MAX_HISTORY_QUERY_SESSIONS, Math.max(1, Math.floor(limit)))) as unknown as TaskHistoryRow[];
    return parseSessionRows(db, rows, true);
  }, { readonly: true }) as StoredTaskSession[];
}

function listSessionSummaryPage(directory: string, options: SessionPageOptions = {}): { items: StoredTaskSession[]; cursor: SessionPageCursor | null; hasMore: boolean } {
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  return withStateDatabase(config, (db: DatabaseSync) => {
    const pageSize = Math.min(MAX_HISTORY_PAGE_SIZE, Math.max(1, Math.floor(Number(options.limit) || 100)));
    const filters: string[] = [];
    const parameters: Array<string | number> = [];
    const workspace = String(options.workspace || '').trim();
    if (workspace) {
      filters.push('workspace = ?');
      parameters.push(workspace);
    }
    if (options.principalFingerprint !== undefined) {
      filters.push("COALESCE(json_extract(payload, '$.principalFingerprint'), '') = ?");
      parameters.push(String(options.principalFingerprint));
    }
    const cursorUpdatedAtMs = Math.max(0, Math.floor(Number(options.cursor?.updatedAtMs || 0)));
    const cursorId = String(options.cursor?.id || '').trim();
    if (cursorUpdatedAtMs && cursorId) {
      filters.push('(updated_at_ms < ? OR (updated_at_ms = ? AND id > ?))');
      parameters.push(cursorUpdatedAtMs, cursorUpdatedAtMs, cursorId);
    }
    parameters.push(pageSize + 1);
    const rows = db.prepare(`
      SELECT id,updated_at_ms,payload,
        (SELECT COUNT(*) FROM task_history_events WHERE task_id=task_history_summaries.id) AS activity_count
      FROM task_history_summaries
      ${filters.length ? `WHERE ${filters.join(' AND ')}` : ''}
      ORDER BY updated_at_ms DESC,id ASC
      LIMIT ?
    `).all(...parameters) as unknown as TaskHistoryRow[];
    const hasMore = rows.length > pageSize;
    const pageRows = rows.slice(0, pageSize);
    const counts = new Map(pageRows.map(row => [row.id, Number((row as TaskHistoryRow & { activity_count?: number }).activity_count || 0)]));
    const items = parseSessionRows(db, pageRows, true).map(session => ({
      ...session, events: [], recordedEventCount: counts.get(session.id) || 0,
      ...(options.includeCursors ? { _pageCursor: { updatedAtMs: Number(session.historyUpdatedAtMs || 0), id: String(session.id || '') } } : {})
    }));
    const last = pageRows.at(-1);
    return {
      items,
      cursor: last ? { updatedAtMs: Number(last.updated_at_ms || 0), id: String(last.id || '') } : null,
      hasMore
    };
  }, { readonly: true }) as { items: StoredTaskSession[]; cursor: SessionPageCursor | null; hasMore: boolean };
}

function listRecentSessionEvents(directory: string, limit = MAX_HISTORY_QUERY_SESSIONS): Record<string, any>[] {
  return listRecentSessionEventPage(directory, { limit }).items;
}

function listRecentSessionEventPage(directory: string, options: EventPageOptions = {}): { items: Record<string, any>[]; cursor: EventPageCursor | null; hasMore: boolean; totalCount?: number } {
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  return withStateDatabase(config, (db: DatabaseSync) => {
    const pageSize = Math.min(MAX_HISTORY_PAGE_SIZE, Math.max(1, Math.floor(Number(options.limit) || 100)));
    const filters: string[] = [];
    const parameters: Array<string | number> = [];
    const taskIdFilter = String(options.taskId || '').trim();
    if (taskIdFilter) {
      filters.push('task_id = ?');
      parameters.push(taskIdFilter);
    }
    if (options.workspace !== undefined || options.principalFingerprint !== undefined) {
      const scope = ['scope.id = task_history_events.task_id'];
      if (options.workspace !== undefined) {
        scope.push('scope.workspace = ?');
        parameters.push(String(options.workspace));
      }
      if (options.principalFingerprint !== undefined) {
        scope.push("COALESCE(json_extract(scope.payload, '$.principalFingerprint'), '') = ?");
        parameters.push(String(options.principalFingerprint));
      }
      filters.push(`EXISTS (SELECT 1 FROM task_history_summaries AS scope WHERE ${scope.join(' AND ')})`);
    }
    const cursor = options.cursor;
    const eventTimestamp = cursor?.eventTimestamp;
    const taskUpdatedAtMs = Math.max(0, Math.floor(Number(cursor?.taskUpdatedAtMs || 0)));
    const taskId = String(cursor?.taskId || '').trim();
    const eventIndex = Math.floor(Number(cursor?.eventIndex ?? -1));
    // Untimed imported events have the empty SQLite sort key, not a missing cursor.
    if (typeof eventTimestamp === 'string' && taskUpdatedAtMs && taskId && eventIndex >= 0) {
      filters.push(`(
        event_timestamp < ?
        OR (event_timestamp = ? AND task_updated_at_ms < ?)
        OR (event_timestamp = ? AND task_updated_at_ms = ? AND task_id > ?)
        OR (event_timestamp = ? AND task_updated_at_ms = ? AND task_id = ? AND event_index < ?)
      )`);
      parameters.push(
        eventTimestamp,
        eventTimestamp, taskUpdatedAtMs,
        eventTimestamp, taskUpdatedAtMs, taskId,
        eventTimestamp, taskUpdatedAtMs, taskId, eventIndex
      );
    }
    parameters.push(pageSize + 1);
    const rows = db.prepare(`
      SELECT
        task_id AS id,
        workspace,
        session_id,
        event_timestamp,
        task_updated_at_ms,
        event_index,
        payload
      FROM task_history_events
      ${filters.length ? `WHERE ${filters.join(' AND ')}` : ''}
      ORDER BY
        event_timestamp DESC,
        task_updated_at_ms DESC,
        task_id ASC,
        event_index DESC
      LIMIT ?
    `).all(...parameters) as unknown as TaskHistoryEventRow[];
    const hasMore = rows.length > pageSize;
    const totalCount = taskIdFilter ? Number((db.prepare('SELECT COUNT(*) AS total FROM task_history_events WHERE task_id=?').get(taskIdFilter) as { total: number }).total) : undefined;
    const pageRows = rows.slice(0, pageSize);
    const items = pageRows.flatMap(row => {
      try {
        const event = JSON.parse(String(row.payload || '')) as Record<string, any>;
        if (!event || typeof event !== 'object' || Array.isArray(event)) return [];
        return [{
          ...event,
          workspace: event.workspace || row.workspace || '',
          taskId: event.taskId || row.task_id || row.id,
          sessionId: event.sessionId || row.session_id || row.id,
          ...(options.includeCursors ? { _pageCursor: {
            eventTimestamp: String(row.event_timestamp || ''), taskUpdatedAtMs: Number(row.task_updated_at_ms || 0),
            taskId: String(row.task_id || row.id || ''), eventIndex: Number(row.event_index || 0)
          } } : {})
        }];
      } catch {
        return [];
      }
    });
    const last = pageRows.at(-1);
    return {
      items,
      cursor: last ? {
        eventTimestamp: String(last.event_timestamp || ''),
        taskUpdatedAtMs: Number(last.task_updated_at_ms || 0),
        taskId: String(last.task_id || last.id || ''),
        eventIndex: Number(last.event_index || 0)
      } : null,
      hasMore,
      ...(totalCount !== undefined ? { totalCount } : {})
    };
  }, { readonly: true }) as { items: Record<string, any>[]; cursor: EventPageCursor | null; hasMore: boolean; totalCount?: number };
}

function parseSessionRows(db: DatabaseSync, rows: TaskHistoryRow[], readonly = false, invalidRows?: string[]): StoredTaskSession[] {
  const sessions: StoredTaskSession[] = [];
  const invalid: string[] = [];
  for (const row of rows) {
    const session = parseStoredSession(row.payload);
    if (session && session.id === row.id) sessions.push({ ...session, historyUpdatedAtMs: Number(row.updated_at_ms || 0) });
    else invalid.push(String(row.id));
  }
  // A read must never erase an unsupported or malformed canonical payload.
  if (invalid.length && !readonly) reportRejectedHistory(invalid);
  if (readonly) invalidRows?.push(...invalid);
  return sessions;
}

function reportRejectedHistory(ids: string[]): void {
  for (const id of ids) {
    if (reportedRejectedHistory.has(id)) continue;
    reportedRejectedHistory.add(id);
    console.error('[rel-ai-mcp] Retained unreadable task history for recovery:', id);
  }
}

function removeInvalidSessions(_config: TaskHistoryConfig, ids: string[]): void {
  // Keep the original row in place. Explicit user-requested deletion is handled
  // separately; automatic reads and retention cannot decide it is disposable.
  reportRejectedHistory(ids);
}

function readSession(directory: string, id: unknown, options: { strict?: boolean } = {}): StoredTaskSession | null {
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  let invalid = false;
  const session = withStateDatabase(config, (db: DatabaseSync) => {
    const row = db.prepare('SELECT payload FROM task_history WHERE id=?').get(String(id || '')) as Pick<TaskHistoryRow, 'payload'> | undefined;
    if (!row) return null;
    const session = parseStoredSession(row.payload);
    if (session && session.id === String(id || '')) return session;
    invalid = true;
    return null;
  }, { readonly: true }) as StoredTaskSession | null;
  if (invalid) {
    removeInvalidSessions(config, [String(id || '')]);
    if (options.strict === true) throw new Error('Durable task history record is invalid.');
  }
  return session;
}

// A mutation must capture both values in one SQLite snapshot. Discovering a
// revision later, after another process committed, would bless stale data.
function readSessionForWrite(directory: string, id: string, localClearInFlight = false): { session: StoredTaskSession | null; fence: TaskHistoryWriteFence } {
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  const revision = withStateDatabase(config, db => {
    assertWorkWriterMembership(db, selectedWorkWriter(getStateDir(config)));
    const fence = taskHistoryWriteFence(db, id);
    if (fence.stamp === null) return { session: null, fence };
    const row = db.prepare('SELECT payload FROM task_history WHERE id=?').get(id);
    const session = parseStoredSession(row?.payload);
    if (!session || session.id !== id) throw new Error('Durable task history record is invalid.');
    return { session, fence };
  }, {
    // A detached worker can briefly hold the WAL recovery/close lock.
    // Only its local clear's pre-write snapshot may wait; never replay a write.
    readonly: true, transaction: true, timeoutMs: localClearInFlight ? 25 : 0
  });
  if (!revision) throw new Error('Task history write state is unavailable.');
  return revision;
}

function observeTaskHistoryClearRevision(config: TaskHistoryConfig): string {
  return withStateDatabase(config, taskHistoryClearRevision, { readonly: true, missingValue: '0' });
}

function readCommittedTaskHistoryAuthority(
  config: TaskHistoryConfig, id: string, clearRevision: string
): StoredTaskSession | null {
  return withStateDatabase(config, db => {
    if (taskHistoryClearRevision(db) !== clearRevision || pendingReadAuthorityTokens(db, id).length) return null;
    return readFencedTaskHistoryAuthority(db, id);
  }, { readonly: true, transaction: true, missingValue: null });
}

function readSettledTaskHistoryRow(db: DatabaseSync, id: string): {
  session: StoredTaskSession; stamp: number; payload: string;
} | null {
  const row = db.prepare(`SELECT h.payload, h.updated_at_ms, s.updated_at_ms AS summary_stamp
    FROM task_history h JOIN task_history_summaries s ON s.id=h.id WHERE h.id=?`).get(id);
  const stamp = Number(row?.updated_at_ms);
  if (!row || typeof row.payload !== 'string' || Number(row.summary_stamp) !== stamp
    || !Number.isSafeInteger(stamp) || stamp < 0) return null;
  const session = parseStoredSession(row.payload);
  return session?.id === id ? { session, stamp, payload: row.payload } : null;
}

function readFencedTaskHistoryAuthority(db: DatabaseSync, id: string): StoredTaskSession | null {
  const row = readSettledTaskHistoryRow(db, id);
  return row && taskHistoryReadAuthorityMatches(db, id, row.stamp, row.payload) ? row.session : null;
}

type WorkReadChange = Readonly<{
  id: string; token: string; fence: TaskHistoryWriteFence; previousScope: string;
  requiresReadAuthority: boolean; previousPayloadSha256: string | null;
}>;

function pendingReadAuthorityTokens(db: DatabaseSync, id: string): string[] {
  const value = stateMetaValue(db, READ_PENDING_PREFIX + id, null);
  if (value === null) return [];
  if (typeof value !== 'string' || value.length > 3000) throw new Error('Work scope change state is unavailable.');
  const tokens = JSON.parse(value);
  if (!Array.isArray(tokens) || tokens.length === 0 || tokens.length > 64
    || tokens.some(token => typeof token !== 'string' || !/^v1:[0-9a-f-]{36}$/.test(token))) {
    throw new Error('Work scope change state is unavailable.');
  }
  return tokens;
}

function readAuthorityScope(snapshot: StoredTaskSession | null): string {
  return snapshot ? JSON.stringify([
    snapshot.principalFingerprint, snapshot.workspace || '', snapshot.status, snapshot.plan?.revision,
    snapshot.plan?.steps?.length, snapshot.completionKnown, snapshot.cancellationRequestedAt,
    snapshot.endedAt, snapshot.completedAt, snapshot.cancelledAt
  ]) : '';
}

function reserveTaskHistoryReadChange(config: TaskHistoryConfig, id: string, clearRevision: string,
  expected: { principalFingerprint: string; workspace: string } | null): WorkReadChange {
  migrateLegacyTaskHistory(config);
  const token = `v1:${randomUUID()}`;
  const reserved = withStateDatabase(config, db => {
    installTaskHistoryReadFences(db);
    const fence = taskHistoryWriteFence(db, id);
    const row = db.prepare('SELECT payload FROM task_history WHERE id=?').get(id);
    const session = row ? parseStoredSession(row.payload) : null;
    if (fence.clearRevision !== clearRevision || (row && !session)
      || (expected ? !session || session.id !== id || session.principalFingerprint !== expected.principalFingerprint
        || (session.workspace || '') !== expected.workspace : session !== null)) {
      throw new Error('Work history changed before the scope transition was admitted.');
    }
    const tokens = pendingReadAuthorityTokens(db, id);
    if (tokens.length >= 64) throw new Error('Work scope change queue is full.');
    setStateMeta(db, READ_PENDING_PREFIX + id, JSON.stringify([...tokens, token]));
    const payload = typeof row?.payload === 'string' ? row.payload : null;
    return Object.freeze({ id, token, fence, previousScope: readAuthorityScope(session),
      // A new Begin or already-attested Work must settle with its own seal.
      // A pre-existing unsealed Work remains usable by its legacy owner.
      requiresReadAuthority: fence.stamp === null || (payload !== null
        && taskHistoryReadAuthorityMatches(db, id, fence.stamp, payload)),
      previousPayloadSha256: payload === null ? null : createHash('sha256').update(payload, 'utf8').digest('hex')
    });
  }, { transaction: true });
  if (!reserved) throw new Error('Work scope change could not be reserved.');
  return reserved;
}

function settleTaskHistoryReadChange(config: TaskHistoryConfig, change: WorkReadChange,
  matches: ((session: StoredTaskSession) => boolean) | 'unchanged'): void {
  withStateDatabase(config, db => {
    const tokens = pendingReadAuthorityTokens(db, change.id);
    if (taskHistoryClearRevision(db) !== change.fence.clearRevision || !tokens.includes(change.token)) {
      throw new Error('The Work scope change no longer owns its history fence.');
    }
    if (matches === 'unchanged') {
      const row = db.prepare('SELECT payload FROM task_history WHERE id=?').get(change.id);
      if ((row && change.previousScope === '') || (!row && change.previousScope !== '')
        || readAuthorityScope(row ? parseStoredSession(row.payload) : null) !== change.previousScope) {
        throw new Error('The rejected operation could not prove unchanged Work scope.');
      }
    } else {
      const committed = readSettledTaskHistoryRow(db, change.id);
      const before = change.fence.stamp;
      // This acknowledges only the existing Work writer's ordinary result.
      // It never supplies authority to the canonical Read/CAS routes, which
      // independently require the exact seal and an unrevoked epoch.
      if (!committed || (before !== null && (committed.stamp < before
        || (committed.stamp === before && createHash('sha256').update(committed.payload, 'utf8').digest('hex') !== change.previousPayloadSha256)))
        || (change.requiresReadAuthority && !taskHistoryReadAuthorityMatches(db, change.id, committed.stamp, committed.payload))
        || !matches(committed.session)) throw new Error('The accepted Work scope was not committed.');
    }
    const remaining = tokens.filter(token => token !== change.token);
    if (remaining.length) setStateMeta(db, READ_PENDING_PREFIX + change.id, JSON.stringify(remaining));
    else db.prepare('DELETE FROM state_meta WHERE key=?').run(READ_PENDING_PREFIX + change.id);
  }, { transaction: true });
}

type InstalledReadWorkScopeIntent = Readonly<{
  workId: string;
  principalFingerprint: string;
  clearRevision: number;
  updatedAtMs: number;
  payloadSha256: string;
  previousWorkspace: string | null;
  targetAlias: string;
  taskProgress?: Readonly<{ id: string; status: string; detail?: string }>;
}>;
type InstalledReadWorkScopeAck = Readonly<{
  clearRevision: number;
  updatedAtMs: number;
  payloadSha256: string;
  planRevision: number;
}>;

function installedReadScopeConflict(): Error {
  return Object.assign(new Error('The admitted Work scope changed before settlement.'), {
    code: WRITE_CONFLICT, retryable: false
  });
}

// Work owns this effect, not the Read implementation. The caller supplies
// only an intent from the pinned canonical Rust action, after draining the
// actual per-Work writer. Neither this code nor the receipt selects a file.
function commitInstalledReadWorkScopeTransaction(
  config: TaskHistoryConfig, intent: InstalledReadWorkScopeIntent,
  prepareWorkOwnerCommit: (db: DatabaseSync, previous: StoredTaskSession, next: StoredTaskSession) => void
): InstalledReadWorkScopeAck {
  const { workId, principalFingerprint, clearRevision, updatedAtMs, payloadSha256,
    previousWorkspace, targetAlias, taskProgress } = intent;
  if (typeof workId !== 'string' || !workId || workId.length > 200 || [...workId].some(ch => ch < ' ' || ch === String.fromCharCode(127))
    || !/^[A-Za-z0-9_-]{43}$/u.test(principalFingerprint)
    || !Number.isSafeInteger(clearRevision) || clearRevision < 0
    || !Number.isSafeInteger(updatedAtMs) || updatedAtMs < 0
    || !/^[0-9a-f]{64}$/u.test(payloadSha256) || typeof targetAlias !== 'string' || targetAlias === '@filesystem'
    // Empty target is the native direct route's plan-only effect: confirm
    // the original Work really was unbound and never admit a fake project.
    || (!targetAlias && (previousWorkspace !== null || !taskProgress))
    || (previousWorkspace !== null && (previousWorkspace !== targetAlias || !taskProgress))) {
    throw installedReadScopeConflict();
  }
  if (taskProgress && (Object.keys(taskProgress).some(key => !['id', 'status', 'detail'].includes(key))
    || typeof taskProgress.id !== 'string' || !taskProgress.id.trim() || [...taskProgress.id].length > 80
    || !['pending', 'in_progress', 'completed', 'blocked', 'skipped'].includes(taskProgress.status)
    || (taskProgress.detail !== undefined && (typeof taskProgress.detail !== 'string'
      || [...taskProgress.detail].length > 500)))) {
    throw installedReadScopeConflict();
  }

  return withStateDatabase(config, db => {
    const observed = taskHistoryWriteFence(db, workId);
    const expected = { clearRevision: String(clearRevision), stamp: updatedAtMs };
    assertTaskHistoryWriteFence(observed, expected);
    const raw = db.prepare('SELECT payload FROM task_history WHERE id=?').get(workId)?.payload;
    const previous = readFencedTaskHistoryAuthority(db, workId);
    if (stateMetaValue(db, 'task_history_read_settlement_v1', '') !== '1'
      || pendingReadAuthorityTokens(db, workId).length || typeof raw !== 'string'
      || createHash('sha256').update(raw, 'utf8').digest('hex') !== payloadSha256
      || !previous || previous.principalFingerprint !== principalFingerprint
      || (previous.workspace || null) !== previousWorkspace || isTerminalTaskStatus(previous.status)
      || previous.cancellationRequestedAt || previous.endedAt || previous.completedAt || previous.cancelledAt) {
      throw installedReadScopeConflict();
    }

    const plan = taskProgress ? deriveTaskProgressPatch(previous.plan, taskProgress)?.plan : previous.plan;
    if (taskProgress && !plan) throw installedReadScopeConflict();
    const canonical = normalizeStoredSession({ ...previous, workspace: targetAlias, ...(plan ? { plan } : {}) },
      { forWrite: true });
    if (!canonical || canonical.principalFingerprint !== principalFingerprint || canonical.workspace !== targetAlias) {
      throw installedReadScopeConflict();
    }
    prepareWorkOwnerCommit(db, previous, canonical);

    // A no-op on an already bound project retains its exact existing row
    // version; it must not rewrite audit/counters merely to acknowledge.
    const receipt = (previousWorkspace ?? '') === targetAlias && JSON.stringify(previous.plan) === JSON.stringify(canonical.plan)
      ? { stamp:updatedAtMs, clearRevision:String(clearRevision) }
      : upsertTaskHistorySession(db, canonical, undefined, expected);
    const committed = readFencedTaskHistoryAuthority(db, workId);
    const persisted = db.prepare('SELECT payload FROM task_history WHERE id=?').get(workId)?.payload;
    if (!committed || committed.workspace !== targetAlias || typeof persisted !== 'string'
      || JSON.stringify(committed.plan) !== JSON.stringify(canonical.plan)) throw installedReadScopeConflict();
    const ack = Object.freeze({ clearRevision:Number(receipt.clearRevision), updatedAtMs:receipt.stamp,
      payloadSha256:createHash('sha256').update(persisted, 'utf8').digest('hex'),
      planRevision:Number(committed.plan?.revision || 0) });
    return ack;
  }, { transaction:true, timeoutMs:250 });
}

function removeSession(directory: string, id: unknown, fence?: TaskHistoryWriteFence): void {
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  withStateDatabase(config, (db: DatabaseSync) => {
    const taskId = String(id || '');
    if (fence) assertTaskHistoryWriteFence(taskHistoryWriteFence(db, taskId), fence);
    db.prepare('DELETE FROM task_history WHERE id=?').run(taskId);
  }, { transaction: true });
}

function ensureTaskHistoryEventSearchProjection(db: DatabaseSync): void {
  const exists = db.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='task_history_event_search'").get();
  if (!exists) db.exec(TASK_HISTORY_EVENT_SEARCH_SCHEMA_SQL);
}

function removeWorkspaceSessions(config: TaskHistoryConfig = {}, workspaceValue: unknown): string[] {
  const workspace = String(workspaceValue || '').trim();
  if (!workspace) return [];
  migrateLegacyTaskHistory(config);
  return withStateDatabase(config, (db: DatabaseSync) => {
    advanceTaskHistoryClearRevision(db);
    const rows = db.prepare('SELECT id FROM task_history_summaries WHERE workspace=?').all(workspace) as unknown as Array<{ id: string }>;
    const removed: string[] = [];
    const remove = db.prepare('DELETE FROM task_history WHERE id=?');
    for (const row of rows) {
      remove.run(String(row.id));
      removed.push(String(row.id));
    }
    return removed;
  }, { transaction: true }) as string[];
}

function normalizeStoredSession(session: unknown, { forWrite = false }: { forWrite?: boolean } = {}): StoredTaskSession | null {
  if (!session || typeof session !== 'object' || Array.isArray(session)) return null;
  const input = session as Record<string, any>;
  const id = String(input.id || '').trim();
  if (!id) return null;
  if (!forWrite) {
    if (Number(input.version || 0) !== TASK_HISTORY_VERSION) return null;
    if (String(input.taskId || '') !== id || String(input.sessionId || '') !== id) return null;
  }
  const current = forWrite
    ? { ...input, id, taskId: id, sessionId: id, version: TASK_HISTORY_VERSION }
    : input;
  const sanitized = sanitizeTaskRecord(current) as StoredTaskSession | null;
  if (!sanitized) return null;
  const resultSummary = sanitized.resultSummary
    || (sanitized.status === 'completed' ? sanitized.summary || '' : '');
  return {
    ...sanitized,
    events: canonicalizeActivityEvents(Array.isArray(sanitized.events) ? sanitized.events : [], { source: `task-history:${sanitized.workspace || ''}:${id}` }),
    ...(resultSummary ? { resultSummary } : {}),
    progress: normalizeTaskProgress(sanitized.progress, sanitized.status)
  } as StoredTaskSession;
}

function writeSession(directory: string, session: StoredTaskSession | Record<string, any>, fence?: TaskHistoryWriteFence): TaskHistoryWriteReceipt | undefined {
  if (!session?.id) return;
  const sanitized = normalizeStoredSession(session, { forWrite: true });
  if (!sanitized) throw new Error('Task history writes require a current session record.');
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  const started = Date.now();
  const result = withStateDatabase(config, (db: DatabaseSync) => upsertTaskHistorySession(db, sanitized, undefined, fence), { transaction: true });
  recordStorageWrite(Number(result?.bytes || 0), Date.now() - started);
  return result;
}

async function writeSessionAsync(
  directory: string,
  session: StoredTaskSession | Record<string, any>,
  fence?: TaskHistoryWriteFence
): Promise<TaskHistoryWriteReceipt | undefined> {
  if (!session?.id) return;
  const sanitized = normalizeStoredSession(session, { forWrite: true });
  if (!sanitized) throw new Error('Task history writes require a current session record.');
  const config = configForDirectory(directory);
  migrateLegacyTaskHistory(config);
  return enqueueWorkerRequest(config, { action: 'write', session: sanitized, fence });
}

function pruneSessions(directory: string, options: TaskHistoryRetentionOptions = {}): void {
  const config = configForDirectory(directory);
  // The enrolled worker already uses this finite wait for the real prune.
  // Apply it to the preceding BEGIN IMMEDIATE as well, before any migration
  // work. Never retry a possibly executed history effect.
  migrateLegacyTaskHistory(config, selectedWorkWriter(getStateDir(config)) ? options.timeoutMs : undefined);
  const retentionDays = Math.max(1, Math.floor(Number(options.retentionDays || TASK_HISTORY_RETENTION_DAYS)));
  const storageBudgetBytes = Math.max(0, Math.floor(Number(options.storageBudgetBytes ?? TASK_HISTORY_STORAGE_BUDGET_BYTES)));
  const nowMs = Math.max(0, Math.floor(Number(options.nowMs || Date.now())));
  const cutoffMs = nowMs - retentionDays * 24 * 60 * 60 * 1000;
  withStateDatabase(config, (db: DatabaseSync) => {
    const prunedIds: string[] = [];
    const removeHistory = db.prepare('DELETE FROM task_history WHERE id=?');
    const expired = db.prepare(`SELECT history.id,history.payload FROM task_history AS history JOIN task_history_summaries AS summary ON history.id=summary.id
      WHERE summary.updated_at_ms < ? AND status IN ('completed','failed','cancelled','invalid')
      ORDER BY summary.updated_at_ms ASC,history.id DESC
    `).all(cutoffMs) as unknown as Array<{ id: string; payload: string }>;
    for (const row of expired) {
      const taskId = String(row.id || '');
      if (!taskId || parseStoredSession(row.payload)?.id !== taskId) continue;
      removeHistory.run(taskId);
      prunedIds.push(taskId);
    }

    let retainedBytes = taskHistoryStorageBytes(db);
    if (retainedBytes > storageBudgetBytes) {
      // Walk the summary index oldest-first. The event ledger can retain rows
      // no longer in a task's snapshot; its triggers account for each deletion.
      const select = `SELECT summary.id,summary.updated_at_ms,history.payload
        FROM task_history_summaries AS summary JOIN task_history AS history ON history.id=summary.id
        WHERE summary.status IN ('completed','failed','cancelled')`;
      const oldest = 'ORDER BY summary.updated_at_ms ASC,summary.id DESC LIMIT 1';
      const first = db.prepare(`${select} ${oldest}`);
      const next = db.prepare(`${select} AND summary.updated_at_ms >= ?
        AND (summary.updated_at_ms > ? OR summary.id < ?) ${oldest}`);
      type Candidate = { id: string; updated_at_ms: number; payload: string };
      let candidate = first.get() as Candidate | undefined;
      while (candidate) {
        if (candidate.id && parseStoredSession(candidate.payload)?.id === candidate.id) {
          removeHistory.run(candidate.id);
          prunedIds.push(candidate.id);
          retainedBytes = taskHistoryStorageBytes(db);
          if (retainedBytes <= storageBudgetBytes) break;
        }
        // Advance even if a future-version or malformed record must be retained.
        candidate = next.get(candidate.updated_at_ms, candidate.updated_at_ms, candidate.id) as Candidate | undefined;
      }
    }
    retireObsoleteTaskIntegrity(db, [...new Set(prunedIds)]);
  }, { transaction: true, timeoutMs: options.timeoutMs ?? 0 });
}

function taskHistoryStorageBytes(db: DatabaseSync): number {
  const usage = db.prepare('SELECT COALESCE(SUM(bytes),0) AS bytes FROM task_history_storage_usage').get() as { bytes?: unknown } | undefined;
  return Math.max(0, Number(usage?.bytes || 0));
}

async function pruneSessionsAsync(directory: string): Promise<void> {
  await enqueueWorkerRequest(configForDirectory(directory), { action: 'prune', directory });
}

function retireObsoleteTaskIntegrity(db: DatabaseSync, prunedTaskIds: string[]): void {
  const protectedTasks = workspaceOwnershipTaskIds(db);
  const removeIntegrity = db.prepare('DELETE FROM task_integrity_tasks WHERE task_id=?');
  for (const taskId of prunedTaskIds) {
    if (!protectedTasks.has(taskId)) removeIntegrity.run(taskId);
  }

  const orphaned = db.prepare(`
    SELECT integrity.task_id,integrity.payload
    FROM task_integrity_tasks AS integrity
    LEFT JOIN task_history AS history ON history.id=integrity.task_id
    WHERE history.id IS NULL
  `).all() as unknown as Array<{ task_id: string; payload: string }>;
  for (const row of orphaned) {
    const taskId = String(row.task_id || '');
    if (!taskId || protectedTasks.has(taskId) || !terminalIntegrityPayload(row.payload)) continue;
    removeIntegrity.run(taskId);
  }
}

function workspaceOwnershipTaskIds(db: DatabaseSync): Set<string> {
  const owners = new Set<string>();
  const rows = db.prepare('SELECT payload FROM workspace_integrity').all() as unknown as Array<{ payload: string }>;
  for (const row of rows) {
    try {
      const payload = JSON.parse(String(row.payload || '{}'));
      const uncommittedOwners = payload?.uncommittedOwners;
      if (!uncommittedOwners || typeof uncommittedOwners !== 'object' || Array.isArray(uncommittedOwners)) continue;
      for (const values of Object.values(uncommittedOwners)) {
        if (!Array.isArray(values)) continue;
        for (const value of values) {
          const owner = String(value || '').trim();
          if (owner && owner !== '@ambient') owners.add(owner);
        }
      }
    } catch {}
  }
  return owners;
}

function terminalIntegrityPayload(value: unknown): boolean {
  try {
    const payload = JSON.parse(String(value || '{}'));
    return Boolean(String(payload?.completedAt || '').trim() || String(payload?.cancelledAt || '').trim());
  } catch {
    return false;
  }
}

function clearTaskHistory(config: TaskHistoryConfig = {}): string {
  migrateLegacyTaskHistory(config);
  const revision = withStateDatabase(config, db => {
    advanceTaskHistoryClearRevision(db);
    db.exec('DELETE FROM task_history');
    // A just-created Work can hold an intent before it has a row to delete.
    db.prepare('DELETE FROM state_meta WHERE key GLOB ?').run(READ_PENDING_PREFIX + '*');
    return taskHistoryClearRevision(db);
  }, { transaction: true });
  removeLegacyHistoryFiles(config);
  if (revision === undefined) throw new Error('Task history clear revision is unavailable.');
  return revision;
}

function parseStoredSession(payload: unknown): StoredTaskSession | null {
  try {
    return normalizeStoredSession(JSON.parse(String(payload || '')) as unknown);
  } catch {
    return null;
  }
}

function preserveRejectedHistorySource(config: TaskHistoryConfig, source: Buffer): string {
  // Keep an additional raw-byte copy outside the legacy directory so an older
  // client cannot destroy the only evidence when it retries a partial migration.
  try {
    const digest = createHash('sha256').update(source).digest('hex');
    const directory = path.join(getStateDir(config), 'rejected-task-history');
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
    let file = path.join(directory, `${digest}.json`);
    if (fs.existsSync(file)) {
      if (fs.readFileSync(file).equals(source)) return path.relative(getStateDir(config), file);
      file = path.join(directory, `${digest}-${randomUUID()}.json`);
    }
    const descriptor = fs.openSync(file, 'wx', 0o600);
    try { fs.writeFileSync(descriptor, source); fs.fsyncSync(descriptor); }
    finally { fs.closeSync(descriptor); }
    if (!fs.readFileSync(file).equals(source)) return '';
    return path.relative(getStateDir(config), file);
  } catch {
    // Never retire the original when a recovery copy cannot be verified.
    return '';
  }
}

function migrateLegacyTaskHistory(config: TaskHistoryConfig = {}, timeoutMs?:number): void {
  const stateKey = path.resolve(getStateDir(config));
  if (migratedStateDirs.has(stateKey)) return;
  const imported: Array<{ file: string; sha256: string }> = [];
  const rejected: Array<{ file: string; reason: string; recoveryCopy?: string }> = [];
  withStateDatabase(config, (db: DatabaseSync) => {
    if (stateMetaValue(db, LEGACY_MIGRATION_KEY, '') === '1') return;
    const directory = getTaskHistoryDir(config);
    let entries: fs.Dirent[] = [];
    try {
      entries = fs.readdirSync(directory, { withFileTypes: true });
    } catch (error) {
      const code = errorCode(error);
      if (code !== 'ENOENT' && code !== 'ENOTDIR') throw error;
    }
    for (const entry of entries) {
      if (!entry.isFile() || !entry.name.endsWith('.json') || entry.name.endsWith('-policy.json')) continue;
      const file = path.join(directory, entry.name);
      let source: Buffer | null = null;
      try {
        source = fs.readFileSync(file);
        const parsed = JSON.parse(source.toString('utf8')) as Record<string, any>;
        const session = normalizeStoredSession(parsed);
        if (!session) {
          rejected.push({ file: entry.name, reason: Number(parsed?.version) !== TASK_HISTORY_VERSION ? 'unsupported_version' : 'invalid_record', recoveryCopy: preserveRejectedHistorySource(config, source) });
          continue;
        }
        const mtimeMs = fs.statSync(file).mtimeMs;
        upsertTaskHistorySession(db, session, mtimeMs);
        imported.push({ file, sha256: createHash('sha256').update(source).digest('hex') });
      } catch (error) {
        rejected.push({ file: entry.name, reason: errorCode(error) || 'read_parse_or_import_failed', ...(source ? { recoveryCopy: preserveRejectedHistorySource(config, source) } : {}) });
      }
    }
    // Retriable failures must not permanently mark the migration complete.
    setStateMeta(db, LEGACY_MIGRATION_KEY, rejected.length ? 'partial' : '1');
    setStateMeta(db, 'task_history_legacy_recovery_v1', JSON.stringify(rejected));
  }, { transaction:true, ...(timeoutMs===undefined?{}:{timeoutMs}) });
  migratedStateDirs.add(stateKey);
  // Archive only committed imports, never delete raw evidence. Hash checking
  // avoids retiring changed files; a concurrent replacement remains in the
  // archive even if it races the rename.
  for (const entry of imported) {
    try {
      if (createHash('sha256').update(fs.readFileSync(entry.file)).digest('hex') !== entry.sha256) continue;
      const archive = path.join(getStateDir(config), 'imported-task-history');
      fs.mkdirSync(archive, { recursive: true, mode: 0o700 });
      fs.renameSync(entry.file, path.join(archive, `${entry.sha256}-${randomUUID()}.json`));
    } catch {
      // The original remains retryable if retirement fails.
    }
  }
  reportRejectedHistory(rejected.map(entry => `legacy:${entry.file} (${entry.reason})`));
}

/**
 * Keep a small, indexed projection of retained activity events. Dashboard
 * reads should never have to expand every task's JSON timeline just to find
 * the newest rows. Triggers keep the projection in sync for both the service
 * process and the task-history storage worker.
 */
function removeLegacyHistoryFiles(config: TaskHistoryConfig = {}): void {
  const directory = getTaskHistoryDir(config);
  try {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      if (!entry.isFile() || !entry.name.endsWith('.json') || entry.name.endsWith('-policy.json')) continue;
      try { fs.rmSync(path.join(directory, entry.name), { force: true }); } catch {}
    }
    try { fs.rmdirSync(directory); } catch (error) {
      const code = errorCode(error);
      if (code !== 'ENOTEMPTY' && code !== 'ENOENT') throw error;
    }
  } catch (error) {
    const code = errorCode(error);
    if (code !== 'ENOENT' && code !== 'ENOTDIR') throw error;
  }
  try { fs.rmSync(path.join(getStateDir(config), HISTORY_FORMAT_MARKER), { force: true }); } catch {}
}

function resetTaskHistoryCaches(): void {
  migratedStateDirs.clear();
}

function taskHistoryStorageMetricsSnapshot(): { writes: number; bytes: number; durationMs: number } {
  return { ...storageMetrics };
}

function resetTaskHistoryStorageMetrics(): void {
  storageMetrics = { writes: 0, bytes: 0, durationMs: 0 };
}

function enqueueWorkerRequest(
  config: TaskHistoryConfig,
  payload: Record<string, unknown>
): Promise<TaskHistoryWriteReceipt | undefined> {
  const worker = ensureWriteWorker();
  const id = ++writeRequestSequence;
  const stateDir = getStateDir(config);
  let finish!: () => void;
  const finished = new Promise<void>(resolve => { finish = resolve; });
  worker.ref();
  return new Promise((resolve, reject) => {
    pendingWriteRequests.set(id, { directory: path.resolve(stateDir), finished, finish, resolve, reject });
    try {
      const ticket = workWriterWorkerTicket(stateDir);
      worker.postMessage({ ...payload, id, stateDir, ...(ticket ? { writerTicket:ticket } : {}) });
    } catch (error) {
      // A synchronous dispatch failure has no acknowledgement to await.
      // Keep the worker referenced for unrelated requests still in flight.
      pendingWriteRequests.delete(id);
      finish();
      if (pendingWriteRequests.size === 0 && writeWorker === worker) worker.unref();
      reject(error);
    }
  });
}

// A deferred snapshot or prune may hold the profile's WAL write lock even
// when the journal mode can be read. Wait for actual worker acknowledgments,
// not queued session timers. Check again after each await: the parent alone
// posts these worker requests, so the empty check and the synchronous terminal
// transaction exclude new local worker writes without touching other profiles.
export async function withIdleTaskHistoryWorker<T>(
  config: TaskHistoryConfig,
  operation: () => T,
  deadlineAtMs: number,
  callerSignal?: AbortSignal
): Promise<T> {
  const directory = path.resolve(getStateDir(config));
  const remaining = Math.min(1000, Math.ceil(deadlineAtMs - Date.now()));
  callerSignal?.throwIfAborted();
  if (remaining <= 0) throw new DOMException('Durable state access deadline expired.', 'TimeoutError');
  const timeout = AbortSignal.timeout(remaining);
  const signal = callerSignal ? AbortSignal.any([callerSignal, timeout]) : timeout;
  for (;;) {
    signal.throwIfAborted();
    if (Date.now() >= deadlineAtMs) throw new DOMException('Durable state access deadline expired.', 'TimeoutError');
    const writes = [...pendingWriteRequests.values()].filter(write => write.directory === directory);
    if (!writes.length) return operation();
    let cancel!: () => void;
    const aborted = new Promise<never>((_resolve, reject) => {
      cancel = () => reject(signal.reason);
      signal.addEventListener('abort', cancel, { once: true });
      if (signal.aborted) cancel();
    });
    try {
      await Promise.race([Promise.all(writes.map(write => write.finished)), aborted]);
    } finally {
      signal.removeEventListener('abort', cancel);
    }
  }
}

export function hasWorkHistoryWorkerRequests():boolean { return pendingWriteRequests.size !== 0; }

function ensureWriteWorker(): Worker {
  if (writeWorker) return writeWorker;
  const worker = new Worker(new URL('./taskHistoryStorageWorker.js', import.meta.url));
  writeWorker = worker;
  worker.on('message', message => settleWorkerWrite(worker, message));
  worker.on('error', error => failWriteWorker(worker, error));
  worker.on('exit', code => {
    if (writeWorker !== worker) return;
    failWriteWorker(worker, new Error(`Task history storage worker exited with code ${code}.`));
  });
  worker.unref();
  return worker;
}

function settleWorkerWrite(worker: Worker, message: Record<string, any>): void {
  const id = Number(message?.id || 0);
  const pending = pendingWriteRequests.get(id);
  if (!pending) return;
  pendingWriteRequests.delete(id);
  pending.finish();
  if (message.ok === true) {
    if (message.action !== 'prune') recordStorageWrite(Number(message.bytes || 0), Number(message.durationMs || 0));
    pending.resolve(message.action === 'write' ? {
      bytes: Number(message.bytes), stamp: Number(message.stamp), clearRevision: String(message.clearRevision)
    } : undefined);
  } else {
    const error = new Error(String(message.error?.message || 'Task history write failed.')) as Error & { code?: string };
    if (message.error?.code) error.code = String(message.error.code);
    pending.reject(error);
  }
  if (pendingWriteRequests.size === 0 && writeWorker === worker) worker.unref();
}

function failWriteWorker(worker: Worker, error: unknown): void {
  if (writeWorker === worker) writeWorker = null;
  const failure = error instanceof Error ? error : new Error(String(error || 'Task history storage worker failed.'));
  for (const pending of pendingWriteRequests.values()) {
    pending.finish();
    pending.reject(failure);
  }
  pendingWriteRequests.clear();
  try { worker.unref(); } catch {}
}

function recordStorageWrite(bytes: number, durationMs: number): void {
  storageMetrics.writes += 1;
  storageMetrics.bytes += Math.max(0, Number(bytes || 0));
  storageMetrics.durationMs += Math.max(0, Number(durationMs || 0));
}

function errorCode(error: unknown): string {
  return error && typeof error === 'object' && 'code' in error ? String(error.code || '') : '';
}

export {
  MAX_HISTORY_QUERY_SESSIONS,
  clearTaskHistory,
  ensureCurrentHistory,
  findSessionsContaining,
  findConversationSessions,
  getTaskHistoryDir,
  listRecentSessionEventPage,
  listRecentSessionEvents,
  listSessionSummaries,
  listSessionSummaryPage,
  listSessions,
  pruneSessions,
  pruneSessionsAsync,
  observeTaskHistoryClearRevision,
  commitInstalledReadWorkScopeTransaction,
  readCommittedTaskHistoryAuthority,
  readSession,
  readSessionForWrite,
  removeSession,
  removeWorkspaceSessions,
  reserveTaskHistoryReadChange,
  settleTaskHistoryReadChange,
  resetTaskHistoryCaches,
  resetTaskHistoryStorageMetrics,
  taskHistoryStorageMetricsSnapshot,
  writeSession,
  writeSessionAsync
};

export type { EventPageCursor, SessionPageCursor, StoredTaskSession, TaskHistoryConfig,
  InstalledReadWorkScopeIntent, InstalledReadWorkScopeAck };

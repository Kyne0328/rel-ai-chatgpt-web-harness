import { claimLinuxLocalSetup } from './localSetupClaim.js';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';

import type { DatabasePersistenceResult } from './contracts/persistence.ts';
import { statePath } from './stateLayout.js';
import { hasWorkWriterLifetimeSlot, retainWorkWriterLifetime } from './workWriterLifetime.ts';
import { assertWorkWriterMembership, finishWorkWriterMembership, initializeUnpublishedWorkWriterV2, isWorkWriterV2, joinWorkWriterMembership, registerWorkMemberFunction, selectedWorkWriter } from './workWriterEpoch.ts';
import { installTaskHistoryReadFences } from './taskHistoryPersistence.ts';
import { TASK_HISTORY_PROJECTION_SCHEMA_SQL } from './taskHistoryProjectionSchema.ts';
import { installWorkReadHandoffStorage, registerWorkWriterConnection, verifyWorkWriterCompatibility } from './workReadHandoffStorage.ts';
import {
  assertSqliteIntegrity,
  checkpointSqlite,
  createSqliteBackup,
  isSqliteCorruptionError,
  isSqliteValidationCurrent,
  restoreSqliteBackup,
  sqliteBackupPath,
  writeSqliteValidationStamp
} from './sqliteDurability.ts';

// Extensions are additive to the schema-2 contract shipped in 1.1.3.
// Keep historical data readable by that release. Explicitly adopted installed
// Read profiles additionally fence old Work writers; opening never adopts one.
const STATE_SCHEMA_VERSION = 2;
const STATE_EXTENSION_VERSION = 6;
const MAX_LEGACY_SCHEMA_VERSION = 5;
const STATE_VALIDATION_KEY = `state-v${STATE_SCHEMA_VERSION}-extensions-${STATE_EXTENSION_VERSION}`;

interface StateDatabaseConfig extends Record<string, unknown> {
  stateDir?: string;
}

interface OpenStateDatabaseOptions {
  readonly?: boolean;
  timeoutMs?: number;
}

interface WithStateDatabaseOptions<TMissing = undefined> extends OpenStateDatabaseOptions {
  missingValue?: TMissing;
  transaction?: boolean;
}

interface StateMigration {
  version: number;
  apply(db: DatabaseSync): void;
}

const META_SCHEMA_SQL = `
CREATE TABLE IF NOT EXISTS state_meta(
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
`;

const SCHEMA_V1_SQL = `
CREATE TABLE IF NOT EXISTS task_history(
  id TEXT PRIMARY KEY,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS task_history_updated_idx
  ON task_history(updated_at_ms DESC);
CREATE TABLE IF NOT EXISTS session_policies(
  workspace TEXT NOT NULL,
  task_id TEXT NOT NULL,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL,
  PRIMARY KEY(workspace, task_id)
) STRICT;
CREATE INDEX IF NOT EXISTS session_policies_workspace_idx
  ON session_policies(workspace, updated_at_ms DESC);
CREATE TABLE IF NOT EXISTS analytics_months(
  month TEXT PRIMARY KEY,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;
`;

const SCHEMA_V2_SQL = `
CREATE TABLE IF NOT EXISTS task_integrity_tasks(
  task_id TEXT PRIMARY KEY,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS task_integrity_tasks_updated_idx
  ON task_integrity_tasks(updated_at_ms DESC);
CREATE TABLE IF NOT EXISTS workspace_integrity(
  workspace TEXT PRIMARY KEY,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS workspace_integrity_updated_idx
  ON workspace_integrity(updated_at_ms DESC);
`;

const SCHEMA_V3_SQL = `
CREATE TABLE IF NOT EXISTS analytics_counter_state(
  month TEXT PRIMARY KEY,
  source_updated_at_ms INTEGER NOT NULL,
  dirty INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS analytics_counter_rows(
  month TEXT NOT NULL,
  bucket TEXT NOT NULL,
  kind TEXT NOT NULL,
  dimension_key TEXT NOT NULL,
  payload TEXT NOT NULL,
  PRIMARY KEY(month,bucket,kind,dimension_key)
) STRICT;
CREATE INDEX IF NOT EXISTS analytics_counter_rows_month_idx
  ON analytics_counter_rows(month,bucket,kind);
CREATE TABLE IF NOT EXISTS task_history_events(
  task_id TEXT NOT NULL,
  event_key TEXT NOT NULL,
  event_index INTEGER NOT NULL,
  task_updated_at_ms INTEGER NOT NULL,
  event_timestamp TEXT NOT NULL,
  workspace TEXT NOT NULL,
  session_id TEXT NOT NULL,
  payload TEXT NOT NULL,
  PRIMARY KEY(task_id,event_key)
) STRICT;
CREATE INDEX IF NOT EXISTS task_history_events_recent_idx
  ON task_history_events(event_timestamp DESC,task_updated_at_ms DESC,task_id ASC,event_index DESC);
CREATE TRIGGER IF NOT EXISTS task_history_events_after_insert
AFTER INSERT ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=NEW.id;
  INSERT OR REPLACE INTO task_history_events(
    task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
  )
  SELECT
    NEW.id,
    COALESCE(
      NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),''),
      'index'
    ) || ':index:' || CAST(event.key AS TEXT),
    CAST(event.key AS INTEGER),
    NEW.updated_at_ms,
    COALESCE(
      CAST(json_extract(event.value,'$.timestamp') AS TEXT),
      CAST(json_extract(event.value,'$.ts') AS TEXT),
      CAST(json_extract(event.value,'$.at') AS TEXT),
      CAST(json_extract(event.value,'$.createdAt') AS TEXT),
      CAST(json_extract(event.value,'$.startedAt') AS TEXT),
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.workspace') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.workspace') AS TEXT) END,
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.sessionId') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.sessionId') AS TEXT) END,
      NEW.id
    ),
    event.value
  FROM json_each(
    CASE WHEN json_valid(NEW.payload) THEN NEW.payload ELSE '{"events":[]}' END,
    '$.events'
  ) AS event
  WHERE event.type='object';
END;
CREATE TRIGGER IF NOT EXISTS task_history_events_after_update
AFTER UPDATE OF updated_at_ms,payload ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=NEW.id;
  INSERT OR REPLACE INTO task_history_events(
    task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
  )
  SELECT
    NEW.id,
    COALESCE(
      NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),''),
      'index'
    ) || ':index:' || CAST(event.key AS TEXT),
    CAST(event.key AS INTEGER),
    NEW.updated_at_ms,
    COALESCE(
      CAST(json_extract(event.value,'$.timestamp') AS TEXT),
      CAST(json_extract(event.value,'$.ts') AS TEXT),
      CAST(json_extract(event.value,'$.at') AS TEXT),
      CAST(json_extract(event.value,'$.createdAt') AS TEXT),
      CAST(json_extract(event.value,'$.startedAt') AS TEXT),
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.workspace') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.workspace') AS TEXT) END,
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.sessionId') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.sessionId') AS TEXT) END,
      NEW.id
    ),
    event.value
  FROM json_each(
    CASE WHEN json_valid(NEW.payload) THEN NEW.payload ELSE '{"events":[]}' END,
    '$.events'
  ) AS event
  WHERE event.type='object';
END;
CREATE TRIGGER IF NOT EXISTS task_history_events_after_delete
AFTER DELETE ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=OLD.id;
END;
INSERT OR REPLACE INTO task_history_events(
  task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
)
SELECT
  task.id,
  COALESCE(
    NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
    NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
    NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),''),
    'index'
  ) || ':index:' || CAST(event.key AS TEXT),
  CAST(event.key AS INTEGER),
  task.updated_at_ms,
  COALESCE(
    CAST(json_extract(event.value,'$.timestamp') AS TEXT),
    CAST(json_extract(event.value,'$.ts') AS TEXT),
    CAST(json_extract(event.value,'$.at') AS TEXT),
    CAST(json_extract(event.value,'$.createdAt') AS TEXT),
    CAST(json_extract(event.value,'$.startedAt') AS TEXT),
    ''
  ),
  COALESCE(
    CAST(json_extract(event.value,'$.workspace') AS TEXT),
    CASE WHEN json_valid(task.payload) THEN CAST(json_extract(task.payload,'$.workspace') AS TEXT) END,
    ''
  ),
  COALESCE(
    CAST(json_extract(event.value,'$.sessionId') AS TEXT),
    CASE WHEN json_valid(task.payload) THEN CAST(json_extract(task.payload,'$.sessionId') AS TEXT) END,
    task.id
  ),
  event.value
FROM task_history AS task
CROSS JOIN json_each(
  CASE WHEN json_valid(task.payload) THEN task.payload ELSE '{"events":[]}' END,
  '$.events'
) AS event
WHERE event.type='object';
INSERT INTO state_meta(key,value) VALUES('task_history_event_index_v1','1')
  ON CONFLICT(key) DO UPDATE SET value=excluded.value;
`;

const SCHEMA_V5_SQL = `
DROP TRIGGER IF EXISTS task_history_events_after_insert;
DROP TRIGGER IF EXISTS task_history_events_after_update;
DROP TRIGGER IF EXISTS task_history_events_after_delete;
CREATE INDEX IF NOT EXISTS task_history_events_task_recent_idx
  ON task_history_events(task_id,event_timestamp DESC,task_updated_at_ms DESC,event_index DESC);
DELETE FROM task_history_events;
INSERT INTO task_history_events(
  task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
)
SELECT
  task.id,
  CASE
    WHEN COALESCE(
      NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
    ) IS NOT NULL
      THEN 'id:' || COALESCE(
        NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
      )
    ELSE 'snapshot-index:' || CAST(event.key AS TEXT)
  END,
  CAST(event.key AS INTEGER),
  task.updated_at_ms,
  COALESCE(
    CAST(json_extract(event.value,'$.timestamp') AS TEXT),
    CAST(json_extract(event.value,'$.ts') AS TEXT),
    CAST(json_extract(event.value,'$.at') AS TEXT),
    CAST(json_extract(event.value,'$.createdAt') AS TEXT),
    CAST(json_extract(event.value,'$.startedAt') AS TEXT),
    ''
  ),
  COALESCE(
    CAST(json_extract(event.value,'$.workspace') AS TEXT),
    CASE WHEN json_valid(task.payload) THEN CAST(json_extract(task.payload,'$.workspace') AS TEXT) END,
    ''
  ),
  COALESCE(
    CAST(json_extract(event.value,'$.sessionId') AS TEXT),
    CASE WHEN json_valid(task.payload) THEN CAST(json_extract(task.payload,'$.sessionId') AS TEXT) END,
    task.id
  ),
  event.value
FROM task_history AS task
CROSS JOIN json_each(
  CASE WHEN json_valid(task.payload) THEN task.payload ELSE '{"events":[]}' END,
  '$.events'
) AS event
WHERE event.type='object'
ON CONFLICT(task_id,event_key) DO UPDATE SET
  event_index=excluded.event_index,
  task_updated_at_ms=excluded.task_updated_at_ms,
  event_timestamp=excluded.event_timestamp,
  workspace=excluded.workspace,
  session_id=excluded.session_id,
  payload=excluded.payload;
CREATE TRIGGER task_history_events_after_insert
AFTER INSERT ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=NEW.id AND event_key LIKE 'snapshot-index:%';
  INSERT INTO task_history_events(
    task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
  )
  SELECT
    NEW.id,
    CASE
      WHEN COALESCE(
        NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
      ) IS NOT NULL
        THEN 'id:' || COALESCE(
          NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
          NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
          NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
        )
      ELSE 'snapshot-index:' || CAST(event.key AS TEXT)
    END,
    CAST(event.key AS INTEGER),
    NEW.updated_at_ms,
    COALESCE(
      CAST(json_extract(event.value,'$.timestamp') AS TEXT),
      CAST(json_extract(event.value,'$.ts') AS TEXT),
      CAST(json_extract(event.value,'$.at') AS TEXT),
      CAST(json_extract(event.value,'$.createdAt') AS TEXT),
      CAST(json_extract(event.value,'$.startedAt') AS TEXT),
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.workspace') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.workspace') AS TEXT) END,
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.sessionId') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.sessionId') AS TEXT) END,
      NEW.id
    ),
    event.value
  FROM json_each(
    CASE WHEN json_valid(NEW.payload) THEN NEW.payload ELSE '{"events":[]}' END,
    '$.events'
  ) AS event
  WHERE event.type='object'
  ON CONFLICT(task_id,event_key) DO UPDATE SET
    event_index=excluded.event_index,
    task_updated_at_ms=excluded.task_updated_at_ms,
    event_timestamp=excluded.event_timestamp,
    workspace=excluded.workspace,
    session_id=excluded.session_id,
    payload=excluded.payload;
END;
CREATE TRIGGER task_history_events_after_update
AFTER UPDATE OF updated_at_ms,payload ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=NEW.id AND event_key LIKE 'snapshot-index:%';
  INSERT INTO task_history_events(
    task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
  )
  SELECT
    NEW.id,
    CASE
      WHEN COALESCE(
        NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
      ) IS NOT NULL
        THEN 'id:' || COALESCE(
          NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
          NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
          NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
        )
      ELSE 'snapshot-index:' || CAST(event.key AS TEXT)
    END,
    CAST(event.key AS INTEGER),
    NEW.updated_at_ms,
    COALESCE(
      CAST(json_extract(event.value,'$.timestamp') AS TEXT),
      CAST(json_extract(event.value,'$.ts') AS TEXT),
      CAST(json_extract(event.value,'$.at') AS TEXT),
      CAST(json_extract(event.value,'$.createdAt') AS TEXT),
      CAST(json_extract(event.value,'$.startedAt') AS TEXT),
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.workspace') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.workspace') AS TEXT) END,
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.sessionId') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.sessionId') AS TEXT) END,
      NEW.id
    ),
    event.value
  FROM json_each(
    CASE WHEN json_valid(NEW.payload) THEN NEW.payload ELSE '{"events":[]}' END,
    '$.events'
  ) AS event
  WHERE event.type='object'
  ON CONFLICT(task_id,event_key) DO UPDATE SET
    event_index=excluded.event_index,
    task_updated_at_ms=excluded.task_updated_at_ms,
    event_timestamp=excluded.event_timestamp,
    workspace=excluded.workspace,
    session_id=excluded.session_id,
    payload=excluded.payload;
END;
CREATE TRIGGER task_history_events_after_delete
AFTER DELETE ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=OLD.id;
END;
`;

const STATE_MIGRATIONS: readonly StateMigration[] = Object.freeze([
  { version: 1, apply: (db: DatabaseSync) => db.exec(SCHEMA_V1_SQL) },
  { version: 2, apply: (db: DatabaseSync) => db.exec(SCHEMA_V2_SQL) },
  { version: 3, apply: (db: DatabaseSync) => db.exec(SCHEMA_V3_SQL) },
  // Legacy native-task tables are retained for clients installed by a downgrade.
  { version: 4, apply: () => {} },
  { version: 5, apply: (db: DatabaseSync) => db.exec(SCHEMA_V5_SQL) },
  { version: 6, apply: (db: DatabaseSync) => db.exec(TASK_HISTORY_PROJECTION_SCHEMA_SQL) }
]);

function stateDatabasePath(config: StateDatabaseConfig = {}): string {
  return statePath(config, 'durable-state.sqlite');
}

function stateDatabaseBackupPath(config: StateDatabaseConfig = {}): string {
  return sqliteBackupPath(stateDatabasePath(config));
}

function isStateDatabaseBusy(error: unknown): boolean {
  for (let depth = 0; error && typeof error === 'object' && depth < 4; depth += 1) {
    const { errcode, code, cause } = error as { errcode?: number; code?: string; cause?: unknown };
    if ((Number(errcode) & 0xff) === 5 || code === 'SQLITE_BUSY') return true;
    error = cause;
  }
  return false;
}

/** Only for reads or operations that can prove failure preceded publication. */
async function retryStateDatabaseBusy<T>(
  operation: () => T | Promise<T>,
  options: { signal?: AbortSignal; deadlineAtMs?: number; shouldRetry?: (error: unknown) => boolean } = {}
): Promise<T> {
  const { signal, deadlineAtMs, shouldRetry } = options;
  const hasDeadline = typeof deadlineAtMs === 'number' && Number.isFinite(deadlineAtMs) && deadlineAtMs > 0;
  const stopAt = performance.now() + (hasDeadline ? Math.min(1000, Math.max(0, deadlineAtMs - Date.now())) : 1000);
  let busyError: unknown;
  for (;;) {
    signal?.throwIfAborted();
    if (hasDeadline && Date.now() >= deadlineAtMs) throw new DOMException('Durable state access deadline expired.', 'TimeoutError');
    if (busyError && performance.now() >= stopAt) throw busyError;
    try {
      return await operation();
    } catch (error) {
      if (!isStateDatabaseBusy(error) || (shouldRetry && !shouldRetry(error))) throw error;
      busyError = error;
    }
    const remaining = stopAt - performance.now();
    if (remaining > 0) {
      try { await delay(Math.min(20, remaining), undefined, { signal }); }
      catch (error) { signal?.throwIfAborted(); throw error; }
    }
  }
}

// Only a direct SQLITE_BUSY from this read precedes every schema, WAL-mode
// and backup effect. Never relabel a busy from the rest of the open path.
export class StateJournalModeBusyError extends Error {
  readonly errcode = 5;
}

function readJournalMode(db: DatabaseSync, maintenance: boolean): string | undefined {
  try {
    return (db.prepare('PRAGMA journal_mode').get() as { journal_mode?: string } | undefined)?.journal_mode;
  } catch (error) {
    if (maintenance && error instanceof Error && 'errcode' in error && error.errcode === 5) {
      throw new StateJournalModeBusyError(error.message, { cause: error });
    }
    throw error;
  }
}

function openStateDatabase(config: StateDatabaseConfig = {}, options: OpenStateDatabaseOptions = {}): DatabaseSync | null {
  return openStateConnection(config, options, false);
}

function writerFor(file: string, requiredEpoch?:unknown) {
  const directory = path.dirname(file);
  const member=selectedWorkWriter(directory);
  if (member && (requiredEpoch===undefined || member.epoch===requiredEpoch)) return member.life;
  if (requiredEpoch!==undefined || hasWorkWriterLifetimeSlot(directory)) throw cohortError();
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  return undefined;
}

function cohortError(): Error {
  return Object.assign(new Error('Work writer cohort could not be verified.'), { code:'WORK_WRITER_COHORT_UNAVAILABLE' });
}

function syncDirectory(dir: string): void {
  const fd = fs.openSync(dir, fs.constants.O_RDONLY | fs.constants.O_DIRECTORY);
  try { fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
}

// Owner-only setup: create a *new*, private directory and initialize the
// entire generation before publishing the database with a no-replace link.
// Existing/restored/empty historical state is never an enrollment signal.
export function publishFreshWorkWriterCohort(config: StateDatabaseConfig, reserveSetup?:(epoch:string)=>(()=>void)): void {
  const file = stateDatabasePath(config), dir = path.dirname(file), parent = path.dirname(dir);
  if (process.platform !== 'linux' || !config.stateDir || !path.isAbsolute(config.stateDir)) throw cohortError();
  const d = fs.lstatSync(parent);
  if (!d.isDirectory() || d.uid !== process.geteuid!() || (d.mode & 0o022) !== 0) throw cohortError();
  // Do not open a preexisting profile even if it happens to be empty.
  fs.mkdirSync(dir, { mode:0o700 });
  const setup = claimLinuxLocalSetup([dir]);
  try {
    setup.verify();
    // A plain setup can finish while this process is paused after mkdir.
    // Under the shared claim, reject those names before SQLite creates its
    // lifetime slot. A losing enrollment must leave no writer state.
    for (const name of ['config.json','config.json.bak','.env','.env.bak','connection.json','connection.json.bak']) {
      if (fs.lstatSync(path.join(dir,name),{throwIfNoEntry:false})) throw cohortError();
    }
    return publishClaimedWorkWriterCohort(dir,parent,setup.verify,reserveSetup);
  } finally { setup.release(); }
}

function publishClaimedWorkWriterCohort(
  dir:string,parent:string,verifySetup:()=>void,reserveSetup?:(epoch:string)=>(()=>void)
): void {
  const life = retainWorkWriterLifetime(dir);
  if (!life) throw cohortError();
  const anchor = path.dirname(life.databaseFile);
  const privateDir = fs.mkdtempSync(path.join(anchor, '.work-cohort-'));
  const staging = path.join(privateDir, 'durable-state.sqlite');
  try {
    const fd = fs.openSync(staging, fs.constants.O_WRONLY | fs.constants.O_EXCL | fs.constants.O_CREAT, 0o600);
    fs.closeSync(fd);
    const db = new DatabaseSync(staging, { timeout:0 });
    let epoch:string;
    try {
      db.exec('PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL');
      ensureStateSchema(db, staging);
      db.exec('BEGIN IMMEDIATE');
      installTaskHistoryReadFences(db);
      installWorkReadHandoffStorage(db);
      setStateMeta(db, 'task_history_read_settlement_v1', '1');
      epoch=initializeUnpublishedWorkWriterV2(db,staging);
      db.exec('COMMIT');
    } finally { if (db.isTransaction) db.exec('ROLLBACK'); db.close(); }
    const durable = fs.openSync(staging,fs.constants.O_RDONLY);
    try { fs.fsyncSync(durable); } finally { fs.closeSync(durable); }
    if (!life.current()) throw cohortError();
    // In the real installer, only the winner of the existing exclusive
    // credentials/config transaction can publish a usable generation.
    verifySetup();
    const publishSetup=reserveSetup?.(epoch);
    if (!life.current()) throw cohortError();
    fs.linkSync(staging, life.databaseFile);
    fs.unlinkSync(staging);
    syncDirectory(anchor);
    syncDirectory(parent);
    if (!life.current()) throw cohortError();
    // Config is the last publication. It names this exact prior durable
    // generation, so interruption cannot advertise an unguarded profile.
    verifySetup();
    publishSetup?.();
  } finally {
    fs.rmSync(privateDir, { recursive:true, force:true });
  }
}

export function joinExistingWorkWriterCohort(config: StateDatabaseConfig): void {
  const dir = path.dirname(stateDatabasePath(config)), life = retainWorkWriterLifetime(dir, true);
  if (!life) throw cohortError();
  const file = life.databaseFile;
  const pre = new DatabaseSync(file, { readOnly:true, timeout:0 });
  try {
    if (!verifyWorkWriterCompatibility(pre)
      || !isWorkWriterV2(stateMetaValue(pre, 'work_writer_compatibility_v1'))) throw cohortError();
  } finally { pre.close(); }
  // SQLite URI mode=rw forbids accidentally creating any substitute file.
  joinWorkWriterMembership(dir,life,()=>new DatabaseSync(new URL('file:' + file + '?mode=rw').href,{timeout:2500}),config.requiredWorkWriterEpoch);
}

export function finishExistingWorkWriterCohort(config: StateDatabaseConfig): void {
  const dir = path.dirname(stateDatabasePath(config));
  finishWorkWriterMembership(dir,() => {
    const db = openStateDatabase(config,{timeoutMs:2500});
    if (!db) throw cohortError();
    return db;
  });
}

function openStateConnection(
  config: StateDatabaseConfig, options: OpenStateDatabaseOptions, maintenance: boolean
): DatabaseSync | null {
  const readonly = options.readonly === true;
  const logical = stateDatabasePath(config);
  if (readonly && !fs.existsSync(logical)) return null;
  const timeout = Math.max(0, Math.floor(Number(options.timeoutMs ?? 0)));
  // All ordinary stdio/HTTP startups, standalone writers and the history
  // worker enter here. Hold across both connection close and deferred work.
  const writer = readonly ? selectedWorkWriter(path.dirname(logical))?.life : writerFor(logical,config.requiredWorkWriterEpoch);
  const member = writer ? selectedWorkWriter(path.dirname(logical)) : undefined;
  const file = writer?.databaseFile ?? logical;
  const db = new DatabaseSync(file, { readOnly: readonly, timeout });
  try {
    db.enableLoadExtension(false);
    registerWorkWriterConnection(db, writer?.current);
    // Work storage remains unchanged on unenrolled profiles. A v2 database
    // requires membership independently of whether this opener knew its path.
    if (member) registerWorkMemberFunction(db, member);
    db.exec('PRAGMA foreign_keys=ON');
    if (!readonly) {
      // Reasserting WAL requires more locking than opening an existing WAL
      // database. Only change its mode when migration actually needs it.
      const mode = readJournalMode(db, maintenance);
      if (mode?.toLowerCase() !== 'wal') db.exec('PRAGMA journal_mode=WAL');
      db.exec('PRAGMA synchronous=NORMAL');
      ensureStateSchema(db, file);
      if (verifyWorkWriterCompatibility(db)) assertWorkWriterMembership(db, member);
      else if (member) throw cohortError();
      try { fs.chmodSync(file, 0o600); } catch {}
    }
    return db;
  } catch (error) {
    try { db.close(); } catch {}
    throw error;
  }
}

function withStateDatabase<TResult, TMissing = undefined>(
  config: StateDatabaseConfig,
  operation: (db: DatabaseSync) => TResult,
  options: WithStateDatabaseOptions<TMissing> = {}
): TResult | TMissing {
  const db = openStateDatabase(config, options);
  if (!db) return options.missingValue as TMissing;
  return useStateConnection(db, operation, options);
}

/** Admit the terminal Goal transaction once, after any local worker and WAL-open waits. */
async function withStateDatabaseAfterJournalReady<TResult>(
  config: StateDatabaseConfig,
  operation: (db: DatabaseSync) => TResult,
  options: {
    signal?: AbortSignal; deadlineAtMs?: number; beforeTransaction?: () => void;
    withWriteAdmission?: <T>(attempt: () => T, deadlineAtMs: number) => Promise<T>;
  } = {}
): Promise<TResult> {
  const { beforeTransaction, withWriteAdmission, ...retryOptions } = options;
  const requested = options.deadlineAtMs;
  const deadline = typeof requested === 'number' && Number.isFinite(requested) && requested > 0 ? requested : Infinity;
  const limit = Math.min(Date.now() + 1000, deadline);
  const assertReady = () => {
    options.signal?.throwIfAborted();
    if (Date.now() >= deadline) {
      throw new DOMException('Durable state access deadline expired.', 'TimeoutError');
    }
  };
  const attempt = () => {
    // Keep this open and the BEGIN below in the same synchronous worker-free
    // turn. Only the WAL journal read can throw a retryable open error.
    const db = openStateConnection(config, {}, true);
    if (!db) throw new Error('Writable durable state is unavailable.');
    try {
      assertReady();
      beforeTransaction?.();
      assertReady();
      return { value: useStateConnection(db, operation, { transaction: true }) } as const;
    } catch (error) {
      try { if (db.isOpen) db.close(); } catch {}
      // Even a journal error from inside an acquired connection's transaction
      // is terminal here; never expose it to the open-only retry.
      return { error } as const;
    }
  };
  const outcome = await retryStateDatabaseBusy(
    () => withWriteAdmission ? withWriteAdmission(attempt, limit) : attempt(),
    { ...retryOptions, shouldRetry: error => error instanceof StateJournalModeBusyError }
  );
  if ('error' in outcome) throw outcome.error;
  return outcome.value;
}

function useStateConnection<TResult>(
  db: DatabaseSync,
  operation: (db: DatabaseSync) => TResult,
  options: OpenStateDatabaseOptions & { transaction?: boolean }
): TResult {
  const transaction = options.transaction === true;
  try {
    if (transaction) db.exec(options.readonly === true ? 'BEGIN' : 'BEGIN IMMEDIATE');
    const result = operation(db);
    if (transaction) db.exec('COMMIT');
    return result;
  } catch (error) {
    if (transaction) {
      try { db.exec('ROLLBACK'); } catch {}
    }
    throw error;
  } finally {
    try { db.close(); } catch {}
  }
}

function ensureStateSchema(db: DatabaseSync, file: string): void {
  db.exec(META_SCHEMA_SQL);
  const current = Number(stateMetaValue(db, 'schema_version', 0));
  if (!Number.isInteger(current) || current < 0) {
    throw new Error(`Durable state schema version '${current}' is invalid.`);
  }
  if (current > MAX_LEGACY_SCHEMA_VERSION) {
    throw new Error(`Durable state schema ${current} is newer than supported schema ${MAX_LEGACY_SCHEMA_VERSION}.`);
  }
  const extensions = Number(stateMetaValue(db, 'extension_schema_version', current));
  if (!Number.isInteger(extensions) || extensions < 0 || extensions > STATE_EXTENSION_VERSION) {
    throw new Error(`Durable state extension schema '${extensions}' is unsupported.`);
  }
  if (current === STATE_SCHEMA_VERSION && extensions === STATE_EXTENSION_VERSION) return;

  if (current > 0) createSqliteBackup(db, file, { label: 'Durable state database' });
  db.exec('BEGIN IMMEDIATE');
  try {
    for (const migration of STATE_MIGRATIONS) {
      if (migration.version <= extensions) continue;
      migration.apply(db);
    }
    setStateMeta(db, 'extension_schema_version', STATE_EXTENSION_VERSION);
    setStateMeta(db, 'schema_version', STATE_SCHEMA_VERSION);
    db.exec('COMMIT');
  } catch (error) {
    try { db.exec('ROLLBACK'); } catch {}
    throw error;
  }
}

export interface StateOwnerStartupContext {
  readonly recovered: boolean;
  preserveBeforeOwnerAdoption(): void;
}

// This separate snapshot is a one-way witness of an attempted owner adoption.
// Ordinary maintenance must never replace it with an already-adopted backup.
function preservePreOwnerBackup(db: DatabaseSync, file: string): void {
  const target = `${file}.before-installed-read-v1.bak`;
  const staging = fs.mkdtempSync(path.join(path.dirname(file), '.installed-read-backup-'));
  try {
    const snapshot = path.join(staging, 'durable-state.sqlite');
    createSqliteBackup(db, file, { backupPath: snapshot, label: 'Durable state database' });
    const descriptor = fs.openSync(snapshot, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
    try { fs.fsyncSync(descriptor); } finally { fs.closeSync(descriptor); }
    // link is no-replace: a concurrent startup or a previous recovery cannot
    // overwrite the original unadopted snapshot and make it look fresh again.
    fs.linkSync(snapshot, target);
    const directory = fs.openSync(path.dirname(file), fs.constants.O_RDONLY | fs.constants.O_DIRECTORY);
    try { fs.fsyncSync(directory); } finally { fs.closeSync(directory); }
  } catch (cause) {
    throw Object.assign(new Error('Installed Work Read requires explicit state recovery.', { cause }), {
      code: 'INSTALLED_WORK_READ_RECOVERY_REQUIRED'
    });
  } finally {
    fs.rmSync(staging, { recursive: true, force: true });
  }
}

function initializeStateDatabase(
  config: StateDatabaseConfig = {}, retainOwnerView?: (db: DatabaseSync) => void,
  prepareOwner?: (db: DatabaseSync, context: StateOwnerStartupContext) => void
): DatabasePersistenceResult {
  const logical = stateDatabasePath(config);
  const file = writerFor(logical,config.requiredWorkWriterEpoch)?.databaseFile ?? logical;
  const validated = isSqliteValidationCurrent(file, STATE_VALIDATION_KEY);
  function openInitializedView(checkIntegrity: boolean, recovered = false): void {
    const db = openStateDatabase(config);
    if (!db) throw new Error('Durable state database could not be opened.');
    let handedOff = false;
    try {
      if (checkIntegrity) assertSqliteIntegrity(db, 'Durable state database');
      // Only the package-selected startup supplies this function. Ordinary
      // opens, maintenance, and unselected runtimes never adopt an owner.
      prepareOwner?.(db, {
        recovered,
        preserveBeforeOwnerAdoption() {
          if (recovered) throw Object.assign(new Error('Recovered state cannot acquire an owner implicitly.'), {
            code: 'INSTALLED_WORK_READ_RECOVERY_REQUIRED'
          });
          preservePreOwnerBackup(db, file);
        }
      });
      if (db.isTransaction) throw new Error('State owner preparation retained a transaction.');
      if (retainOwnerView) {
        // The normal setup connection has already established current WAL/SHM.
        // A new readonly open can leave clean-restart companions absent. Keep
        // this *same* handle query-only, outside a transaction, until drain.
        db.exec('PRAGMA query_only=ON');
        db.prepare("SELECT value FROM state_meta WHERE key='schema_version'").get();
        if (db.isTransaction) throw new Error('The initialized state view unexpectedly retained a transaction.');
        retainOwnerView(db);
        handedOff = true;
      }
    } finally {
      if (!handedOff) db.close();
    }
  }
  try {
    openInitializedView(!validated);
    if (!validated) {
      try { writeSqliteValidationStamp(file, STATE_VALIDATION_KEY); } catch {}
    }
    return { ok: true, recovered: false, path: logical };
  } catch (error) {
    if (selectedWorkWriter(path.dirname(logical)) || !isSqliteCorruptionError(error)) throw error;
    const recovery = restoreSqliteBackup(file, { label: 'Durable state database' });
    openInitializedView(true, true);
    try { writeSqliteValidationStamp(file, STATE_VALIDATION_KEY); } catch {}
    return { path: logical, ...recovery,
      backupPath:path.resolve(path.dirname(logical),path.basename(recovery.backupPath)),
      corruptPath:recovery.corruptPath ? path.resolve(path.dirname(logical),path.basename(recovery.corruptPath)) : '' };
  }
}

function maintainStateDatabase(config: StateDatabaseConfig = {}): DatabasePersistenceResult {
  const logical = stateDatabasePath(config);
  if (!fs.existsSync(logical)) return { ok: true, skipped: true, path: logical };
  const file = writerFor(logical,config.requiredWorkWriterEpoch)?.databaseFile ?? logical;
  const db = openStateConnection(config, {}, true);
  if (!db) return { ok: true, skipped: true, path: logical };
  let result: DatabasePersistenceResult;
  try {
    const checkpoint = checkpointSqlite(db, 'Durable state database');
    const integrity = assertSqliteIntegrity(db, 'Durable state database');
    const backup = createSqliteBackup(db, file, { label: 'Durable state database' });
    result = { ok: true, path: logical, checkpoint, integrity, backupPath:path.resolve(path.dirname(logical),path.basename(backup.path)) };
  } finally {
    db.close();
  }
  try { writeSqliteValidationStamp(file, STATE_VALIDATION_KEY); } catch {}
  return result;
}

function stateMetaValue(db: DatabaseSync, key: unknown, fallback: unknown = ''): unknown {
  const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(String(key)) as Record<string, unknown> | undefined;
  return row?.value ?? fallback;
}

function setStateMeta(db: DatabaseSync, key: unknown, value: unknown): void {
  db.prepare(`INSERT INTO state_meta(key,value) VALUES(?,?)
    ON CONFLICT(key) DO UPDATE SET value=excluded.value`).run(String(key), String(value));
}

export {
  initializeStateDatabase,
  maintainStateDatabase,
  openStateDatabase,
  retryStateDatabaseBusy,
  setStateMeta,
  stateDatabaseBackupPath,
  stateDatabasePath,
  stateMetaValue,
  withStateDatabase,
  withStateDatabaseAfterJournalReady
};

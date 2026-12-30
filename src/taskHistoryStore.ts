import * as path from 'node:path';
import { recordUnconfirmedWorkPrune, selectedWorkWriter } from './workWriterEpoch.ts';
import type { TaskActivityDto, TaskDto } from './contracts/tasks.ts';
import { DEFAULT_TASK_IDLE_MS, installedWorkObservationOf, prepareCommittedWorkScope } from './toolActivity.js';
import {
  completeProgress,
  normalizeTaskProgress,
  sanitizeActivityEventRecord,
  sanitizeDisplayText,
  sanitizeTaskRecord,
  sanitizeTaskRecordForProjection
} from './taskObservability.js';
import { bindDeferredWorkIntegrity } from './taskIntegrity.ts';
import { isTerminalTaskStatus } from './taskState.js';
import { canonicalTaskSnapshot, mergeTaskLifecycleSnapshots, reduceTaskLifecycleAuditEvent } from './taskLifecycle.js';
import { ensureActivityEventIdentity } from './taskEventIdentity.js';
import { DEFAULT_TASK_STALE_MS } from './taskTiming.js';
import { clamp, cleanTaskId, eventIdentityKey, eventTime, eventTimestampMs, isCurrentTaskEvent, timestampMs } from './taskEvents.js';
import {
  MAX_HISTORY_QUERY_SESSIONS,
  clearTaskHistory as clearStoredTaskHistory,
  commitInstalledReadWorkScopeTransaction,
  ensureCurrentHistory,
  findSessionsContaining,
  findConversationSessions,
  getTaskHistoryDir,
  listRecentSessionEventPage,
  listRecentSessionEvents,
  listSessionSummaries,
  listSessionSummaryPage,
  listSessions,
  pruneSessionsAsync,
  readCommittedTaskHistoryAuthority,
  readSession,
  readSessionForWrite, hasWorkHistoryWorkerRequests, withIdleTaskHistoryWorker,
  removeSession,
  removeWorkspaceSessions,
  writeSession,
  writeSessionAsync,
  type InstalledReadWorkScopeIntent,
  type InstalledReadWorkScopeAck,
  type EventPageCursor,
  type SessionPageCursor,
  type StoredTaskSession,
  type TaskHistoryConfig
} from './taskHistoryStorage.ts';
import { WRITE_CONFLICT, type TaskHistoryWriteFence } from './taskHistoryPersistence.ts';
import { OPERATION_IDS as OP } from './tools/operationIds.js';
import { queryTaskSignature, taskEpisodeMatch } from './context/taskEpisodeRelevance.js';

const STORE_VERSION = 3;
const MAX_SESSION_EVENTS = 200;
const TASK_HISTORY_FLUSH_MS = 75;
const TASK_HISTORY_PRUNE_DELAY_MS = 1500;
const activePrunes = new Set<Promise<void>>();
const TASK_HISTORY_RETRY_BASE_MS = 1000;
const TASK_HISTORY_RETRY_MAX_MS = 15_000;

type TaskRecord = TaskDto & Record<string, any>;
type TaskActivitySnapshot = Omit<Partial<TaskActivityDto>, 'tasks'> & {
  tasks?: Array<TaskDto | Record<string, any>>;
} & Record<string, any>;
type HistoryEvent = Record<string, any>;
type WorkflowReceipt = Record<string, any>;

interface PersistenceOptions {
  defer?: boolean;
  installedWorkObservation?: InstalledWorkObservation;
}

type InstalledWorkObservation = Readonly<{
  workId: string;
  principalFingerprint: string;
  workspace: string;
  clearRevision: number;
  terminal: boolean;
  planBefore?: string;
}>;

function installedObservationUnavailable(): Error {
  return Object.assign(new Error('The admitted Work changed before its activity could be observed.'), {
    code: WRITE_CONFLICT, retryable: false
  });
}

function checkInstalledWorkObservation(
  previous: { session: TaskRecord | StoredTaskSession | null; fence: TaskHistoryWriteFence },
  id: string,
  observation?: InstalledWorkObservation
): void {
  if (!observation) return;
  const { session } = previous;
  if (id !== observation.workId || previous.fence.clearRevision !== String(observation.clearRevision)
    || !session || session.id !== id || session.workspace !== observation.workspace
    || session.principalFingerprint !== observation.principalFingerprint) throw installedObservationUnavailable();
  if (observation.planBefore !== undefined
    && (isTerminalTaskStatus(session.status) || session.cancellationRequestedAt
      || JSON.stringify(session.plan || {revision:0, steps:[]}) !== observation.planBefore)) {
    throw installedObservationUnavailable();
  }
}

// Work checks its actor and original clear epoch for observation/delivery,
// never a Read action selector, capability or file path.
function readInstalledWorkObservation(config: TaskHistoryConfig, observation: InstalledWorkObservation): StoredTaskSession {
  const revision = String(observation.clearRevision);
  const session = readCommittedTaskHistoryAuthority(config, observation.workId, revision);
  checkInstalledWorkObservation({session,fence:{clearRevision:revision,stamp:null}}, observation.workId, observation);
  if (!session || isTerminalTaskStatus(session.status) !== observation.terminal
    || (!observation.terminal && session.cancellationRequestedAt)) throw installedObservationUnavailable();
  return session;
}

interface ReadSessionOptions {
  strict?: boolean;
  activeTaskIds?: Set<string> | string[];
  reconcileInactive?: boolean;
  persistReconciliation?: boolean;
}

interface ContinuityAuthorityOptions {
  principalFingerprint?: string;
  authorizedWorkspaces?: readonly string[];
}

interface ReadHistoryOptions extends ContinuityAuthorityOptions {
  limit?: number;
  summary?: boolean;
  maintain?: boolean;
  activeTaskIds?: Set<string> | string[];
}

interface TaskHistoryPageOptions {
  limit?: number;
  cursor?: SessionPageCursor | null;
  workspace?: unknown;
  activeTaskIds?: Set<string> | string[];
}

interface ActivityHistoryPageOptions {
  limit?: number;
  cursor?: EventPageCursor | null;
  taskId?: unknown;
}

interface EpisodeOptions extends ContinuityAuthorityOptions {
  excludeTaskId?: unknown;
  limit?: number;
}

interface ContinuityOptions extends ContinuityAuthorityOptions {
  excludeTaskId?: unknown;
  limit?: number;
}

interface PendingSession {
  directory: string;
  session: TaskRecord;
  writing: boolean;
  fence: TaskHistoryWriteFence;
  version: number;
  persistedVersion: number;
  retryCount: number;
  promise: Promise<boolean>;
}

interface PersistenceState {
  lastError: string;
  lastFailureAt: string | null;
  retryCount: number;
}

interface PersistenceSnapshot {
  healthy: boolean;
  pending: number;
  scheduledFlushes: number;
  retryCount: number;
  lastFailureAt: string | null;
  lastError: string;
}

const pendingSessions = new Map<string, PendingSession>();
const pendingFlushTimers = new Map<string, NodeJS.Timeout>();
const pendingPrunes = new Map<string, NodeJS.Timeout>();
const clearingDirectories = new Map<string, Promise<void>>();
let activityPersistenceBound = false;
let taskHistoryPersistenceState: PersistenceState = { lastError: '', lastFailureAt: null, retryCount: 0 };

function recordTaskHistoryEvent(config: TaskHistoryConfig, event: HistoryEvent, observation?: InstalledWorkObservation): TaskRecord | null {
  if (!isCurrentTaskEvent(event)) return null;
  ensureCurrentHistory(config);
  const directory = getTaskHistoryDir(config);
  const taskId = cleanTaskId(event.taskId);
  const previous = readWorkingSessionForWrite(directory, taskId);
  checkInstalledWorkObservation(previous, taskId, observation);
  const session = reduceTaskLifecycleAuditEvent(previous.session || emptySession(taskId), event, { eventsAlreadySanitized: true }) as TaskRecord;
  persistSession(directory, session, previous.fence);
  return publicSession(session);
}

function bindTaskHistoryActivityPersistence(
  onActivity: ((listener: (activity: TaskActivitySnapshot) => void) => unknown) | null | undefined,
  getConfig: (() => TaskHistoryConfig) | null | undefined
): void {
  if (activityPersistenceBound || typeof onActivity !== 'function' || typeof getConfig !== 'function') return;
  activityPersistenceBound = true;
  onActivity((activity: TaskActivitySnapshot) => {
    if (activity?.phase === 'progress') return;
    try {
      recordTaskActivityEvent(getConfig(), activity, {
        defer:true, installedWorkObservation:installedWorkObservationOf(activity)
      });
    } catch (error) {
      if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] live task history stage:', error);
    }
  });
}

function recordTaskActivityEvent(config: TaskHistoryConfig, activity: TaskActivitySnapshot = {}, options: PersistenceOptions = {}): TaskRecord | null {
  const task = activity.task && typeof activity.task === 'object' ? activity.task as TaskRecord : null;
  const taskId = cleanTaskId(task?.taskId || task?.id || activity.taskId);
  if (!taskId) return null;
  ensureCurrentHistory(config);
  const directory = getTaskHistoryDir(config);
  const previous = readWorkingSessionForWrite(directory, taskId);
  checkInstalledWorkObservation(previous, taskId, options.installedWorkObservation);
  const existing = previous.session || emptySession(taskId);
  const event = activity.activityEvent && typeof activity.activityEvent === 'object' ? activity.activityEvent as HistoryEvent : null;
  const live = canonicalTaskSnapshot({
    ...task,
    id: taskId,
    taskId,
    sessionId: task?.sessionId || taskId,
    workspace: task?.workspace || activity.workspace || existing.workspace || '',
    lastTool: task?.lastTool || task?.tool || activity.tool || existing.lastTool || '',
    operation: task?.operation || task?.lastOperation || activity.operation || existing.operation || '',
    currentActivity: task?.currentActivity || event?.summary || existing.currentActivity || '',
    events: upsertActivityEvent(existing.events || [], event)
  }, { eventsAlreadySanitized: true }) as TaskRecord;
  const session = mergeTaskLifecycleSnapshots(existing, live, { eventsAlreadySanitized: true }) as TaskRecord;
  persistSession(directory, session, previous.fence, options);
  return publicSession(session);
}

function recordWorkflowEvidence(config: TaskHistoryConfig, taskId: unknown, receipt: WorkflowReceipt, options: PersistenceOptions = {}): WorkflowReceipt | null {
  const recorded = recordWorkflowEvidenceBatch(config, taskId, [receipt], options);
  return recorded.length ? receipt : null;
}

function recordWorkflowEvidenceBatch(
  config: TaskHistoryConfig,
  taskId: unknown,
  receipts: WorkflowReceipt[],
  options: PersistenceOptions = {}
): WorkflowReceipt[] {
  const id = cleanTaskId(taskId);
  const validReceipts = (Array.isArray(receipts) ? receipts : [])
    .filter((receipt: WorkflowReceipt) => receipt && typeof receipt === 'object');
  if (!id || !validReceipts.length) return [];
  ensureCurrentHistory(config);
  const directory = getTaskHistoryDir(config);
  const { session, fence } = readWorkingSessionForWrite(directory, id);
  if (!session) return [];
  const evidence = [...(Array.isArray(session.workflowEvidence) ? session.workflowEvidence : []), ...validReceipts].slice(-100);
  const next = { ...session, workflowEvidence: evidence } as TaskRecord;
  persistSession(directory, next, fence, options);
  return validReceipts;
}

function recordTaskBackgroundOperation(config: TaskHistoryConfig, taskId: unknown, operation: unknown, options: PersistenceOptions = {}): Record<string, any> | null {
  const id = cleanTaskId(taskId);
  if (!id) return null;
  ensureCurrentHistory(config);
  const directory = getTaskHistoryDir(config);
  const { session, fence } = readWorkingSessionForWrite(directory, id);
  if (!session) return null;
  const next = { ...session } as TaskRecord;
  if (operation && typeof operation === 'object') {
    const record = operation as Record<string, any>;
    const operations = taskBackgroundOperations(session);
    const merged = [...operations.filter(item => item.operationId !== record.operationId), record];
    const retainedIds = new Set(merged.filter(item => item.status !== 'running').slice(-100).map(item => item.operationId));
    next.backgroundOperations = merged.filter(item => item.status === 'running' || retainedIds.has(item.operationId));
    next.backgroundOperation = record;
  } else {
    delete next.backgroundOperation;
    delete next.backgroundOperations;
  }
  persistSession(directory, next, fence, options);
  return (sanitizeTaskRecord({ status: 'planning', backgroundOperation: next.backgroundOperation }) as TaskRecord | null)?.backgroundOperation || null;
}

function readTaskBackgroundOperation(config: TaskHistoryConfig, taskId: unknown): Record<string, any> | null {
  const id = cleanTaskId(taskId);
  if (!id) return null;
  try {
    ensureCurrentHistory(config);
    const operation = readWorkingSession(getTaskHistoryDir(config), id)?.backgroundOperation;
    return (sanitizeTaskRecord({ status: 'planning', backgroundOperation: operation }) as TaskRecord | null)?.backgroundOperation || null;
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] task background operation read:', error);
    return null;
  }
}

// Execution recovery updates only the exact operation. Losing a handler does
// not complete/cancel its task or invent a command exit code.
async function reconcileTaskExecutionHistory(config: TaskHistoryConfig, taskId: string, operationId: string,
  observation: { status: string; reason: string }): Promise<void> {
  if (!cleanTaskId(taskId) || !operationId) return;
  return withTaskHistoryPersistenceBarrier(config, taskId, () => {
    ensureCurrentHistory(config);
    const directory = getTaskHistoryDir(config);
    const { session, fence } = readWorkingSessionForWrite(directory, taskId);
    if (!session) return;
    const stopped = observation.status === 'stopped';
    const status = stopped ? 'interrupted' : observation.status === 'running' ? 'running' : 'unknown';
    const summary = stopped ? 'Execution stopped after a runtime interruption. The original command result is unknown.'
      : observation.status === 'running' ? 'The original execution is still running; Rel.AI has reconnected its monitoring.'
        : `Execution state could not be verified: ${observation.reason}`;
    let changed = false;
    const events = (session.events || []).map((event: HistoryEvent) => {
      if ((event.eventId || event.tool?.invocationId) !== operationId || ['succeeded', 'failed', 'cancelled', 'interrupted'].includes(event.status)) return event;
      if (event.status === status && event.summary === summary) return event;
      changed = true;
      return { ...event, status, title: stopped ? 'Execution interrupted' : status === 'unknown' ? 'Execution state unknown' : event.title,
        summary, metadata: { ...event.metadata, executionRecovery: observation } };
    });
    const operations = taskBackgroundOperations(session).map(operation => {
      if (operation.operationId !== operationId || !['running', 'interrupted'].includes(operation.status)) return operation;
      const nextStatus = stopped ? 'interrupted' : 'running';
      if (operation.status === nextStatus && operation.executionRecovery?.status === observation.status
        && operation.executionRecovery?.reason === observation.reason) return operation;
      changed = true;
      return { ...operation, status: nextStatus, executionRecovery: observation,
        ...(stopped ? { error: summary, completedAt: new Date().toISOString(), revision: Number(operation.revision || 0) + 1 } : {}) };
    });
    if (!changed) return;
    const next = { ...session, events, backgroundOperations: operations } as TaskRecord;
    if (session.backgroundOperation) next.backgroundOperation = operations.find(operation => operation.operationId === session.backgroundOperation.operationId) || session.backgroundOperation;
    if (stopped) next.currentOperations = (session.currentOperations || []).filter((operation: HistoryEvent) => (operation.id || operation.operationId) !== operationId);
    persistSession(directory, next, fence);
  });
}

function taskBackgroundOperations(session: TaskRecord): Record<string, any>[] {
  if (Array.isArray(session.backgroundOperations)) return session.backgroundOperations;
  return session.backgroundOperation ? [session.backgroundOperation] : [];
}

function readTaskBackgroundOperations(config: TaskHistoryConfig, taskId: unknown): Record<string, any>[] {
  const id = cleanTaskId(taskId);
  if (!id) return [];
  ensureCurrentHistory(config);
  const session = readWorkingSession(getTaskHistoryDir(config), id);
  return session ? taskBackgroundOperations(session) : [];
}

function readRecentWorkflowEvidence(config: TaskHistoryConfig, taskId: unknown, limit = 50): WorkflowReceipt[] {
  const id = cleanTaskId(taskId);
  if (!id) return [];
  try {
    ensureCurrentHistory(config);
    const session = readWorkingSession(getTaskHistoryDir(config), id);
    const durableEvidence = Array.isArray(session?.workflowEvidence) ? session.workflowEvidence : [];
    return durableEvidence
      .slice(-clamp(limit, 1, 100))
      .map((item: WorkflowReceipt) => ({ ...item }));
  } catch {
    return [];
  }
}

function readTaskHistorySession(config: TaskHistoryConfig, taskId: unknown, options: ReadSessionOptions = {}): TaskRecord | null {
  const session = readTaskHistorySessionRecord(config, taskId, options);
  return session ? publicSession(session) : null;
}

function readTaskHistorySessionRecord(config: TaskHistoryConfig, taskId: unknown, options: ReadSessionOptions = {}): TaskRecord | null {
  const id = cleanTaskId(taskId);
  if (!id) return null;
  try {
    ensureCurrentHistory(config);
    const directory = getTaskHistoryDir(config);
    const writable = options.reconcileInactive === true && options.persistReconciliation !== false
      ? readWorkingSessionForWrite(directory, id) : null;
    const session = writable ? writable.session : readWorkingSession(directory, id, options.strict === true);
    if (!session) return null;
    const activeIds = activeTaskIdSet(options.activeTaskIds);
    const reconciled = options.reconcileInactive === true
      ? reconcileInactiveStoredSession(session, activeIds)
      : session;
    if (reconciled !== session && writable) persistSession(directory, reconciled, writable.fence, { defer: true });
    return sanitizeTaskRecord(reconciled) as TaskRecord;
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] task history session read:', error);
    if (options.strict === true) throw error;
    return null;
  }
}

function readTaskHistory(config: TaskHistoryConfig, activity: TaskActivitySnapshot = {}, options: ReadHistoryOptions = {}): TaskRecord[] {
  const limit = clamp(options.limit || 100, 1, MAX_HISTORY_QUERY_SESSIONS);
  const active = (Array.isArray(activity?.tasks) ? activity.tasks : [])
    .map((task: TaskDto | Record<string, any>) => canonicalTaskSnapshot(task, { eventsAlreadySanitized: true }) as TaskRecord)
    .slice(0, MAX_HISTORY_QUERY_SESSIONS);
  const activeIds = activeTaskIdSet(options.activeTaskIds);
  for (const session of active) {
    if (session.status !== 'inactive' && session.id) activeIds.add(session.id);
  }
  const maintain = options.maintain !== false;
  const storedLimit = Math.min(MAX_HISTORY_QUERY_SESSIONS, Math.max(limit, active.length));
  const directory = getTaskHistoryDir(config);
  let persisted: TaskRecord[] = [];
  try {
    ensureCurrentHistory(config);
    const storedSessions = clearingDirectories.has(directory) ? [] : options.summary === true
      ? listSessionSummaries(directory, storedLimit)
      : listSessions(directory, storedLimit);
    persisted = storedSessions.map((session: StoredTaskSession) => {
      const pending = readPendingSession(directory, session.id);
      const needsFullRecord = options.summary === true
        && maintain
        && !pending
        && session.status !== 'inactive'
        && !isTerminalTaskStatus(session.status);
      const current = pending || (needsFullRecord ? readSession(directory, session.id) : null) || session as TaskRecord;
      const noise = isStoredSessionNoise(current, activeIds);
      const reconciled = reconcileInactiveStoredSession(current, activeIds);
      if (maintain && (noise || reconciled !== current)) {
        // List/index rows are not a write fence. Re-read and re-evaluate
        // before making a maintenance change to an actual durable session.
        const writable = readWorkingSessionForWrite(directory, current.id);
        if (!writable.session) return null;
        if (isStoredSessionNoise(writable.session, activeIds)) {
          discardStoredSession(directory, current.id, writable.fence);
          return null;
        }
        const observed = reconcileInactiveStoredSession(writable.session, activeIds);
        if (observed !== writable.session) persistSession(directory, observed, writable.fence, { defer: true });
        return observed;
      }
      return noise ? null : reconciled;
    }).filter((session: TaskRecord | null): session is TaskRecord => Boolean(session));
    const persistedIds = new Set(persisted.map((session: TaskRecord) => session.id));
    for (const session of pendingSessionsForDirectory(directory)) {
      if (!persistedIds.has(session.id) && !isStoredSessionNoise(session, activeIds)) persisted.push(session);
    }
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] session history read:', error);
  }
  const byId = new Map<string, TaskRecord>(persisted.map((session: TaskRecord) => [session.id, session]));
  for (const task of active) {
    const existing = byId.get(task.id);
    if (existing && task.status === 'inactive') continue;
    byId.set(task.id, existing ? mergeTaskLifecycleSnapshots(existing, task, { eventsAlreadySanitized: true }) as TaskRecord : task);
  }
  return [...byId.values()]
    .filter(session => continuitySessionVisible(session, options))
    .sort((left, right) => eventTime(right) - eventTime(left))
    .slice(0, limit)
    .map(publicSession);
}

function readRecentTaskHistoryEvents(config: TaskHistoryConfig, limit = 200): HistoryEvent[] {
  try {
    const directory = getTaskHistoryDir(config);
    if (clearingDirectories.has(directory)) return [];
    return listRecentSessionEvents(directory, clamp(limit || 200, 1, 1000))
      .map((event: HistoryEvent) => sanitizeActivityEventRecord(event) as HistoryEvent)
      .filter((event: HistoryEvent | null): event is HistoryEvent => Boolean(event));
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] recent task history event read:', error);
    return [];
  }
}

function readTaskHistoryPage(config: TaskHistoryConfig, options: TaskHistoryPageOptions = {}): { tasks: TaskRecord[]; cursor: SessionPageCursor | null; hasMore: boolean } {
  try {
    const directory = getTaskHistoryDir(config);
    if (clearingDirectories.has(directory)) return { tasks: [], cursor: null, hasMore: false };
    ensureCurrentHistory(config);
    const activeIds = activeTaskIdSet(options.activeTaskIds);
    const page = listSessionSummaryPage(directory, {
      limit: clamp(options.limit || 100, 1, 500),
      cursor: options.cursor || null,
      workspace: String(options.workspace || '').trim()
    });
    const tasks = page.items.map((summary: StoredTaskSession) => {
      const currentSummary = canonicalTaskSnapshot(summary, { eventsAlreadySanitized: true }) as TaskRecord;
      const needsFullRecord = currentSummary.status !== 'inactive' && !isTerminalTaskStatus(currentSummary.status);
      const writable = needsFullRecord ? readWorkingSessionForWrite(directory, currentSummary.id) : null;
      const current = writable?.session || currentSummary;
      const reconciled = reconcileInactiveStoredSession(current, activeIds);
      if (reconciled !== current && writable?.session) persistSession(directory, reconciled, writable.fence, { defer: true });
      return publicSession(canonicalTaskSnapshot(reconciled, { eventsAlreadySanitized: true }) as TaskRecord);
    });
    return {
      tasks,
      cursor: page.cursor,
      hasMore: page.hasMore
    };
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] task history page read:', error);
    return { tasks: [], cursor: null, hasMore: false };
  }
}

function readRecentTaskHistoryEventsPage(config: TaskHistoryConfig, options: ActivityHistoryPageOptions = {}): { entries: HistoryEvent[]; cursor: EventPageCursor | null; hasMore: boolean; totalCount?: number } {
  try {
    const directory = getTaskHistoryDir(config);
    if (clearingDirectories.has(directory)) return { entries: [], cursor: null, hasMore: false };
    const page = listRecentSessionEventPage(directory, {
      limit: clamp(options.limit || 500, 1, 500),
      cursor: options.cursor || null,
      taskId: cleanTaskId(options.taskId)
    });
    return {
      entries: page.items
        .map((event: HistoryEvent) => sanitizeActivityEventRecord(event) as HistoryEvent)
        .filter((event: HistoryEvent | null): event is HistoryEvent => Boolean(event)),
      cursor: page.cursor,
      hasMore: page.hasMore,
      ...(page.totalCount !== undefined ? { totalCount: page.totalCount } : {})
    };
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] task history event page read:', error);
    return { entries: [], cursor: null, hasMore: false };
  }
}

function readRelevantTaskEpisodes(config: TaskHistoryConfig, workspace: unknown, query: unknown, options: EpisodeOptions = {}): Record<string, any>[] {
  const workspaceAlias = String((workspace as Record<string, any>)?.alias || workspace || '').trim();
  if (!workspaceAlias || !String(query || '').trim()) return [];
  const excludeTaskId = cleanTaskId(options.excludeTaskId);
  const limit = clamp(options.limit || 3, 1, 5);
  return retrievalCandidateSessions(config, workspaceAlias, query, options)
    .filter((session: TaskRecord) => String(session.workspace || '') === workspaceAlias)
    .filter((session: TaskRecord) => !excludeTaskId || cleanTaskId(session.id) !== excludeTaskId)
    .filter((session: TaskRecord) => session.status === 'completed' && session.completionKnown === true)
    .map((session: TaskRecord, index: number) => ({ session, index, match: taskEpisodeMatch(session, query) }))
    .filter((item): item is { session: TaskRecord; index: number; match: NonNullable<ReturnType<typeof taskEpisodeMatch>> } => Boolean(item.match))
    .sort((left, right) => right.match.score - left.match.score || left.index - right.index)
    .slice(0, limit)
    .map(item => compactTaskEpisode(item.session, item.match));
}

function readCrossWorkspaceTaskEpisodes(config: TaskHistoryConfig, workspace: unknown, query: unknown, options: EpisodeOptions = {}): Record<string, any>[] {
  const workspaceAlias = String((workspace as Record<string, any>)?.alias || workspace || '').trim();
  if (!String(query || '').trim()) return [];
  const excludeTaskId = cleanTaskId(options.excludeTaskId);
  const limit = clamp(options.limit || 2, 1, 4);
  return retrievalCandidateSessions(config, workspaceAlias, query, { ...options, portable: true })
    .filter((session: TaskRecord) => !workspaceAlias || String(session.workspace || '') !== workspaceAlias)
    .filter((session: TaskRecord) => !excludeTaskId || cleanTaskId(session.id) !== excludeTaskId)
    .filter((session: TaskRecord) => session.status === 'completed' && session.completionKnown === true)
    .map((session: TaskRecord, index: number) => ({ session, index, match: taskEpisodeMatch(session, query, { portable: true }) }))
    .filter((item): item is { session: TaskRecord; index: number; match: NonNullable<ReturnType<typeof taskEpisodeMatch>> } => Boolean(item.match))
    .sort((left, right) => right.match.score - left.match.score || left.index - right.index)
    .slice(0, limit)
    .map(item => compactPortableTaskEpisode(item.session, item.match));
}

function findTaskReuseCandidates(config: TaskHistoryConfig, workspaceAlias: unknown, conversationId: unknown, limit = 24): TaskRecord[] {
  const workspace = String(workspaceAlias || '').trim();
  const conversation = String(conversationId || '').trim();
  if (!workspace || !conversation) return [];
  try {
    const directory = getTaskHistoryDir(config);
    const sessions = clearingDirectories.has(directory)
      ? pendingSessionsForDirectory(directory)
        .filter(session => String(session.workspace || '') === workspace && String(session.correlation?.conversationId || '') === conversation)
        .slice(0, clamp(limit || 24, 1, 50))
      : findConversationSessions(directory, workspace, conversation, clamp(limit || 24, 1, 50));
    return (Array.isArray(sessions) ? sessions : [])
      .filter(session => Boolean(session?.id))
      .map(session => readWorkingSession(directory, String(session.id)) || session) as TaskRecord[];
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] task reuse candidate search:', error);
    return [];
  }
}

function continuitySessionVisible(session: TaskRecord, options: ContinuityAuthorityOptions): boolean {
  if (options.principalFingerprint !== undefined
    && (!options.principalFingerprint || String(session.principalFingerprint || '') !== options.principalFingerprint)) return false;
  const workspace = String(session.workspace || '').trim();
  return options.authorizedWorkspaces === undefined || !workspace || options.authorizedWorkspaces.includes(workspace);
}

function retrievalCandidateSessions(config: TaskHistoryConfig, workspaceAlias: string, query: unknown, options: ContinuityAuthorityOptions & { portable?: boolean } = {}): TaskRecord[] {
  if (clearingDirectories.has(getTaskHistoryDir(config))) return readTaskHistory(config, {}, { ...options, maintain: false, limit: MAX_HISTORY_QUERY_SESSIONS, summary: true });
  const signature = queryTaskSignature(query);
  const exactNeedles = uniqueStrings([...signature.identifiers, ...signature.paths, ...signature.pathScopes])
    .filter(value => value.length >= 4)
    .slice(0, 12);
  if (!exactNeedles.length) return readTaskHistory(config, {}, { ...options, maintain: false, limit: MAX_HISTORY_QUERY_SESSIONS, summary: true });
  const exactLimit = Math.min(MAX_HISTORY_QUERY_SESSIONS, Math.max(24, exactNeedles.length * 8));
  let exact: StoredTaskSession[] = [];
  try {
    exact = findSessionsContaining(getTaskHistoryDir(config), exactNeedles, {
      limit: exactLimit,
      ...(options.portable === true
        ? (workspaceAlias ? { excludeWorkspace: workspaceAlias } : {})
        : { workspace: workspaceAlias })
    });
  } catch (error) {
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] task episode candidate search:', error);
    exact = [];
  }
  const recent = readTaskHistory(config, {}, { ...options, maintain: false, limit: 100, summary: true });
  const byId = new Map(recent.map(session => [session.id, session]));
  for (const session of exact) {
    const record = session as TaskRecord;
    if (record?.id && continuitySessionVisible(record, options)) byId.set(record.id, publicSession(record));
  }
  return [...byId.values()];
}

function readConversationContinuity(config: TaskHistoryConfig, conversationId: unknown, options: ContinuityOptions = {}): Record<string, any>[] {
  const id = String(conversationId || '').trim();
  if (!id) return [];
  const excludeTaskId = cleanTaskId(options.excludeTaskId);
  const limit = clamp(options.limit || 3, 1, 5);
  let candidates: TaskRecord[] | null = null;
  if (id.length >= 4 && !clearingDirectories.has(getTaskHistoryDir(config))) {
    try {
      const exact = findSessionsContaining(getTaskHistoryDir(config), [id], { limit: 20 });
      candidates = (Array.isArray(exact) ? exact : [])
        .filter(session => continuitySessionVisible(session as TaskRecord, options))
        .map(session => publicSession(session as TaskRecord))
        .filter(session => Boolean(session?.id));
    } catch (error) {
      if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] conversation continuity search:', error);
      candidates = null;
    }
  }
  if (!candidates) {
    try {
      candidates = readTaskHistory(config, {}, { ...options, maintain: false, limit: 100, summary: true });
    } catch {
      return [];
    }
  }
  return candidates
    .filter((session: TaskRecord) => String(session?.correlation?.conversationId || '') === id)
    .filter((session: TaskRecord) => !excludeTaskId || cleanTaskId(session.id) !== excludeTaskId)
    .filter((session: TaskRecord) => session.status === 'completed' && session.completionKnown === true)
    .slice(0, limit)
    .map((session: TaskRecord) => compactPortableTaskEpisode(session));
}

function compactTaskEpisode(session: TaskRecord, match: { confidence: number; strength: string; reasons: string[] } | null = null): Record<string, any> {
  const changes = uniqueStrings(session.changedFiles).slice(0, 6).map(file => compactText(file, 160));
  const goal = compactText(session.objective || session.title, 300);
  const outcome = compactText(session.resultSummary || session.summary, 600);
  return {
    ...(goal ? { goal } : {}),
    ...(outcome ? { outcome } : {}),
    ...(changes.length ? { changes } : {}),
    ...(String(session.validation || '').trim() ? { validation: String(session.validation).trim() } : {}),
    ...(match ? { confidence: match.confidence, matchStrength: match.strength, matchReasons: match.reasons } : {})
  };
}

function compactPortableTaskEpisode(session: TaskRecord, match: { confidence: number; strength: string; reasons: string[] } | null = null): Record<string, any> {
  const goal = compactText(session.objective || session.title, 260);
  const outcome = compactText(session.resultSummary || session.summary, 520);
  const validation = String(session.validation || '').trim();
  return {
    ...(goal ? { goal } : {}),
    ...(outcome ? { outcome } : {}),
    ...(validation ? { validation } : {}),
    ...(match ? { confidence: match.confidence, matchStrength: match.strength, matchReasons: match.reasons } : {})
  };
}

function uniqueStrings(values: unknown): string[] {
  return [...new Set((Array.isArray(values) ? values : []).map(value => String(value || '').trim()).filter(Boolean))];
}

function compactText(value: unknown, limit: number): string {
  const text = String(value || '').trim();
  return text.length > limit ? `${text.slice(0, Math.max(0, limit - 1)).trimEnd()}…` : text;
}

function hasExplicitCompletionEvidence(session: TaskRecord = emptySession('')): boolean {
  if (session.completionKnown === true || String(session.endReason || '') === 'explicit_completion') return true;
  return (Array.isArray(session.events) ? session.events : []).some((event: HistoryEvent) => {
    if (event?.completionKnown === true || String(event?.endReason || '') === 'explicit_completion') return true;
    return event?.tool === OP.WORK_FINISH && event?.completionKnown !== false && event?.ok !== false && !['failed', 'cancelled'].includes(String(event?.status || '').toLowerCase());
  });
}

function recoverCompletedSession(session: TaskRecord, options: { endReason?: string; completionSource?: string } = {}): TaskRecord {
  const completedMs = storedSessionActivityMs(session) || timestampMs(session?.updatedAt) || Date.now();
  const completedAt = new Date(completedMs).toISOString();
  return {
    ...session,
    state: 'ended',
    status: 'completed',
    completionKnown: true,
    endReason: String(session.endReason || '') || options.endReason || 'explicit_completion',
    completionSource: String(session.completionSource || '') || options.completionSource || '',
    progress: completeProgress(session.progress?.label || 'Complete'),
    currentStage: 'Completed',
    activeCalls: 0,
    currentOperations: [],
    inactiveAt: null,
    endedAt: session.endedAt || completedAt,
    completedAt: session.completedAt || completedAt,
    updatedAt: session.updatedAt || completedAt
  } as TaskRecord;
}

function isStoredSessionNoise(session: TaskRecord, activeIds: Set<string>, timestamp = Date.now()): boolean {
  if (!session?.id || activeIds.has(session.id) || isTerminalTaskStatus(session.status)) return false;
  if (session.completionKnown === true || Number(session.changedFileCount || 0) > 0 || Number(session.activeCalls || 0) > 0) return false;
  const events = Array.isArray(session.events) ? session.events : [];
  if (events.length !== 1 || String(events[0]?.tool || '') !== OP.WORK_BEGIN) return false;
  const lastActivityMs = storedSessionActivityMs(session);
  return Boolean(lastActivityMs && timestamp - lastActivityMs >= DEFAULT_TASK_STALE_MS);
}

function discardStoredSession(directory: string, id: string, fence: TaskHistoryWriteFence): void {
  // Deleting even one row advances the shared clear revision. Do not
  // invalidate already accepted writes merely to clean up a maintained list.
  // A later maintained read rechecks the noise predicate and its write fence.
  for (const pending of pendingSessions.values()) {
    if (pending.directory === directory) return;
  }
  removeSession(directory, id, fence);
  clearPendingDirectoryFlush(directory);
}

function reconcileInactiveStoredSession(session: TaskRecord, activeIds: Set<string>, timestamp = Date.now()): TaskRecord {
  if (!session?.id) return session;
  if (!isTerminalTaskStatus(session.status) && hasExplicitCompletionEvidence(session)) {
    return recoverCompletedSession(session, { endReason: 'explicit_completion', completionSource: session.completionSource || 'relai_work:finish' });
  }
  if (isTerminalTaskStatus(session.status) || session.status === 'inactive') return session;
  if (activeIds.has(session.id)) return session;
  const lastActivityMs = storedSessionActivityMs(session);
  if (!lastActivityMs || timestamp - lastActivityMs < DEFAULT_TASK_IDLE_MS) return session;
  const inactiveMs = lastActivityMs + DEFAULT_TASK_IDLE_MS;
  const inactiveAt = new Date(inactiveMs).toISOString();
  return {
    ...session,
    state: 'inactive',
    status: 'inactive',
    resumeStatus: session.resumeStatus || session.status,
    progress: normalizeTaskProgress(session.progress || { mode: 'indeterminate', label: 'Ready to resume' }, 'inactive'),
    currentStage: 'Inactive',
    completionKnown: false,
    endReason: '',
    terminalReason: '',
    activeCalls: 0,
    currentOperations: [],
    updatedAt: inactiveAt,
    inactiveAt,
    lastActivityAt: lastActivityMs,
    endedAt: null,
    completedAt: null,
    cancelledAt: null
  } as TaskRecord;
}

function activeTaskIdSet(value: Set<string> | string[] | undefined): Set<string> {
  return new Set((value instanceof Set ? [...value] : Array.isArray(value) ? value : [])
    .map(item => String(item || '').trim())
    .filter(Boolean));
}

function storedSessionActivityMs(session: TaskRecord): number {
  const eventTimes = Array.isArray(session?.events)
    ? session.events.flatMap((event: HistoryEvent) => [
        timestampMs(event?.completedAt),
        timestampMs(event?.timestamp),
        timestampMs(event?.ts),
        timestampMs(event?.startedAt)
      ])
    : [];
  return Math.max(
    0,
    timestampMs(session?.lastActivityAt),
    timestampMs(session?.updatedAt),
    timestampMs(session?.endedAt),
    timestampMs(session?.completedAt),
    ...eventTimes
  );
}

function upsertActivityEvent(events: HistoryEvent[], event: HistoryEvent | null): HistoryEvent[] {
  if (!event) return [...events].slice(-MAX_SESSION_EVENTS);
  event = ensureActivityEventIdentity(event) as HistoryEvent;
  const next = [...events];
  const eventId = eventIdentityKey(event);
  const index = next.findIndex((item: HistoryEvent) => eventIdentityKey(item) === eventId);
  const sanitized = sanitizeActivityEventRecord(event) as HistoryEvent;
  if (index >= 0) next[index] = { ...next[index], ...sanitized };
  else next.push(sanitized);
  return next.sort((left: HistoryEvent, right: HistoryEvent) => Number(left?.sequence || 0) - Number(right?.sequence || 0) || eventTimestampMs(left) - eventTimestampMs(right)).slice(-MAX_SESSION_EVENTS);
}

function historicalTitle(session: TaskRecord): string {
  const operation = String(session?.operation || '').trim();
  if (operation && !/^(task|request|tool call|mcp operation)$/i.test(operation)) return operation;
  const workspace = String(session?.workspace || '').trim();
  return workspace ? `Historical task in ${workspace}` : 'Historical Rel.AI task';
}

function publicSession(session: TaskRecord): TaskRecord {
  if (!session || typeof session !== 'object') return session;
  // Stored and live sessions have already crossed the canonical sanitizer
  // boundary. Reusing their bounded event array avoids rescanning up to 200
  // events for every public projection while retaining the projection's
  // durable-field redaction.
  const { version: _version, principalFingerprint: _principalFingerprint, ...value } = sanitizeTaskRecordForProjection(session, { eventsAlreadySanitized: true }) as TaskRecord;
  const terminal = isTerminalTaskStatus(value.status);
  const publicStatus = value.status;
  return {
    ...value,
    status: publicStatus,
    taskId: value.taskId || value.id,
    sessionId: value.sessionId || value.id,
    title: value.title || historicalTitle(value),
    progress: value.progress || (value.status === 'completed' ? completeProgress() : { mode: 'indeterminate', label: 'Progress unavailable' }),
    toolCallCount: Number(value.toolCallCount ?? value.calls ?? 0),
    successfulToolCallCount: Number(value.successfulToolCallCount ?? Math.max(0, Number(value.calls || 0) - Number(value.failures || 0))),
    failedToolCallCount: Number(value.failedToolCallCount ?? value.failures ?? 0),
    activeCalls: terminal || publicStatus === 'inactive' || publicStatus === 'blocked' ? 0 : Number(value.activeCalls || 0),
    currentOperations: terminal || publicStatus === 'inactive' || publicStatus === 'blocked' ? [] : Array.isArray(value.currentOperations) ? value.currentOperations : [],
    currentStage: value.currentStage || '',
    currentActivity: value.currentActivity || value.operation || ''
  } as TaskRecord;
}

function pendingSessionKey(directory: string, id: string): string {
  return `${directory}\u0000${id}`;
}

function readPendingSession(directory: string, id: string): TaskRecord | null {
  return pendingSessions.get(pendingSessionKey(directory, id))?.session || null;
}

function readWorkingSession(directory: string, id: string, strict = false): TaskRecord | null {
  return readPendingSession(directory, id) || (clearingDirectories.has(directory) ? null : readSession(directory, id, { strict }) as TaskRecord | null);
}

function readWorkingSessionForWrite(directory: string, id: string): { session: TaskRecord | null; fence: TaskHistoryWriteFence } {
  const pending = pendingSessions.get(pendingSessionKey(directory, id));
  if (pending) return { session: pending.session, fence: pending.fence };
  const clearing = clearingDirectories.has(directory);
  const observed = readSessionForWrite(directory, id, clearing);
  return { session: clearing ? null : observed.session as TaskRecord | null, fence: observed.fence };
}

function pendingSessionEntriesForDirectory(directory: string): Array<[string, PendingSession]> {
  const prefix = `${directory}\u0000`;
  return [...pendingSessions.entries()].filter(([key]) => key.startsWith(prefix));
}

function pendingSessionsForDirectory(directory: string): TaskRecord[] {
  return pendingSessionEntriesForDirectory(directory)
    .map(([, entry]) => entry.session)
    .filter(Boolean);
}

function persistSession(
  directory: string, session: TaskRecord, fence: TaskHistoryWriteFence, options: PersistenceOptions = {}
): void {
  if (!session?.id) return;
  // Deferred snapshots can be accepted without another SQLite open.
  selectedWorkWriter(path.dirname(path.resolve(directory)));
  const key = pendingSessionKey(directory, session.id);
  if (options.defer !== true && !clearingDirectories.has(directory)) {
    const pending = pendingSessions.get(key);
    if (pending?.writing) {
      pending.session = session;
      pending.version += 1;
      schedulePendingDirectoryFlush(directory, 0);
      return;
    }
    try {
      writeSession(directory, session, fence);
    } catch (error) {
      recordTaskHistoryPersistenceFailure(error, 1);
      throw error;
    }
    // Retire previously accepted deferred history only after its replacement commits.
    pendingSessions.delete(key);
    if (!pendingSessionEntriesForDirectory(directory).length) clearPendingDirectoryFlush(directory);
    recordTaskHistoryPersistenceSuccess();
    scheduleTaskHistoryPrune(directory);
    return;
  }

  let pending = pendingSessions.get(key);
  if (!pending) {
    pending = { directory, session, fence, writing: false, version: 0, persistedVersion: 0, retryCount: 0, promise: Promise.resolve(true) };
    pendingSessions.set(key, pending);
  }
  pending.session = session;
  pending.version += 1;
  schedulePendingDirectoryFlush(directory);
}

async function commitInstalledReadWorkScope(
  config: TaskHistoryConfig, intent: InstalledReadWorkScopeIntent,
  options: { signal?: AbortSignal; deadlineAtMs?: number } = {}
): Promise<InstalledReadWorkScopeAck> {
  return withTaskHistoryPersistenceBarrier(config, intent.workId, () => {
    let adopt = () => {};
    const ack = commitInstalledReadWorkScopeTransaction(config, intent, (db, previous, next) => {
      adopt = prepareCommittedWorkScope(previous, next);
      if (!previous.workspace && intent.targetAlias) bindDeferredWorkIntegrity(db, config, previous.id, intent.targetAlias);
    });
    adopt();
    return ack;
  }, options);
}

/**
 * Wait for this task's queued snapshots, then admit synchronously in the same
 * turn that observes no writer. A separate await-then-admit pair would reopen
 * the race with another request beginning a worker write.
 */
async function withTaskHistoryPersistenceBarrier<T>(
  config: TaskHistoryConfig,
  taskId: unknown,
  admit: () => T,
  options: { signal?: AbortSignal; deadlineAtMs?: number; waitForProfileWorker?: boolean } = {}
): Promise<T> {
  let admissionStarted = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const directory = getTaskHistoryDir(config);
    const key = pendingSessionKey(directory, cleanTaskId(taskId));
    const waitMs = Math.min(5000, Number(options.deadlineAtMs) > 0
      ? Math.max(0, Number(options.deadlineAtMs) - Date.now()) : 5000);
    const deadlineAtMs = Date.now() + waitMs;
    const timeout = new AbortController();
    const signal = options.signal ? AbortSignal.any([options.signal, timeout.signal]) : timeout.signal;
    const expire = () => timeout.abort(new DOMException('Durable task admission wait expired.', 'TimeoutError'));
    // Keep this timer referenced: a stalled, unref'ed worker must not make a
    // one-shot client exit before admission reports its bounded failure.
    timer = setTimeout(expire, waitMs);
    if (waitMs === 0) expire();
    for (;;) {
      assertHistoryAdmissionNotAborted(signal);
      const clearing = clearingDirectories.get(directory);
      if (clearing) {
        await waitForHistoryAdmission(clearing, signal);
        continue;
      }
      const pending = pendingSessions.get(key);
      if (!pending) {
        if (options.waitForProfileWorker) {
          // SQLite admits one writer for this profile, not one per task.
          // A queued maintenance or unrelated snapshot write can still hold
          // the database even when this task has no pending history.
          const admission = await withIdleTaskHistoryWorker(config, () => {
            assertHistoryAdmissionNotAborted(signal);
            // The worker wait yielded. Recheck the original barrier in the
            // very same turn as the synchronous commit.
            if (clearingDirectories.has(directory) || pendingSessions.has(key)) return null;
            admissionStarted = true;
            return { value: admit() };
          }, deadlineAtMs, signal).catch(error => {
            if (!admissionStarted) assertHistoryAdmissionNotAborted(signal);
            throw error;
          });
          if (!admission) continue;
          return admission.value;
        }
        admissionStarted = true;
        return admit();
      }
      const succeeded = await waitForHistoryAdmission(flushPendingSession(key, pending), signal);
      if (!succeeded) throw new Error('The pending task-history write failed.');
    }
  } catch (cause) {
    if (admissionStarted || (cause && typeof cause === 'object' && 'executed' in cause && cause.executed === false)) throw cause;
    const error = new Error('Background operation was not started because its task history could not be persisted.', { cause }) as Error & { code: string; executed: boolean };
    error.code = 'FALLBACK_PERSISTENCE_FAILED';
    error.executed = false;
    throw error;
  } finally {
    if (timer) clearTimeout(timer);
  }
}

function assertHistoryAdmissionNotAborted(signal?: AbortSignal): void {
  if (!signal?.aborted) return;
  const error = new Error(signal.reason?.name === 'TimeoutError'
    ? 'Timed out waiting for durable task history before background admission.'
    : 'Request cancelled before durable background admission.', { cause: signal.reason }) as Error & { code: string; executed: boolean };
  error.code = signal.reason?.name === 'TimeoutError' ? 'TIMEOUT' : 'CANCELLED';
  error.executed = false;
  throw error;
}

async function waitForHistoryAdmission<T>(pending: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return pending;
  assertHistoryAdmissionNotAborted(signal);
  let onAbort: (() => void) | undefined;
  try {
    return await Promise.race([
      pending,
      new Promise<never>((_resolve, reject) => {
        onAbort = () => {
          try { assertHistoryAdmissionNotAborted(signal); } catch (error) { reject(error); }
        };
        signal.addEventListener('abort', onAbort, { once: true });
        if (signal.aborted) onAbort();
      })
    ]);
  } finally {
    if (onAbort) signal.removeEventListener('abort', onAbort);
  }
}

function schedulePendingDirectoryFlush(directory: string, delay = TASK_HISTORY_FLUSH_MS): void {
  if (pendingFlushTimers.has(directory)) return;
  const timer = setTimeout(() => {
    pendingFlushTimers.delete(directory);
    void flushPendingDirectory(directory);
  }, delay);
  timer.unref?.();
  pendingFlushTimers.set(directory, timer);
}

function clearPendingDirectoryFlush(directory: string): void {
  const timer = pendingFlushTimers.get(directory);
  if (!timer) return;
  clearTimeout(timer);
  pendingFlushTimers.delete(directory);
}

async function flushPendingDirectory(directory: string): Promise<boolean> {
  for (const [key, pending] of pendingSessionEntriesForDirectory(directory)) {
    const succeeded = await flushPendingSession(key, pending);
    if (!succeeded) {
      const retryDelay = Math.min(TASK_HISTORY_RETRY_MAX_MS, TASK_HISTORY_RETRY_BASE_MS * (2 ** Math.min(pending.retryCount - 1, 4)));
      schedulePendingDirectoryFlush(directory, retryDelay);
      return false;
    }
  }
  if (pendingSessionEntriesForDirectory(directory).length) schedulePendingDirectoryFlush(directory, 0);
  return true;
}

async function flushPendingSession(key: string, pending: PendingSession): Promise<boolean> {
  const clearing = clearingDirectories.get(pending.directory);
  if (clearing) await clearing.catch(() => {});
  if (pendingSessions.get(key) !== pending) return true;
  if (pending.writing) return pending.promise;
  pending.writing = true;
  const version = pending.version;
  const snapshot = pending.session;
  const fence = pending.fence;
  let succeeded = false;
  let failure: unknown = null;
  pending.promise = writeSessionAsync(pending.directory, snapshot, fence)
    .then(receipt => {
      if (!receipt || receipt.clearRevision !== fence.clearRevision
        || !Number.isSafeInteger(receipt.stamp) || receipt.stamp <= (fence.stamp ?? 0)) {
        throw new Error('A queued task history write did not return its committed revision.');
      }
      // A later local snapshot was derived from this one. Only this worker's
      // acknowledged commit can advance its base, never another DB read.
      pending.fence = { clearRevision: receipt.clearRevision, stamp: receipt.stamp };
      succeeded = true;
      return true;
    })
    .catch((error: unknown) => {
      failure = error;
      return false;
    })
    .finally(() => {
      pending.writing = false;
      if (!succeeded) {
        pending.retryCount += 1;
        recordTaskHistoryPersistenceFailure(failure, pending.retryCount);
        if (failure && typeof failure === 'object' && 'code' in failure && failure.code === WRITE_CONFLICT
          && pendingSessions.get(key) === pending) {
          // Do not retry or expose a stale in-process snapshot as live
          // authority after another writer/clear committed.
          pendingSessions.delete(key);
        }
        if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] deferred task history write:', failure);
        return;
      }
      pending.retryCount = 0;
      pending.persistedVersion = version;
      scheduleTaskHistoryPrune(pending.directory);
      if (pending.version <= version && pendingSessions.get(key) === pending) pendingSessions.delete(key);
      recordTaskHistoryPersistenceSuccess();
    });
  return pending.promise;
}

function scheduleTaskHistoryPrune(directory: string): void {
  if (pendingPrunes.has(directory)) return;
  const timer = setTimeout(() => {
    pendingPrunes.delete(directory);
    const prune = pruneSessionsAsync(directory).catch((error: unknown) => {
      recordUnconfirmedWorkPrune(path.dirname(path.resolve(directory)));
      if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] task history prune:', error);
    });
    activePrunes.add(prune);
    void prune.finally(() => activePrunes.delete(prune));
  }, TASK_HISTORY_PRUNE_DELAY_MS);
  timer.unref?.();
  pendingPrunes.set(directory, timer);
}

// Final synchronous quiescence check after the real lifecycle has joined
// producers, publication and maintenance. A sibling is never declared clean.
export function workHistoryIdleForRetirement():boolean {
  return !pendingSessions.size && !pendingFlushTimers.size && !pendingPrunes.size
    && !activePrunes.size && !clearingDirectories.size && !hasWorkHistoryWorkerRequests();
}

async function flushTaskHistoryPersistence(): Promise<{ ok: boolean; failed: number; pending: number }> {
  for (const directory of [...pendingFlushTimers.keys()]) clearPendingDirectoryFlush(directory);
  const failed = new Set<string>();
  const failedDirectories = new Set<string>();
  while (pendingSessions.size > 0) {
    const entries = [...pendingSessions.entries()]
      .filter(([key, pending]) => !failed.has(key) && !failedDirectories.has(pending.directory));
    if (!entries.length) break;
    for (const [key, pending] of entries) {
      if (failedDirectories.has(pending.directory)) continue;
      const succeeded = await flushPendingSession(key, pending);
      if (!succeeded) {
        failed.add(key);
        failedDirectories.add(pending.directory);
      }
    }
  }
  for (const directory of failedDirectories) {
    const retryCount = Math.max(1, ...pendingSessionEntriesForDirectory(directory).map(([, pending]) => Number(pending.retryCount || 0)));
    const retryDelay = Math.min(TASK_HISTORY_RETRY_MAX_MS, TASK_HISTORY_RETRY_BASE_MS * (2 ** Math.min(retryCount - 1, 4)));
    schedulePendingDirectoryFlush(directory, retryDelay);
  }
  for (const [directory, timer] of [...pendingPrunes.entries()]) {
    clearTimeout(timer);
    pendingPrunes.delete(directory);
    try { await pruneSessionsAsync(directory); }
    catch (error) {
      recordUnconfirmedWorkPrune(path.dirname(path.resolve(directory)));
      if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] task history prune flush:', error);
    }
  }
  await Promise.all([...activePrunes]);
  return { ok: failed.size === 0, failed: failed.size, pending: pendingSessions.size };
}

function taskHistoryPersistenceSnapshot(): PersistenceSnapshot {
  return {
    healthy: !taskHistoryPersistenceState.lastError,
    pending: pendingSessions.size,
    scheduledFlushes: pendingFlushTimers.size,
    retryCount: taskHistoryPersistenceState.retryCount,
    lastFailureAt: taskHistoryPersistenceState.lastFailureAt,
    lastError: taskHistoryPersistenceState.lastError
  };
}

function recordTaskHistoryPersistenceFailure(error: unknown, retryCount: number): void {
  taskHistoryPersistenceState = {
    lastError: sanitizeDisplayText(error instanceof Error ? error.message : String(error || 'Task history persistence failed.'), 500),
    lastFailureAt: new Date().toISOString(),
    retryCount: Math.max(1, Number(retryCount || 1))
  };
}

function recordTaskHistoryPersistenceSuccess(): void {
  if ([...pendingSessions.values()].some(pending => Number(pending.retryCount || 0) > 0)) return;
  taskHistoryPersistenceState = { lastError: '', lastFailureAt: null, retryCount: 0 };
}

async function clearWorkspaceTaskHistory(
  config: TaskHistoryConfig,
  workspaceValue: unknown,
  beforeDelete?: () => void
): Promise<{ removed: number; taskIds: string[] }> {
  const workspace = String(workspaceValue || '').trim();
  if (!workspace) return { removed: 0, taskIds: [] };
  const flushed = await flushTaskHistoryPersistence();
  if (!flushed.ok) throw new Error('Task history could not be flushed before project data cleanup.');
  // Revalidate after the final await, before removing pending or stored history.
  // The synchronous guard and deletion share one event-loop turn.
  beforeDelete?.();
  const directory = getTaskHistoryDir(config);
  for (const [key, pending] of [...pendingSessions.entries()]) {
    if (pending.directory === directory && String(pending.session?.workspace || '').trim() === workspace) pendingSessions.delete(key);
  }
  if (!pendingSessionEntriesForDirectory(directory).length) clearPendingDirectoryFlush(directory);
  const taskIds = removeWorkspaceSessions(config, workspace);
  recordTaskHistoryPersistenceSuccess();
  return { removed: taskIds.length, taskIds };
}

function clearTaskHistory(config: TaskHistoryConfig): Promise<void> {
  const directory = getTaskHistoryDir(config);
  const existing = clearingDirectories.get(directory);
  if (existing) return existing;
  const prefix = `${directory}\u0000`;
  const writes: Promise<boolean>[] = [];
  const detached: Array<[string, PendingSession]> = [];
  for (const [key, pending] of [...pendingSessions.entries()]) {
    if (!key.startsWith(prefix)) continue;
    detached.push([key, pending]);
    if (pending.writing) writes.push(pending.promise);
    pendingSessions.delete(key);
  }
  clearPendingDirectoryFlush(directory);
  const pruneTimer = pendingPrunes.get(directory);
  if (pruneTimer) clearTimeout(pruneTimer);
  pendingPrunes.delete(directory);
  // Only writes already posted at the clear boundary must drain. Fresh events
  // are queued separately and persist after this durable deletion completes.
  const clearing = Promise.all(writes).then(results => {
    if (results.some(succeeded => !succeeded)) throw new Error('Task history writes failed before cleanup could complete.');
    const clearRevision = clearStoredTaskHistory(config);
    // All old pending entries were detached before we waited. The only
    // entries here were created by fresh events after the local clear
    // boundary (including new events for the same still-live Work). Their
    // snapshots were built without the old durable history.
    for (const [, pending] of pendingSessionEntriesForDirectory(directory)) {
      pending.fence = { stamp: null, clearRevision };
    }
    recordTaskHistoryPersistenceSuccess();
  }).catch(error => {
    // A rejected clear must not discard snapshots that have never reached disk.
    // Preserve fresh events accepted while deletion was pending as well.
    for (const [key, pending] of detached) {
      const fresh = pendingSessions.get(key);
      if (fresh) {
        fresh.session = mergeTaskLifecycleSnapshots(pending.session, fresh.session, { eventsAlreadySanitized: true }) as TaskRecord;
        // The fresh snapshot may predate the detached worker's commit.
        // Carry only that writer's original or acknowledged CAS fence;
        // never adopt a newer stamp from another DB reader or writer.
        fresh.fence = pending.fence;
        fresh.version += 1;
      } else {
        pendingSessions.set(key, { ...pending, writing: false, version: pending.version + 1, promise: Promise.resolve(true) });
      }
    }
    throw error;
  }).finally(() => {
    clearingDirectories.delete(directory);
    if (pendingSessionEntriesForDirectory(directory).length) schedulePendingDirectoryFlush(directory, 0);
  });
  clearingDirectories.set(directory, clearing);
  return clearing;
}

function emptySession(id: string): TaskRecord {
  return {
    version: STORE_VERSION,
    id,
    taskId: id,
    sessionId: id,
    title: 'Historical Rel.AI task',
    objective: '',
    status: 'planning',
    progress: { mode: 'indeterminate', label: 'Progress unavailable' },
    currentStage: '',
    currentActivity: '',
    completionKnown: false,
    endReason: '',
    summary: '',
    workspace: '',
    startedAt: null,
    endedAt: null,
    completedAt: null,
    durationMs: 0,
    calls: 0,
    toolCallCount: 0,
    successfulToolCallCount: 0,
    failedToolCallCount: 0,
    activeCalls: 0,
    failures: 0,
    changedFiles: [],
    changedFileCount: 0,
    validation: 'not_run',
    committed: false,
    commitHead: '',
    commitHeads: [],
    pushed: false,
    prDrafted: false,
    lastTool: '',
    operation: '',
    lastOutcome: '',
    currentOperations: [],
    events: []
  } as TaskRecord;
}

export {
  bindTaskHistoryActivityPersistence,
  clearTaskHistory,
  clearWorkspaceTaskHistory,
  commitInstalledReadWorkScope,
  findTaskReuseCandidates,
  flushTaskHistoryPersistence,
  getTaskHistoryDir,
  readConversationContinuity,
  readInstalledWorkObservation,
  readCrossWorkspaceTaskEpisodes,
  readRecentTaskHistoryEvents,
  readRecentTaskHistoryEventsPage,
  readRecentWorkflowEvidence,
  readRelevantTaskEpisodes,
  readTaskBackgroundOperation,
  readTaskBackgroundOperations,
  readTaskHistory,
  readTaskHistoryPage,
  readTaskHistorySession,
  readTaskHistorySessionRecord,
  recordTaskActivityEvent,
  recordTaskBackgroundOperation,
  reconcileTaskExecutionHistory,
  recordTaskHistoryEvent,
  recordWorkflowEvidence,
  recordWorkflowEvidenceBatch,
  taskHistoryPersistenceSnapshot,
  withTaskHistoryPersistenceBarrier
};

export type { InstalledWorkObservation, TaskActivitySnapshot, TaskRecord };

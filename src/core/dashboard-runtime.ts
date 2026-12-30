import * as crypto from 'node:crypto';
import * as fs from 'node:fs';

import { readAudit } from '../audit.js';
import { verifyWorkspaceMutationRecovery } from '../mutationAutoRecovery.js';
import { workspaceMutationSafetySummary } from '../mutationProcessOwnership.js';
import { dashboardGoalStatus } from '../chatgptGoalMode.js';
import * as configEditor from '../configEditor.js';
import { ensureConfig, getConfigPath, invalidateConfigCache, readConfig } from '../config.js';
import * as connection from '../connectionProfile.js';
import { DASHBOARD_LIVE_EVENTS, createEmptyDashboardRevisions } from '../contracts/events.ts';
import { createWorkspaceUpdatePayload, type WorkspaceStateDto } from '../contracts/workspaces.ts';
import { clearWorkspaceValidationAffinity } from '../knowledgeStore.js';
import { removeWorkspaceLocalAnalytics } from '../localAnalytics.js';
import { readMcpAuthenticationStatus } from '../mcp/authenticationStatus.js';
import { mcpConnectionManager } from '../mcp/connectionManager.js';
import { activeFallbackWorkIds } from '../mcp/fallbackExecutions.js';
import { buildToolManifest } from '../mcp/toolManifest.js';
import { getOnboardingStatus, readOnboardingState, writeOnboardingState } from '../onboardingState.js';
import { resolvePolicy } from '../policyResolver.js';
import * as productUx from '../productUx.js';
import * as release from '../release.js';
import { getReleaseNotes } from '../releaseNotes.js';
import { repositoryIntelligence } from '../repository/intelligence/service.js';
import { withStateDatabase } from '../stateDatabase.ts';
import {
  clearWorkspaceTaskHistory,
  readRecentTaskHistoryEventsPage,
  readTaskHistory,
  readTaskHistoryPage,
  readTaskHistorySession
} from '../taskHistoryStore.ts';
import { describeTaskCodeWorkspace, readTaskCodeDiff } from '../taskCodeWorkspace.js';
import { getToolActivity, onToolActivity } from '../toolActivity.js';
import { getToolMetadata } from '../tools.js';
import { managedProcessStateRevision, onManagedProcessChange } from '../processManager.js';
import { commandActivities, commandActivityRevision, onCommandActivityChange } from '../commandActivity.js';
import { onWorkspaceStateChange, workspaceStateRevision } from '../workspaceState.js';
import {
  buildDashboardConnectionProjection,
  buildDashboardPayload,
  buildDashboardTaskDelta,
  dashboardManagedProcesses,
  mergeDashboardActivity,
  summarizeDashboardTask
} from './dashboard-data.ts';
import { createDashboardTaskEventBatcher, type DashboardTaskBatch } from './dashboard-event-batcher.ts';
import { workspacePathPreflight } from './dashboard-actions.ts';

type JsonRecord = Record<string, unknown>;
type Unsubscribe = () => void;

export interface DashboardRuntimeOptions {
  host?: string;
  port?: number;
  token?: string;
  getTaskActivity?: () => JsonRecord;
  getDesktopStatus?: () => JsonRecord;
  onDesktopStatusChange?: (listener: (status: JsonRecord) => void) => Unsubscribe;
  getRuntimeLogs?: (options?: { limit?: number }) => JsonRecord;
  onRuntimeLogChange?: (listener: (change: JsonRecord) => void) => Unsubscribe;
}

export interface DashboardEventSink {
  onReady: (payload: JsonRecord) => void;
  onEvent: (eventName: string, payload: JsonRecord) => void;
  onError: (error: unknown) => void;
}

const DASHBOARD_EVENT_STREAM_ID = crypto.randomUUID();
let dashboardEventSequence = 0;
let dashboardConnectionRevision = 0;
let dashboardConnectionMcpRevision = -1;
let dashboardConnectionDesktopRevision = '';
const configCache: { path: string; mtimeMs: number; value: JsonRecord | null } = { path: '', mtimeMs: -1, value: null };

export function dashboardTools(): JsonRecord {
  return getToolMetadata();
}

export function dashboardOnboardingStatus(): JsonRecord {
  return { ok: true, ...getOnboardingStatus() };
}

export function dashboardConnection(options: DashboardRuntimeOptions = {}): JsonRecord {
  const latestProfile = connection.readConnectionProfile();
  const mcpConnection = mcpConnectionManager.snapshot();
  return {
    ...connection.buildConnectionSummary({
      host: latestProfile.host || options.host,
      port: latestProfile.port || options.port,
      token: options.token,
      tunnelId: latestProfile.tunnelId || '',
      tunnelProvider: 'openai-secure-mcp',
      showToken: false,
      includeTokenInUrls: false
    }),
    mcpConnection,
    mcpAuthentication: readMcpAuthenticationStatus(mcpConnection, {
      staticBearerConfigured: Boolean(options.token)
    })
  };
}

export function dashboardRequiresHttpToken(raw: string | null | undefined): boolean {
  if (raw != null) return raw !== '0';
  return readConfig()?.release?.requireHttpToken !== false;
}

export function dashboardSnapshot(
  options: DashboardRuntimeOptions,
  details: { limit?: number; requireHttpToken?: boolean; projectSettings?: boolean } = {}
): JsonRecord {
  if (details.projectSettings) {
    // The supervising desktop needs the current folder order to edit a
    // project, not a process list, activity trace, or connection metadata.
    invalidateConfigCache();
    const config = readConfig();
    return {
      ok: true,
      config: {
        projectAccess: { directFilesystem: config.projectAccess.directFilesystem },
        workspaces: Object.entries(config.workspaces).map(([alias, value]) => {
          const { path, sourcePaths } = asJsonRecord(value);
          return { alias, path, sourcePaths };
        })
      }
    };
  }
  const config = readConfig();
  const live = dashboardLiveMetadata(options);
  return buildDashboardPayload(config, {
    ...options,
    limit: Number(details.limit || 100),
    snapshotRevision: dashboardSourceRevision(options, config),
    live
  }, details.requireHttpToken === true);
}

export async function dashboardWorkspacePreflight(details: {
  path?: string;
  workspace?: string;
  requireClean?: boolean;
}): Promise<JsonRecord> {
  if (details.path) return { ...workspacePathPreflight(details.path) };
  return await release.workspacePreflight(readConfig(), {
    workspace: details.workspace || '',
    requireClean: details.requireClean !== false
  });
}

export function completeDashboardOnboarding(payload: JsonRecord): JsonRecord {
  ensureConfig();
  const current = readOnboardingState() || {};
  writeOnboardingState({
    ...current,
    completed: Boolean(payload.completed),
    skipped: Boolean(payload.skipped),
    source: String(payload.source || ''),
    handoffPending: payload.handoffPending === true,
    updatedAt: new Date().toISOString()
  });
  return { ok: true };
}

export async function updateDashboardWorkspace(payload: JsonRecord): Promise<JsonRecord> {
  // A native folder chooser can stay open across other Dashboard edits.
  // Compare against the persisted profile at this synchronous writer, not a
  // renderer snapshot. No await may separate this check from the upsert.
  const guardedProject = Object.hasOwn(payload, 'expectedSourcePaths');
  const guardedAccess = Object.hasOwn(payload, 'expectedDirectFilesystem');
  if (guardedProject || guardedAccess) invalidateConfigCache();
  let current = readConfig();
  const action = String(payload.action || 'upsert').toLowerCase();
  if (action === 'project_access') {
    if (guardedAccess && (typeof payload.expectedDirectFilesystem !== 'boolean'
      || payload.expectedDirectFilesystem !== current.projectAccess.directFilesystem
      || typeof payload.directFilesystem !== 'boolean')) {
      throw Object.assign(new Error('Project access changed. Refresh before saving.'), { status: 409 });
    }
    return configEditor.updateProjectAccess(current, {
      directFilesystem: payload.directFilesystem === true
    }) as JsonRecord;
  }
  const workspaceConfig = asJsonRecord(payload.workspaceConfig);
  const originalAlias = String(payload.originalAlias || workspaceConfig.originalAlias || payload.alias || payload.workspace || '').trim();
  const previousWorkspaceConfig = current.workspaces?.[originalAlias];
  const previousWorkspace = previousWorkspaceConfig
    ? { alias: originalAlias, ...current.workspaces[originalAlias] }
    : null;
  const deleting = previousWorkspace && ['delete', 'clear'].includes(action);
  const alias = String(payload.alias || payload.workspace || '').trim();
  const renaming = previousWorkspace && action === 'upsert' && alias !== originalAlias;
  if (guardedProject) {
    const expected = payload.expectedSourcePaths;
    const previous = previousWorkspaceConfig?.sourcePaths;
    const matches = payload.mode === 'create'
      ? expected === null && !previousWorkspace
      : payload.mode === 'update' && Array.isArray(previous) && Array.isArray(expected)
        && previous.length === expected.length && expected.every((entry, i) => entry === previous[i]);
    if (action !== 'upsert' || !matches || (renaming && current.workspaces[alias])) {
      throw Object.assign(new Error('Project changed. Refresh before saving.'), { status: 409 });
    }
    if (previousWorkspace) assertDashboardWorkspaceIdle(previousWorkspace, current, renaming ? 'rename' : 'edit', true);
  }
  if (deleting && payload.confirmDelete !== true && payload.confirmClear !== true) {
    throw new Error('Workspace removal requires confirmDelete=true (or confirmClear=true).');
  }
  if (deleting || (renaming && !guardedProject)) assertDashboardWorkspaceIdle(previousWorkspace, current, renaming ? 'rename' : 'delete');
  if (deleting && payload.forgetLocalData !== false) {
    // A concurrent WAL writer may briefly hold state storage. Retry only this
    // idempotent cleanup, yielding rather than blocking the service thread.
    const retryUntil = performance.now() + 1500;
    for (;;) {
      try {
        await clearDashboardWorkspaceLocalData(current, originalAlias);
        break;
      } catch (error) {
        const busy = (Number((error as { errcode?: number })?.errcode) & 0xff) === 5
          || (error as { code?: string })?.code === 'SQLITE_BUSY';
        if (!busy || performance.now() >= retryUntil) throw error;
        await new Promise(resolve => setTimeout(resolve, 25));
      }
    }
    // Cleanup yields to other settings/workspace mutations. Apply only this
    // removal to their latest persisted configuration, never the old snapshot.
    current = checkedDashboardWorkspaceRemovalConfig(current, originalAlias);
  }
  const result = configEditor.updateWorkspace(current, payload);
  if (previousWorkspace && ['upsert', 'delete', 'clear'].includes(action)) {
    await Promise.allSettled([
      repositoryIntelligence.dispose(previousWorkspace, current, { removeCache: action === 'delete' || action === 'clear' })
    ]);
  }
  await refreshMcpManifest('workspaces_changed');
  return result;
}

function assertDashboardWorkspaceIdle(workspace: JsonRecord, config: JsonRecord, action: 'rename' | 'edit' | 'delete', guarded = false): void {
  const alias = String(workspace.alias || '').trim();
  const policy = resolvePolicy(workspace, config);
  const policyActive = Math.max(policy.sessionActive === true ? 1 : 0, Number(policy.activeTaskCount || 0));
  const liveActive = getToolActivity().tasks.filter((task: JsonRecord) => String(task.workspace || '').trim() === alias).length;
  const active = Math.max(policyActive, liveActive);
  if (active > 0) {
    const error = new Error(`Cannot ${action} project '${alias}' while ${active} Rel.AI ${active === 1 ? 'task is' : 'tasks are'} still active in it.`);
    throw guarded ? Object.assign(error, { status: 423 }) : error;
  }
}

function checkedDashboardWorkspaceRemovalConfig(config: JsonRecord, workspace: string): JsonRecord {
  const latest = readConfig();
  const latestWorkspace = asJsonRecord(latest.workspaces)[workspace];
  const previousWorkspace = asJsonRecord(config.workspaces)[workspace];
  if (JSON.stringify(latestWorkspace) !== JSON.stringify(previousWorkspace)) {
    throw new Error(`Project '${workspace}' changed while its local data cleanup was running. Review the project before deleting it again.`);
  }
  assertDashboardWorkspaceIdle({ alias: workspace, ...asJsonRecord(latestWorkspace) }, latest, 'delete');
  return latest;
}

async function clearDashboardWorkspaceLocalData(config: JsonRecord, workspace: string): Promise<void> {
  const history = await clearWorkspaceTaskHistory(config, workspace, () => {
    checkedDashboardWorkspaceRemovalConfig(config, workspace);
  });
  checkedDashboardWorkspaceRemovalConfig(config, workspace);
  withStateDatabase(config, db => {
    db.prepare('DELETE FROM session_policies WHERE workspace=?').run(workspace);

    const taskIds = new Set(history.taskIds);
    const taskRows = db.prepare('SELECT task_id,payload FROM task_integrity_tasks').all() as Array<{ task_id?: unknown; payload?: unknown }>;
    for (const row of taskRows) {
      try {
        const payload = JSON.parse(String(row.payload || '')) as JsonRecord;
        if (String(payload.workspace || '').trim() === workspace) taskIds.add(String(row.task_id || ''));
      } catch {}
    }
    const removeTaskIntegrity = db.prepare('DELETE FROM task_integrity_tasks WHERE task_id=?');
    for (const taskId of taskIds) if (taskId) removeTaskIntegrity.run(taskId);

    const workspaceRows = db.prepare('SELECT workspace,payload FROM workspace_integrity').all() as Array<{ workspace?: unknown; payload?: unknown }>;
    const removeWorkspaceIntegrity = db.prepare('DELETE FROM workspace_integrity WHERE workspace=?');
    for (const row of workspaceRows) {
      let matches = String(row.workspace || '').trim() === workspace;
      if (!matches) {
        try {
          const payload = JSON.parse(String(row.payload || '')) as JsonRecord;
          matches = String(payload.workspace || '').trim() === workspace;
        } catch {}
      }
      if (matches) removeWorkspaceIntegrity.run(String(row.workspace || ''));
    }
  }, { transaction: true });
  removeWorkspaceLocalAnalytics(config, workspace);
  clearWorkspaceValidationAffinity(config, workspace);
}

export async function dashboardVerifyWorkspaceMutation(alias: string, options: { override?: boolean; acknowledgement?: string } = {}): Promise<JsonRecord> {
  const config = readConfig();
  if (!alias || !Object.hasOwn(config.workspaces || {}, alias)) {
    return { ok: false, error: 'Project is not configured.' };
  }
  const report = await verifyWorkspaceMutationRecovery(config, alias, options);
  const block = workspaceMutationSafetySummary(config, alias, config.workspaces[alias].path);
  return { ok: true, workspace: alias, released: report.released, overridden: report.overridden || 0,
    riskAccepted: report.riskAccepted === true, blocked: Boolean(block),
    message: block?.message || (report.riskAccepted ? 'Project reopened by owner override; execution termination was not verified.' : 'Project changes are available.') };
}

export async function dashboardTaskCodeWorkspace(taskId: string): Promise<JsonRecord> {
  return await describeTaskCodeWorkspace(readConfig(), { taskId }) as JsonRecord;
}

export async function dashboardTaskCodeDiff(taskId: string, path: string): Promise<JsonRecord> {
  return await readTaskCodeDiff(readConfig(), { taskId, path }) as JsonRecord;
}

export function dashboardTaskSession(taskId: string, request: JsonRecord = {}): JsonRecord | null {
  const config = readConfig();
  const session = readTaskHistorySession(config, taskId, {
    reconcileInactive: true,
    activeTaskIds: dashboardActiveTaskIds()
  });
  if (!session) return null;
  const activityPage = readRecentTaskHistoryEventsPage(config, {
    limit: Math.min(500, Math.max(1, Math.floor(Number(request.activityLimit || 200)))),
    cursor: normalizeActivityHistoryCursor(request.activityCursor),
    taskId
  });
  const activity = {
    entries: activityPage.entries,
    page: {
      hasMore: activityPage.hasMore,
      nextCursor: activityPage.cursor,
      totalCount: activityPage.totalCount ?? activityPage.entries.length
    }
  };
  const goalMode = dashboardGoalStatus(config, taskId);
  if (request.activityOnly === true) return { ok: true, activity, ...(goalMode ? { goalMode } : {}) };
  const audit = readAudit(config, { taskId, limit: 10000 });
  return {
    ok: true,
    session: {
      ...session,
      ...(goalMode ? { goalMode } : {}),
      events: mergeTaskActivityEvents(session.events, activityPage.entries)
    },
    activity: activity.page,
    trace: {
      source: 'local_audit',
      diagnosticOnly: true,
      entries: audit.entries,
      count: audit.entries.length,
      limited: audit.entries.length >= 10000,
      persistence: audit.persistence
    }
  };
}

export function dashboardTaskHistory(request: JsonRecord = {}): JsonRecord {
  const config = readConfig();
  const page = readTaskHistoryPage(config, {
    limit: Math.min(500, Math.max(1, Math.floor(Number(request.limit || 100)))),
    cursor: normalizeTaskHistoryCursor(request.cursor),
    workspace: String(request.workspace || '').trim(),
    activeTaskIds: dashboardActiveTaskIds()
  });
  return {
    ok: true,
    tasks: page.tasks.map(task => summarizeDashboardTask(task)),
    page: {
      hasMore: page.hasMore,
      nextCursor: page.cursor
    }
  };
}

function dashboardActiveTaskIds(): string[] {
  const activity = getToolActivity();
  const foreground = (Array.isArray(activity?.tasks) ? activity.tasks : [])
    .filter((task: JsonRecord) => String(task?.status || '').toLowerCase() !== 'inactive')
    .map((task: JsonRecord) => String(task?.id || task?.taskId || '').trim())
    .filter(Boolean);
  return [...new Set([...foreground, ...activeFallbackWorkIds()])];
}

export function dashboardLogs(options: DashboardRuntimeOptions = {}, limit = 100, cursor: unknown = null): JsonRecord {
  const config = readConfig();
  const requestedLimit = Math.min(500, Math.max(1, Math.floor(Number(limit || 100))));
  const normalizedCursor = normalizeActivityHistoryCursor(cursor);
  const page = readRecentTaskHistoryEventsPage(config, {
    limit: requestedLimit,
    cursor: normalizedCursor
  });
  const auditTail = normalizedCursor
    ? { entries: [] }
    : productUx.liveLogTail(config, { limit: requestedLimit });
  const merged = mergeDashboardActivity(
    auditTail,
    [{ events: page.entries }],
    normalizedCursor ? requestedLimit : requestedLimit * 2
  );
  return {
    ok: true,
    ...merged,
    page: {
      hasMore: page.hasMore,
      nextCursor: page.cursor
    }
  };
}

function mergeTaskActivityEvents(...groups: unknown[]): JsonRecord[] {
  const byId = new Map<string, JsonRecord>();
  let fallback = 0;
  for (const group of groups) {
    if (!Array.isArray(group)) continue;
    for (const value of group) {
      if (!value || typeof value !== 'object' || Array.isArray(value)) continue;
      const event = value as JsonRecord;
      const stableId = String(event.eventId || event.operationId || event.id || '').trim();
      const key = stableId || `anonymous:${fallback++}`;
      byId.set(key, { ...(byId.get(key) || {}), ...event });
    }
  }
  return [...byId.values()];
}

function normalizeTaskHistoryCursor(value: unknown): { updatedAtMs: number; id: string } | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  const record = value as JsonRecord;
  const updatedAtMs = Math.max(0, Math.floor(Number(record.updatedAtMs || 0)));
  const id = String(record.id || '').trim();
  return updatedAtMs && id ? { updatedAtMs, id } : null;
}

function normalizeActivityHistoryCursor(value: unknown): { eventTimestamp: string; taskUpdatedAtMs: number; taskId: string; eventIndex: number } | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  const record = value as JsonRecord;
  const eventTimestamp = record.eventTimestamp;
  const taskUpdatedAtMs = Math.max(0, Math.floor(Number(record.taskUpdatedAtMs || 0)));
  const taskId = String(record.taskId || '').trim();
  const eventIndex = Math.floor(Number(record.eventIndex ?? -1));
  return typeof eventTimestamp === 'string' && taskUpdatedAtMs && taskId && eventIndex >= 0
    ? { eventTimestamp, taskUpdatedAtMs, taskId, eventIndex }
    : null;
}

export function dashboardReleaseNotes(): JsonRecord {
  return getReleaseNotes();
}

export function createDashboardEventSubscription(
  options: DashboardRuntimeOptions,
  sink: DashboardEventSink
): { close: () => void } {
  const sendDomain = (eventName: string, domain: string, revision: number, payload: JsonRecord): void => {
    const sequence = ++dashboardEventSequence;
    sink.onEvent(eventName, {
      ok: true,
      streamId: DASHBOARD_EVENT_STREAM_ID,
      sequence,
      domain,
      revision: Number(revision || 0),
      generatedAt: new Date().toISOString(),
      ...payload
    });
  };

  const sendConnection = (snapshot: JsonRecord | null = null): void => {
    try {
      const config = readConfigCached();
      const mcp = snapshot || mcpConnectionManager.snapshot();
      const desktopStatus = typeof options.getDesktopStatus === 'function' ? options.getDesktopStatus() : null;
      sendDomain(
        DASHBOARD_LIVE_EVENTS.CONNECTION_UPDATED,
        'connection',
        connectionLiveRevision(mcp, desktopStatus),
        buildDashboardConnectionProjection(config, options, mcp)
      );
    } catch (error) {
      sink.onError(error);
    }
  };

  let lastDesktopRevision = desktopStatusRevision(typeof options.getDesktopStatus === 'function' ? options.getDesktopStatus() : null);
  const sendDesktopConnectionIfChanged = (): void => {
    const current = desktopStatusRevision(typeof options.getDesktopStatus === 'function' ? options.getDesktopStatus() : null);
    if (current === lastDesktopRevision) return;
    lastDesktopRevision = current;
    sendConnection();
  };

  try {
    const taskActivity = typeof options.getTaskActivity === 'function' ? options.getTaskActivity() : null;
    const connectionSnapshot = mcpConnectionManager.snapshot();
    sink.onReady({
      ok: true,
      generatedAt: new Date().toISOString(),
      ...dashboardLiveMetadata(options, { ...(taskActivity ? { taskActivity } : {}), connectionSnapshot })
    });
  } catch (error) {
    sink.onError(error);
  }

  const taskEvents = createDashboardTaskEventBatcher({
    onFlush: (batch: DashboardTaskBatch) => {
      try {
        sendDomain(DASHBOARD_LIVE_EVENTS.TASK_UPDATED, 'task', batch.revision, buildDashboardTaskDelta(options, batch.activities));
        sendDesktopConnectionIfChanged();
      } catch (error) {
        sink.onError(error);
      }
    }
  });
  const unsubscribe = onToolActivity((activity: JsonRecord) => taskEvents.push(activity));
  const unsubscribeConnection = mcpConnectionManager.onChange((snapshot: JsonRecord) => sendConnection(snapshot));
  const unsubscribeDesktopStatus = typeof options.onDesktopStatusChange === 'function'
    ? options.onDesktopStatusChange(() => sendDesktopConnectionIfChanged())
    : () => {};
  const unsubscribeWorkspace = onWorkspaceStateChange((event: { version: number; alias: string; state: WorkspaceStateDto }) => {
    sendDomain(DASHBOARD_LIVE_EVENTS.WORKSPACE_UPDATED, 'workspace', event.version, createWorkspaceUpdatePayload(event.alias, event.state));
  });
  const sendProcesses = (): void => {
    try {
      const config = readConfigCached();
      sendDomain(DASHBOARD_LIVE_EVENTS.PROCESS_UPDATED, 'process', Number(managedProcessStateRevision()) + commandActivityRevision(), {
        managedProcesses: dashboardManagedProcesses(config),
        commandOperations: commandActivities(config)
      });
    } catch (error) {
      sink.onError(error);
    }
  };
  const unsubscribeProcess = onManagedProcessChange(sendProcesses);
  const unsubscribeCommands = onCommandActivityChange(sendProcesses);
  const unsubscribeDiagnostics = typeof options.onRuntimeLogChange === 'function'
    ? options.onRuntimeLogChange((change: JsonRecord) => sendDomain(DASHBOARD_LIVE_EVENTS.DIAGNOSTICS_UPDATED, 'diagnostics', Number(change.revision || 0), { change }))
    : () => {};

  return {
    close(): void {
      unsubscribe();
      unsubscribeConnection();
      unsubscribeDesktopStatus();
      unsubscribeWorkspace();
      unsubscribeProcess();
      unsubscribeCommands();
      unsubscribeDiagnostics();
      taskEvents.close();
    }
  };
}

async function refreshMcpManifest(trigger: string): Promise<void> {
  await mcpConnectionManager.observeManifest(buildToolManifest(readConfig()), trigger);
}

function readConfigCached(): JsonRecord {
  const configPath = getConfigPath();
  let mtimeMs = null;
  try { mtimeMs = fs.statSync(configPath).mtimeMs; } catch {}
  if (mtimeMs != null && configCache.value && configCache.path === configPath && configCache.mtimeMs === mtimeMs) {
    return configCache.value;
  }
  const value = readConfig();
  if (mtimeMs != null) {
    configCache.path = configPath;
    configCache.mtimeMs = mtimeMs;
    configCache.value = value;
  }
  return value;
}

function statSignature(file: string | null | undefined): string {
  try {
    if (!file) return '0:0';
    const stat = fs.statSync(file);
    return `${stat.mtimeMs}:${stat.size}`;
  } catch {
    return '0:0';
  }
}

function dashboardSourceRevision(options: DashboardRuntimeOptions = {}, configOverride: JsonRecord | null = null): string {
  let config = configOverride;
  try { config ||= readConfigCached(); } catch { config = null; }
  const taskActivity = typeof options.getTaskActivity === 'function' ? options.getTaskActivity() : null;
  const desktopStatus = typeof options.getDesktopStatus === 'function' ? options.getDesktopStatus() : null;
  const signature = [
    statSignature(getConfigPath()),
    statSignature(typeof config?.auditLogPath === 'string' ? config.auditLogPath : null),
    taskActivityRevision(taskActivity),
    desktopStatusRevision(desktopStatus),
    String(mcpConnectionManager.snapshot().revision),
    String(workspaceStateRevision()),
    String(managedProcessStateRevision()),
    String(commandActivityRevision())
  ].join('|');
  return crypto.createHash('sha256').update(signature).digest('base64url');
}

function taskActivityRevision(activity: JsonRecord | null = null): string {
  if (!activity) return '0';
  const explicit = Number(activity.revision);
  if (Number.isFinite(explicit)) return String(explicit);
  const lastTask = asJsonRecord(activity.lastTask);
  return JSON.stringify([
    activity.state || '',
    Number(activity.activeCalls || 0),
    Number(activity.activeTaskCount || 0),
    activity.taskId || '',
    lastTask.updatedAt || lastTask.completedAt || ''
  ]);
}

function desktopStatusRevision(status: JsonRecord | null = null): string {
  if (!status) return '0';
  const peers = (Array.isArray(status.additionalTunnelStatuses) ? status.additionalTunnelStatuses : [])
    .map(value => {
      const peer = asJsonRecord(value);
      return [
        peer.tunnelId || '', peer.label || '', peer.enabled !== false,
        peer.state || '', peer.healthUrl || '', peer.recoveryMode || '',
        peer.errorCode || '', peer.error || '', peer.retry || null,
        tunnelHealthRevision(peer.tunnelHealth)
      ];
    })
    .sort((left, right) => String(left[0]).localeCompare(String(right[0])) || String(left[1]).localeCompare(String(right[1])));
  return JSON.stringify([
    status.serverRunning === true,
    status.starting === true,
    status.tunnelStatus || '',
    status.tunnelId || '',
    status.tunnelHealthUrl || '',
    status.tunnelRecoveryMode || '',
    status.tunnelRetryAttempt || 0,
    status.tunnelNextRetryAt || null,
    status.localMcpUrl || '',
    status.localUrl || '',
    status.mcpUrl || '',
    status.errorCode || '',
    status.error || '',
    asJsonRecord(status.connectionState),
    tunnelHealthRevision(status.tunnelHealth),
    peers
  ]);
}

function tunnelHealthRevision(value: unknown): unknown[] {
  const health = asJsonRecord(value);
  // Observation timestamps and increasing poll age are snapshot detail, not
  // connection changes. Retry schedules, health transitions and counters are.
  return ['controlPlane', 'responseDelivery'].map(key => {
    const component = asJsonRecord(health[key]);
    const details = asJsonRecord(component.details);
    return [
      component.status || '', component.state || '', component.reasonCode || '', component.limited === true,
      ...['failureCategory', 'httpStatus', 'consecutiveFailures', 'configuredWaitSeconds',
        'effectiveWaitSeconds', 'deadlineSeconds', 'nextRetry', 'inProgress', 'disposition',
        'attempts', 'retries', 'accepted', 'completed', 'terminalFailures'].map(field => details[field] ?? null)
    ];
  });
}

function dashboardLiveMetadata(
  options: DashboardRuntimeOptions = {},
  overrides: { taskActivity?: JsonRecord; connectionSnapshot?: JsonRecord; desktopStatus?: JsonRecord } = {}
): { streamId: string; revisions: ReturnType<typeof createEmptyDashboardRevisions> } {
  const taskActivity = overrides.taskActivity
    ?? (typeof options.getTaskActivity === 'function' ? options.getTaskActivity() : null);
  const connectionSnapshot = overrides.connectionSnapshot ?? mcpConnectionManager.snapshot();
  const desktopStatus = overrides.desktopStatus
    ?? (typeof options.getDesktopStatus === 'function' ? options.getDesktopStatus() : null);
  const runtimeLogs = typeof options.getRuntimeLogs === 'function' ? options.getRuntimeLogs({ limit: 1 }) : null;
  const revisions = createEmptyDashboardRevisions();
  revisions.task = Number(taskActivity?.revision || 0);
  revisions.connection = connectionLiveRevision(connectionSnapshot, desktopStatus);
  revisions.workspace = Number(workspaceStateRevision() || 0);
  revisions.process = Number(managedProcessStateRevision() || 0) + commandActivityRevision();
  revisions.diagnostics = Number(runtimeLogs?.revision || 0);
  return { streamId: DASHBOARD_EVENT_STREAM_ID, revisions };
}

function asJsonRecord(value: unknown): JsonRecord {
  return value && typeof value === 'object' && !Array.isArray(value) ? value as JsonRecord : {};
}

function connectionLiveRevision(connectionSnapshot: JsonRecord | null = null, desktopStatus: JsonRecord | null = null): number {
  const mcpRevision = Number(connectionSnapshot?.revision || 0);
  const desktopRevision = desktopStatusRevision(desktopStatus);
  if (mcpRevision !== dashboardConnectionMcpRevision || desktopRevision !== dashboardConnectionDesktopRevision) {
    dashboardConnectionMcpRevision = mcpRevision;
    dashboardConnectionDesktopRevision = desktopRevision;
    dashboardConnectionRevision += 1;
  }
  return dashboardConnectionRevision;
}

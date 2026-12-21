import { spawn } from 'node:child_process';
import { isTimeoutAbort } from '../abortSignals.ts';
import { assertAuthorizedToolCall } from './authorizationPolicy.ts';
import { INSTALLED_GOAL_STATUS_OWNER } from './installedGoalStatusOwnership.js';
import { INSTALLED_GOAL_PAUSE_OWNER } from './installedGoalPauseOwnership.js';
import { INSTALLED_GOAL_STOP_OWNER } from './installedGoalStopOwnership.js';
import { INSTALLED_GOAL_RESUME_OWNER } from './installedGoalResumeOwnership.js';
import { INSTALLED_GOAL_UPDATE_OWNER } from './installedGoalUpdateOwnership.js';
import { INSTALLED_WORK_RESULT_OWNER } from './installedWorkResultOwnership.js';
import { installedResultSource } from './installedResultSource.js';
import { ownedRevealStartupEnvironment } from './installedDesktopReveal.js';
import { ownedOpenUriStartupEnvironment } from './installedDesktopOpenUri.js';
import { ownedDisplayStartupEnvironment } from './installedComputerDisplays.js';
import { INSTALLED_WORK_STATUS_OWNER } from './installedWorkStatusOwnership.js';
import { INSTALLED_WORK_FINISH_OWNER } from './installedWorkFinishOwnership.js';
import { INSTALLED_WORK_STOP_OWNER } from './installedWorkStopOwnership.js';
import { INSTALLED_WORK_CANCEL_OWNER } from './installedWorkCancelOwnership.js';
import { INSTALLED_WORK_BEGIN_OWNER } from './installedWorkBeginOwnership.js';
import { INSTALLED_WORK_PLAN_OWNER } from './installedWorkPlanOwnership.js';
import { INSTALLED_WORK_CONTEXT_OWNER } from './installedWorkContextOwnership.js';
import { installedStatusSource } from './installedStatusSource.js';
import { INSTALLED_WORK_HISTORY_OWNER } from './installedWorkHistoryOwnership.js';
import { taskHistoryClearRevision } from '../taskHistoryPersistence.ts';
import { ensureCurrentHistory } from '../taskHistoryStorage.ts';
import { boundResponsePayload, responseByteLimit } from '../tools/responseBudget.js';
import { getCatalogAction } from '../tools/actionCatalog.ts';
import { INSTALLED_SEARCH_OWNER } from './installedSearchOwnership.js';
import { Readable } from 'node:stream';
import type { ManagedProcessObservation, ProcessWriteObservation, ProcessStopObservation } from '../processManager.ts';
import { INSTALLED_PROCESS_LIST_OWNER } from './installedProcessListOwnership.js';
import { INSTALLED_PROCESS_READ_OWNER } from './installedProcessReadOwnership.js';
import { INSTALLED_PROCESS_WRITE_OWNER } from './installedProcessWriteOwnership.js';
import { INSTALLED_PROCESS_START_OWNER } from './installedProcessStartOwnership.js';
import { INSTALLED_PROCESS_STOP_OWNER } from './installedProcessStopOwnership.js';
import { INSTALLED_READ_OWNER } from './installedReadOwnership.js';
import { INSTALLED_SNAPSHOT_OWNER } from './installedSnapshotOwnership.js';
import { INSTALLED_REPLAY_OWNER } from './installedReplayOwnership.js';
import { realpathSync, writeSync } from 'node:fs';
import type { DatabaseSync } from 'node:sqlite';
import { createInstalledActionLifecycle } from '../tools/execution.js';
import { OPERATION_IDS as OP } from '../tools/operationIds.js';
import { commitInstalledReadWorkScope, withTaskHistoryPersistenceBarrier } from '../taskHistoryStore.ts';
import { openStateDatabase, retryStateDatabaseBusy, stateMetaValue, withStateDatabase } from '../stateDatabase.ts';
import { acquireWorkReadLease, assertWorkMutationAllowed, recoverAbandonedWorkReadLease, releaseWorkReadLease } from '../workReadHandoffStorage.ts';
import { captureWorkReadProcessCustody } from '../workReadProcessCustody.ts';
import type { InstalledReadWorkScopeIntent } from '../taskHistoryStorage.ts';
import { openInstalledActionOwner } from '../nativeOrdinaryRead.js';
import { INSTALLED_ACTION_VERSION, installedActionEnvelope, installedActionTransport, type InstalledRequest, type InstalledTool, type InstalledTransport } from './installedActionProtocol.ts';

// This is only the release-owned binding table. Never choose an owner based
// on an argument subset, a helper feature probe, an env flag, or a native
// error. Source and other product roles remain unselected. Linux npm and DEB
// packers declare this whole binding only through an explicit build input.
if (!['unselected', 'linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_READ_OWNER)) {
  throw new Error('Invalid installed Read ownership declaration.');
}
const searchOwners = ['linux-x64-npm-rust', 'linux-x64-deb-rust'];
if (!['unselected', ...searchOwners].includes(INSTALLED_GOAL_STATUS_OWNER)) {
  throw new Error('Invalid installed Goal Status ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_GOAL_PAUSE_OWNER)) {
  throw new Error('Invalid installed Goal Pause ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_GOAL_STOP_OWNER)) {
  throw new Error('Invalid installed Goal Stop ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_GOAL_RESUME_OWNER)) {
  throw new Error('Invalid installed Goal Resume ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_GOAL_UPDATE_OWNER)) {
  throw new Error('Invalid installed Goal Update ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_RESULT_OWNER)) {
  throw new Error('Invalid installed Work Result ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_STATUS_OWNER)) {
  throw new Error('Invalid installed Work Status ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_FINISH_OWNER)) {
  throw new Error('Invalid installed Work Finish ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_STOP_OWNER)) {
  throw new Error('Invalid installed Work Stop ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_CANCEL_OWNER)) {
  throw new Error('Invalid installed Work Cancel ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_BEGIN_OWNER)) {
  throw new Error('Invalid installed Work Begin ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_PLAN_OWNER)) {
  throw new Error('Invalid installed Work Plan ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_CONTEXT_OWNER)) {
  throw new Error('Invalid installed Work Context ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_WORK_HISTORY_OWNER)) {
  throw new Error('Invalid installed Work History ownership declaration.');
}
if (!['unselected', ...searchOwners].includes(INSTALLED_SEARCH_OWNER)) {
  throw new Error('Invalid installed Search ownership declaration.');
}
if (!['unselected', 'linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_SNAPSHOT_OWNER)) {
  throw new Error('Invalid installed Snapshot ownership declaration.');
}
if (!['unselected', 'linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_PROCESS_LIST_OWNER)) {
  throw new Error('Invalid installed Process List ownership declaration.');
}
if (!['unselected', 'linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_PROCESS_READ_OWNER)) {
  throw new Error('Invalid installed Process Read ownership declaration.');
}
if (!['unselected', 'linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_PROCESS_WRITE_OWNER)) {
  throw new Error('Invalid installed Process Write ownership declaration.');
}
if (!['unselected', 'linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_PROCESS_START_OWNER)) {
  throw new Error('Invalid installed Process Start ownership declaration.');
}
if (!['unselected', 'linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_PROCESS_STOP_OWNER)) {
  throw new Error('Invalid installed Process Stop ownership declaration.');
}
if (!['unselected', 'linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_REPLAY_OWNER)) {
  throw new Error('Invalid installed Replay ownership declaration.');
}
const INSTALL_OWNERS: ReadonlySet<InstalledTool> = new Set<InstalledTool>([
  ...(['linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_READ_OWNER) ? ['relai_read' as const] : []),
  ...(['linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_SNAPSHOT_OWNER) ? ['relai_snapshot' as const] : []),
  ...(['linux-x64-npm-rust', 'linux-x64-deb-rust'].includes(INSTALLED_REPLAY_OWNER) ? ['relai_changes' as const] : [])
]);

function usesReadHandoff(tool: InstalledTool): boolean {
  return tool === 'relai_read' || tool === 'relai_snapshot' || tool === 'relai_changes';
}

export function hasInstalledWorkReader(): boolean {
  return hasInstalledWorkHistory() || hasInstalledGoalStatus() || hasInstalledGoalPause() || hasInstalledGoalStop() || hasInstalledGoalResume() || hasInstalledGoalUpdate() || searchOwners.includes(INSTALLED_SEARCH_OWNER)
    || [...INSTALL_OWNERS].some(usesReadHandoff);
}

// The one-shot Rust process owns skill inspection, precedence, budgets and
// revalidation. This transport holds only its private, size-limited cursor.
// Never copy user arguments here or a cursor to a public response or audit.
type SnapshotSlot = { expires: number; progress: string | undefined; busy: boolean };
const snapshotScans = new Map<string, SnapshotSlot>();
function snapshotTurn(key: string) {
  const now = Date.now();
  for (const [other, row] of snapshotScans) {
    if (!row.busy && row.expires <= now) snapshotScans.delete(other);
  }
  const previous = snapshotScans.get(key);
  if (previous?.busy || (!previous && snapshotScans.size >= 8)) {
    return { progress:'busy', finish:(_ok: boolean, _progress?: string) => {} };
  }
  const slot = { expires:now + 60_000, progress:previous?.progress, busy:true };
  snapshotScans.set(key,slot);
  return { progress:slot.progress, finish:(ok: boolean, progress?: string) => {
    if (snapshotScans.get(key) !== slot) return;
    if (!ok && previous) snapshotScans.set(key,previous);
    else if (ok && progress) snapshotScans.set(key,{ expires:Date.now() + 60_000, progress, busy:false });
    else snapshotScans.delete(key);
  } };
}
// An actual private artifact can be 100 MiB. Bound the encoded envelope,
// not the raw blob, so a legitimate maximum-size resource is not truncated.
const JSON_LIMIT = 4 * Math.ceil(100 * 1024 * 1024 / 3) + 16 * 1024;
const WORK_INTENT_LIMIT = 16 * 1024;
type Context = { principal?: unknown; signal?: AbortSignal; deadlineAtMs?: number };
type ReadyScope = Readonly<{
  workspaceAlias: string;
  workId: string | null;
  workPhase: 'independent' | 'active' | 'terminal' | 'host';
  clearRevision: number | null;
}>;

export function isInstalledRustBinding(name: string, args: Record<string, unknown> = {}): name is InstalledTool {
  if (name === 'relai_search' && searchOwners.includes(INSTALLED_SEARCH_OWNER)) {
    return getCatalogAction(name, args)?.action === 'text';
  }
  if (name === 'relai_process') return (args.action === 'list' && INSTALLED_PROCESS_LIST_OWNER !== 'unselected')
    || (args.action === 'read' && INSTALLED_PROCESS_READ_OWNER !== 'unselected')
    || (args.action === 'write' && INSTALLED_PROCESS_WRITE_OWNER !== 'unselected')
    || (args.action === 'start' && INSTALLED_PROCESS_START_OWNER !== 'unselected')
    || (args.action === 'stop' && INSTALLED_PROCESS_STOP_OWNER !== 'unselected');
  if (!INSTALL_OWNERS.has(name as InstalledTool)) return false;
  if (name === 'relai_changes') {
    const action = getCatalogAction(name, args)?.action;
    return action === 'replay' || action === 'checkpoint' || action === 'diff' || action === 'tidy_plan' || action === 'tidy_run' || action === 'restore';
  }
  return true;
}


type InstalledCall = Extract<InstalledRequest, {method: 'tools/call'}>;

// History enters through its existing authorized control-plane queue, not
// through the early Read/Snapshot interception or a second Work lifecycle.
export function hasInstalledWorkHistory(): boolean {
  return searchOwners.includes(INSTALLED_WORK_HISTORY_OWNER);
}
function isHistory(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'history' && hasInstalledWorkHistory();
}

export function hasInstalledGoalStatus(): boolean {
  return searchOwners.includes(INSTALLED_GOAL_STATUS_OWNER);
}
function isGoalStatus(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'goal_status' && hasInstalledGoalStatus();
}
export function hasInstalledGoalPause(): boolean {
  return searchOwners.includes(INSTALLED_GOAL_PAUSE_OWNER);
}
function isGoalPause(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'goal_pause' && hasInstalledGoalPause();
}
export function hasInstalledGoalStop(): boolean {
  return searchOwners.includes(INSTALLED_GOAL_STOP_OWNER);
}
function isGoalStop(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'goal_stop' && hasInstalledGoalStop();
}
export function hasInstalledGoalResume(): boolean {
  return searchOwners.includes(INSTALLED_GOAL_RESUME_OWNER);
}
function isGoalResume(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'goal_resume' && hasInstalledGoalResume();
}
export function hasInstalledGoalUpdate(): boolean {
  return searchOwners.includes(INSTALLED_GOAL_UPDATE_OWNER);
}
function isGoalUpdate(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'goal_update' && hasInstalledGoalUpdate();
}

function isResult(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'result' && searchOwners.includes(INSTALLED_WORK_RESULT_OWNER);
}

function isCommit(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_publish'
    && request.arguments.action === 'commit';
}

function isPush(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_publish'
    && request.arguments.action === 'push';
}

function isDraftPr(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_publish'
    && request.arguments.action === 'draft_pr';
}

function isEdit(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_edit';
}

function isRestore(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_changes'
    && getCatalogAction(request.tool, request.arguments)?.action === 'restore';
}

function isDiff(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_changes'
    && getCatalogAction(request.tool, request.arguments)?.action === 'diff';
}

function isTidyRun(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_changes'
    && getCatalogAction(request.tool, request.arguments)?.action === 'tidy_run';
}

function isTidyPlan(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_changes'
    && getCatalogAction(request.tool, request.arguments)?.action === 'tidy_plan';
}

function isCheckpoint(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_changes'
    && request.arguments.action === 'checkpoint';
}

function isWorkStatus(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'status' && searchOwners.includes(INSTALLED_WORK_STATUS_OWNER);
}

function isWorkFinish(request: InstalledRequest, action?: 'finish' | 'complete'): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && (action ? request.arguments.action === action
      : request.arguments.action === 'finish' || request.arguments.action === 'complete')
    && searchOwners.includes(INSTALLED_WORK_FINISH_OWNER);
}
function isWorkStop(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'stop' && searchOwners.includes(INSTALLED_WORK_STOP_OWNER);
}
function isWorkCancel(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'cancel' && searchOwners.includes(INSTALLED_WORK_CANCEL_OWNER);
}
export function hasInstalledWorkBegin(): boolean {
  return searchOwners.includes(INSTALLED_WORK_BEGIN_OWNER);
}
function isWorkBegin(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'begin' && hasInstalledWorkBegin();
}
function isWorkPlan(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'plan' && searchOwners.includes(INSTALLED_WORK_PLAN_OWNER);
}

function isUiReload(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui'
    && request.arguments.action === 'reload';
}

function isUiStart(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui'
    && request.arguments.action === 'start';
}

function isUiInteract(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui'
    && request.arguments.action === 'interact';
}

function isUiNavigate(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui'
    && request.arguments.action === 'navigate';
}

function isUiScreenshot(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui'
    && request.arguments.action === 'screenshot';
}

function isUiSnapshot(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui'
    && request.arguments.action === 'snapshot';
}

function isUiConsole(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui' && request.arguments.action === 'console';
}

function isUiNetwork(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui' && request.arguments.action === 'network';
}

function isUiViewport(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui'
    && request.arguments.action === 'viewport';
}

function isUiStop(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_ui'
    && request.arguments.action === 'stop';
}

function isBrowserHandoff(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser' && request.arguments.action === 'handoff';
}

function isBrowserNavigate(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'navigate';
}

function isBrowserOpenTab(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser' && request.arguments.action === 'open_tab';
}

function isBrowserResume(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser' && request.arguments.action === 'resume';
}

function isBrowserStart(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'start';
}
function isBrowserInteract(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser' && request.arguments.action === 'interact';
}

function isBrowserDownload(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'download';
}

function isBrowserUpload(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser' && request.arguments.action === 'upload';
}

function isBrowserStatus(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'status';
}

function isBrowserTabs(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'tabs';
}

function isBrowserStop(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'stop';
}

function isBrowserCloseTab(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'close_tab';
}

function isBrowserScreenshot(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'screenshot';
}

function isBrowserSnapshot(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_browser'
    && request.arguments.action === 'snapshot';
}

function isCompose(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_compose';
}

function isComputerStatus(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_computer'
    && request.arguments.action === 'status';
}

function isComputerApp(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_computer'
    && (request.arguments.action === 'approve_app' || request.arguments.action === 'revoke_app');
}

function isComputerBatch(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_computer' && request.arguments.action === 'batch';
}

function isDesktopReveal(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_desktop' && request.arguments.action === 'reveal_path';
}

function isDesktopApplication(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_desktop' && request.arguments.action === 'launch_application';
}

function isDesktopOpenPath(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_desktop' && request.arguments.action === 'open_path';
}

function isDesktopLaunch(request: InstalledRequest): boolean {
  return isDesktopOpenUri(request) || isDesktopReveal(request) || isDesktopOpenPath(request) || isDesktopApplication(request);
}

function isDesktopOpenUri(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_desktop' && request.arguments.action === 'open_uri';
}

function isComputerDisplays(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_computer' && request.arguments.action === 'displays';
}

function isComputerStop(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_computer'
    && request.arguments.action === 'stop';
}

function isWorkContext(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_work'
    && request.arguments.action === 'context' && searchOwners.includes(INSTALLED_WORK_CONTEXT_OWNER);
}

function isSemanticSearch(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_search' && request.arguments.action === 'semantic';
}

function isIndexedObservation(request: InstalledRequest): boolean {
  if (isSemanticSearch(request)) return true;
  return request.method === 'tools/call' && request.tool === 'relai_inspect'
    && (request.arguments.action === 'impact' || request.arguments.action === 'diagnostics' || request.arguments.action === 'symbol' || request.arguments.action === 'trace' || request.arguments.action === 'related' || request.arguments.action === 'architecture' || request.arguments.action === 'audit' || request.arguments.action === 'hover'
      || request.arguments.action === 'references' || request.arguments.action === 'definition' || request.arguments.action === 'implementation');
}

function isTextSearch(request: InstalledRequest): boolean {
  return request.method === 'tools/call' && request.tool === 'relai_search'
    && getCatalogAction('relai_search', request.arguments)?.action === 'text';
}

function isWorkLeasedAction(request: InstalledRequest): request is InstalledCall {
  return request.method === 'tools/call' && (usesReadHandoff(request.tool) || isTextSearch(request) || isDraftPr(request) || isCommit(request) || isPush(request) || isEdit(request));
}

function searchHintQuery(input: unknown) {
  const labels = (value: unknown, max: number): value is string[] => Array.isArray(value) && value.length <= max
    && value.every(item => typeof item === 'string' && item && !item.includes('\0')
      && !item.includes('\\') && !item.split('/').some(part => !part || part === '.' || part === '..')
      && Buffer.byteLength(item) <= 4120)
    && new Set(value).size === value.length;
  if (!object(input) || Object.keys(input).length !== 3 || typeof input.graph !== 'boolean'
    || !labels(input.labels, 1000) || !input.labels.length || !labels(input.packages, 2000)) {
    throw refusal('NATIVE_SEARCH_HINTS_UNAVAILABLE');
  }
  return {labels:input.labels, packages:input.packages, graph:input.graph};
}

const RESOURCE_REFUSALS = Object.freeze({
  ARTIFACT_RESOURCE_UNAVAILABLE:'Rel.AI artifact resource is unavailable.',
  ARTIFACT_RESOURCE_EXPIRED:'Rel.AI artifact resource has expired.',
  ARTIFACT_RESOURCE_STALE:'Rel.AI artifact changed after the resource link was created. Request a fresh relai_read asResource link.'
});
const PUSH_REFUSALS = Object.freeze({
  PUBLISH_PUSH_REMOTE_INVALID:'Git push requires a safe configured remote name.',
  PUBLISH_PUSH_REMOTE_NOT_CONFIGURED:'The requested Git remote is not configured in this repository.',
  PUBLISH_PUSH_REMOTE_UNSAFE:'The configured remote has a missing, invalid or unsafe push URL.',
  PUBLISH_PUSH_BRANCH_INVALID:'Git push requires a plain branch name, not an option or refspec.',
  PUBLISH_PUSH_HEAD_UNAVAILABLE:'Git push could not resolve the current HEAD commit.',
  PUBLISH_PUSH_OUTCOME_UNKNOWN:'Git push outcome could not be verified. Inspect the configured remote and any upstream change before retrying.'
});
function refusal(code = 'NATIVE_ACTION_UNAVAILABLE', method?: InstalledRequest['method']): Error {
  const resourceMessage = method === 'resources/read' && Object.hasOwn(RESOURCE_REFUSALS,code)
    ? RESOURCE_REFUSALS[code as keyof typeof RESOURCE_REFUSALS] : undefined;
  const pushMessage = Object.hasOwn(PUSH_REFUSALS,code) ? PUSH_REFUSALS[code as keyof typeof PUSH_REFUSALS] : undefined;
  return Object.assign(new Error(resourceMessage ?? pushMessage ?? (code === 'AUTHORIZATION_DENIED'
    ? 'The installed native action did not authorize this request.'
    : 'The installed native action could not complete this request.')), { code, retryable: false });
}

const OWNER_ENV = ['HOME', 'REL_AI_MCP_CONFIG', 'REL_AI_MCP_STATE_DIR', 'REL_AI_REQUEST_STATE_KEY'] as const;
const startupDebug = Boolean(process.env.NODE_DEBUG);
function profileEnvironment(withDisplay = false, withOpenUri = false, withReveal = false): NodeJS.ProcessEnv {
  // Node's spawn debugger can print envPairs. A real configured signing key
  // must not be logged, or replaced with a different on-disk key.
  if (process.env.REL_AI_REQUEST_STATE_KEY && (startupDebug || process.env.NODE_DEBUG)) throw refusal();
  // These are the same owner-selected process startup values, never fields
  // from a tool, resource URI, authorization header, or renderer operation.
  return {
    ...Object.fromEntries(OWNER_ENV.flatMap(key => process.env[key] === undefined ? [] : [[key, process.env[key]]])),
    ...(withDisplay && ownedDisplayStartupEnvironment()),
    ...(withOpenUri && ownedOpenUriStartupEnvironment()),
    ...(withReveal && ownedRevealStartupEnvironment())
  };
}

function object(value: unknown): value is Record<string, unknown> {
  return Boolean(value && typeof value === 'object' && !Array.isArray(value));
}

// Serialization only. Rust already chose the exact UTF-16 prefix. A cut
// through a scalar cannot be encoded in a Rust UTF-8 String; restore just
// that final code unit, never interpreting markers in arbitrary user data.
function decodeSnapshotPrefixes(body: Record<string, unknown>) {
  const restore = (value: unknown, cap: number) => {
    if (typeof value === 'string') return value;
    if (!object(value) || Object.keys(value).length !== 2 || typeof value.prefix !== 'string'
      || value.prefix.length !== cap - 1 || typeof value.lastHighSurrogate !== 'number'
      || !Number.isInteger(value.lastHighSurrogate)
      || value.lastHighSurrogate < 0xd800 || value.lastHighSurrogate > 0xdbff) throw refusal();
    return value.prefix + String.fromCharCode(value.lastHighSurrogate);
  };
  if (object(body.manifestContents)) {
    for (const [name, prefix] of Object.entries(body.manifestContents)) {
      body.manifestContents[name] = restore(prefix, 20_000);
    }
  }
  if (Array.isArray(body.skills)) {
    for (const skill of body.skills) {
      if (!object(skill)) throw refusal();
      skill.description = restore(skill.description, 500);
    }
  }
}

// Only a reply from the pinned child carries a Work intent. Confirm that it
// addresses the same server principal and input-selected Work, but never
// choose the workspace, plan or files for the native action here.
function workIntent(
  request: InstalledRequest, principalFingerprint: string, value: unknown
): InstalledReadWorkScopeIntent {
  if (!isWorkLeasedAction(request)
    || !object(value) || typeof request.arguments.work_id !== 'string'
    || value.workId !== request.arguments.work_id.trim() || value.principalFingerprint !== principalFingerprint
    || ['workId', 'principalFingerprint', 'clearRevision', 'updatedAtMs', 'payloadSha256',
      'previousWorkspace', 'targetAlias'].some(field => !Object.hasOwn(value, field))
    || Object.keys(value).some(field => !['workId', 'principalFingerprint', 'clearRevision', 'updatedAtMs', 'payloadSha256',
      'previousWorkspace', 'targetAlias', 'taskProgress'].includes(field))
    || (value.taskProgress !== undefined && !object(value.taskProgress))) {
    throw refusal('NATIVE_WORK_SETTLEMENT_UNAVAILABLE');
  }
  return value as unknown as InstalledReadWorkScopeIntent;
}

function preEffectRefusal(value: Record<string, unknown>): boolean {
  return Object.keys(value).length === 3 && value.ok === false
    && typeof value.errorCode === 'string' && /^[A-Z0-9_]{1,80}$/.test(value.errorCode)
    && typeof value.error === 'string' && value.error.length > 0 && Buffer.byteLength(value.error) <= 3000;
}

function readyScope(request: InstalledRequest, value: unknown): ReadyScope {
  if (request.method !== 'tools/call' || !object(value) || Object.keys(value).length !== 4
    || typeof value.workspaceAlias !== 'string') throw refusal();
  if (request.tool === 'relai_ui') {
    const args = request.arguments;
    if ((!isUiNetwork(request) && !isUiConsole(request) && !isUiStop(request) && !isUiViewport(request) && !isUiSnapshot(request) && !isUiScreenshot(request) && !isUiInteract(request) && !isUiNavigate(request) && !isUiReload(request) && !isUiStart(request)) || !value.workspaceAlias || value.workspaceAlias !== args.workspace
      || value.workId !== args.work_id || value.clearRevision !== args.clearRevision || value.workPhase !== 'host') {
      throw refusal(isUiNetwork(request) ? 'NATIVE_UI_NETWORK_UNAVAILABLE' : isUiConsole(request) ? 'NATIVE_UI_CONSOLE_UNAVAILABLE' : isUiStart(request) ? 'NATIVE_UI_START_UNAVAILABLE' : isUiInteract(request) ? 'NATIVE_UI_INTERACT_UNAVAILABLE' : isUiNavigate(request) ? 'NATIVE_UI_NAVIGATE_UNAVAILABLE' : isUiScreenshot(request) ? 'NATIVE_UI_SCREENSHOT_UNAVAILABLE' : isUiReload(request) ? 'NATIVE_UI_RELOAD_UNAVAILABLE' : isUiSnapshot(request) ? 'NATIVE_UI_SNAPSHOT_UNAVAILABLE' : isUiViewport(request) ? 'NATIVE_UI_VIEWPORT_UNAVAILABLE' : 'NATIVE_UI_STOP_UNAVAILABLE');
    }
    return value as unknown as ReadyScope;
  }
  if (request.tool === 'relai_desktop') {
    const args = request.arguments;
    if (!isDesktopLaunch(request) || !value.workspaceAlias || value.workspaceAlias !== args.workspace
      || value.workId !== args.work_id || value.clearRevision !== args.clearRevision || value.workPhase !== 'host') throw refusal();
    return value as unknown as ReadyScope;
  }
  if (request.tool === 'relai_compose') {
    const args = request.arguments;
    if (value.workspaceAlias !== args.workspace || value.workId !== args.work_id
      || value.clearRevision !== args.clearRevision || value.workPhase !== 'host') throw refusal('NATIVE_COMPOSE_UNAVAILABLE');
    return value as unknown as ReadyScope;
  }
  if (request.tool === 'relai_computer' || request.tool === 'relai_browser') {
    const args = request.arguments;
    if ((!isComputerStatus(request) && !isComputerBatch(request) && !isComputerDisplays(request) && !isComputerStop(request) && !isComputerApp(request) && !isBrowserStatus(request) && !isBrowserTabs(request) && !isBrowserStart(request) && !isBrowserDownload(request) && !isBrowserUpload(request) && !isBrowserCloseTab(request) && !isBrowserNavigate(request) && !isBrowserStop(request) && !isBrowserHandoff(request) && !isBrowserResume(request) && !isBrowserOpenTab(request) && !isBrowserSnapshot(request) && !isBrowserScreenshot(request) && !isBrowserInteract(request)) || value.workspaceAlias !== args.workspace || !value.workspaceAlias
      || value.workId !== args.work_id || value.clearRevision !== args.clearRevision || value.workPhase !== 'host') {
      throw refusal(isBrowserStart(request) ? 'NATIVE_BROWSER_START_UNAVAILABLE'
        : isBrowserDownload(request) ? 'NATIVE_BROWSER_DOWNLOAD_UNAVAILABLE'
        : isBrowserOpenTab(request) ? 'NATIVE_BROWSER_OPEN_TAB_UNAVAILABLE'
        : isBrowserStop(request) ? 'NATIVE_BROWSER_STOP_UNAVAILABLE'
        : isBrowserCloseTab(request) ? 'NATIVE_BROWSER_CLOSE_TAB_UNAVAILABLE'
        : isBrowserNavigate(request) ? 'NATIVE_BROWSER_NAVIGATE_UNAVAILABLE'
        : isBrowserResume(request) ? 'NATIVE_BROWSER_RESUME_UNAVAILABLE'
        : isBrowserHandoff(request) ? 'NATIVE_BROWSER_HANDOFF_UNAVAILABLE'
        : isBrowserSnapshot(request) ? 'NATIVE_BROWSER_SNAPSHOT_UNAVAILABLE'
        : isBrowserUpload(request) ? 'NATIVE_BROWSER_UPLOAD_UNAVAILABLE'
        : isBrowserScreenshot(request) ? 'NATIVE_BROWSER_SCREENSHOT_UNAVAILABLE'
        : isBrowserInteract(request) ? 'NATIVE_BROWSER_INTERACT_UNAVAILABLE'
        : isBrowserTabs(request) ? 'NATIVE_BROWSER_TABS_UNAVAILABLE'
        : request.tool === 'relai_browser' ? 'NATIVE_BROWSER_STATUS_UNAVAILABLE' : 'NATIVE_COMPUTER_STATUS_UNAVAILABLE');
    }
    return value as unknown as ReadyScope;
  }
  if (request.tool === 'relai_inspect' || isSemanticSearch(request)) {
    const args = request.arguments;
    if (!isIndexedObservation(request) || value.workspaceAlias !== args.workspace || !value.workspaceAlias
      || value.workId !== args.work_id || value.clearRevision !== args.clearRevision || value.workPhase !== 'host') {
      throw refusal('NATIVE_INSPECT_READINESS_UNAVAILABLE');
    }
    return value as unknown as ReadyScope;
  }
  if (request.tool === 'relai_validate') {
    const args = request.arguments;
    if ((args.action !== 'diagnostics' && args.action !== 'checks' && args.action !== 'http') || value.workspaceAlias !== args.workspace || !value.workspaceAlias
      || value.workId !== args.work_id || value.clearRevision !== args.clearRevision || value.workPhase !== 'host') {
      throw refusal(args.action === 'http' ? 'NATIVE_HTTP_PROBE_UNAVAILABLE'
        : args.action === 'checks' ? 'NATIVE_CHECKS_UNAVAILABLE' : 'NATIVE_DIAGNOSTICS_UNAVAILABLE');
    }
    return value as unknown as ReadyScope;
  }
  if (request.tool === 'relai_process' || isGoalStatus(request) || isGoalPause(request) || isGoalStop(request) || isGoalResume(request) || isGoalUpdate(request) || isResult(request) || isWorkStatus(request) || isWorkBegin(request) || isWorkPlan(request) || isWorkFinish(request) || isWorkStop(request) || isWorkCancel(request) || isWorkContext(request)) {
    const work = String(request.arguments.work_id || '').trim();
    if (value.workspaceAlias !== String(request.arguments.workspace || '').trim() || value.workId !== (work || null)
      || value.clearRevision !== null || value.workPhase !== 'host') throw refusal();
    return value as unknown as ReadyScope;
  }
  if (!value.workspaceAlias) throw refusal();
  const workId = typeof request.arguments.work_id === 'string' ? request.arguments.work_id.trim() : '';
  if (value.workPhase === 'independent' && value.workId === null && value.clearRevision === null && !workId) {
    return value as unknown as ReadyScope;
  }
  if ((value.workPhase === 'active' || value.workPhase === 'terminal')
    && value.workId === workId && workId && Number.isSafeInteger(value.clearRevision)
    && Number(value.clearRevision) >= 0) {
    return value as unknown as ReadyScope;
  }
  throw refusal('NATIVE_WORK_SETTLEMENT_UNAVAILABLE');
}

type NativeReadDispatch = Readonly<{
  method: InstalledRequest['method']; transport: 'stdio' | 'streamable-http'; routedBinding: 'relai_ui:network' | 'relai_ui:console' | 'relai_ui:start' | 'relai_read:default' | 'relai_snapshot:default' | 'relai_search:text' | 'relai_search:semantic' | 'relai_process:list' | 'relai_process:read' | 'relai_process:write' | 'relai_process:start' | 'relai_process:stop' | 'relai_publish:commit' | 'relai_publish:push' | 'relai_publish:draft_pr' | 'relai_changes:diff' | 'relai_changes:restore' | 'relai_edit:default' | 'relai_changes:tidy_plan' | 'relai_changes:tidy_run' | 'relai_changes:checkpoint' | 'relai_changes:replay' | 'relai_work:history' | 'relai_work:goal_status' | 'relai_work:goal_pause' | 'relai_work:goal_stop' | 'relai_work:goal_resume' | 'relai_work:goal_update' | 'relai_compose:default' | 'relai_computer:status' | 'relai_computer:batch' | 'relai_computer:displays' | 'relai_desktop:open_uri' | 'relai_desktop:reveal_path' | 'relai_desktop:open_path' | 'relai_desktop:launch_application' | 'relai_computer:stop' | 'relai_computer:approve_app' | 'relai_computer:revoke_app' | 'relai_ui:stop' | 'relai_ui:viewport' | 'relai_ui:interact' | 'relai_ui:navigate' | 'relai_ui:screenshot' | 'relai_ui:snapshot' | 'relai_ui:reload' | 'relai_browser:status' | 'relai_browser:tabs' | 'relai_browser:start' | 'relai_browser:download' | 'relai_browser:upload' | 'relai_browser:snapshot' | 'relai_browser:screenshot' | 'relai_browser:interact' | 'relai_browser:open_tab' | 'relai_browser:stop' | 'relai_browser:navigate' | 'relai_browser:handoff' | 'relai_browser:resume' | 'relai_browser:close_tab' | 'relai_inspect:diagnostics' | 'relai_inspect:symbol' | 'relai_inspect:trace' | 'relai_inspect:related' | 'relai_inspect:architecture' | 'relai_inspect:audit' | 'relai_inspect:hover' | 'relai_inspect:references' | 'relai_inspect:definition' | 'relai_inspect:impact' | 'relai_inspect:implementation' | 'relai_validate:http' | 'relai_validate:checks' | 'relai_validate:diagnostics' | 'relai_work:result' | 'relai_work:status' | 'relai_work:begin' | 'relai_work:plan' | 'relai_work:finish' | 'relai_work:complete' | 'relai_work:stop' | 'relai_work:cancel' | 'relai_work:context';
}>;

function readDispatchReceipt(value: unknown, request: InstalledRequest, role: InstalledTransport): NativeReadDispatch {
  const transport = role === 'stdio' ? 'stdio' : role === 'authenticated-http' ? 'streamable-http' : null;
  const processList = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'list';
  const diagnostics = request.method === 'tools/call' && request.tool === 'relai_validate'
    && request.arguments.action === 'diagnostics';
  const processRead = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'read';
  const processWrite = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'write';
  const processStart = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'start';
  const processStop = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'stop';
  const checks = request.method === 'tools/call' && request.tool === 'relai_validate'
    && request.arguments.action === 'checks';
  const httpProbe = request.method === 'tools/call' && request.tool === 'relai_validate'
    && request.arguments.action === 'http';
  const routedBinding = isUiStart(request) ? 'relai_ui:start'
    : isUiInteract(request) ? 'relai_ui:interact'
    : isUiNavigate(request) ? 'relai_ui:navigate'
    : isUiScreenshot(request) ? 'relai_ui:screenshot'
    : isUiReload(request) ? 'relai_ui:reload'
    : isUiSnapshot(request) ? 'relai_ui:snapshot'
    : isUiConsole(request) ? 'relai_ui:console'
    : isUiNetwork(request) ? 'relai_ui:network'
    : isUiViewport(request) ? 'relai_ui:viewport'
    : isUiStop(request) ? 'relai_ui:stop'
    : isBrowserSnapshot(request) ? 'relai_browser:snapshot'
    : isBrowserScreenshot(request) ? 'relai_browser:screenshot'
    : isBrowserTabs(request) ? 'relai_browser:tabs'
    : isBrowserUpload(request) ? 'relai_browser:upload'
    : isBrowserOpenTab(request) ? 'relai_browser:open_tab'
    : isBrowserStop(request) ? 'relai_browser:stop'
    : isBrowserCloseTab(request) ? 'relai_browser:close_tab'
    : isBrowserNavigate(request) ? 'relai_browser:navigate'
    : isBrowserHandoff(request) ? 'relai_browser:handoff'
    : isBrowserResume(request) ? 'relai_browser:resume'
    : isBrowserStart(request) ? 'relai_browser:start'
    : isBrowserDownload(request) ? 'relai_browser:download'
    : isBrowserInteract(request) ? 'relai_browser:interact'
    : isBrowserStatus(request) ? 'relai_browser:status'
    : isCompose(request) ? 'relai_compose:default'
    : isComputerStatus(request) ? 'relai_computer:status'
    : isComputerBatch(request) ? 'relai_computer:batch'
    : isDesktopReveal(request) ? 'relai_desktop:reveal_path'
    : isDesktopOpenPath(request) ? 'relai_desktop:open_path'
    : isDesktopApplication(request) ? 'relai_desktop:launch_application'
    : isDesktopOpenUri(request) ? 'relai_desktop:open_uri'
    : isComputerDisplays(request) ? 'relai_computer:displays'
    : isComputerStop(request) ? 'relai_computer:stop'
    : isComputerApp(request) && request.method === 'tools/call'
      ? request.arguments.action === 'approve_app' ? 'relai_computer:approve_app' : 'relai_computer:revoke_app'
    : isSemanticSearch(request) ? 'relai_search:semantic'
    : isIndexedObservation(request)
    ? request.method === 'tools/call' && request.arguments.action === 'impact' ? 'relai_inspect:impact'
      : request.method === 'tools/call' && request.arguments.action === 'implementation' ? 'relai_inspect:implementation'
      : request.method === 'tools/call' && request.arguments.action === 'definition' ? 'relai_inspect:definition'
      : request.method === 'tools/call' && request.arguments.action === 'hover' ? 'relai_inspect:hover'
      : request.method === 'tools/call' && request.arguments.action === 'references' ? 'relai_inspect:references'
      : request.method === 'tools/call' && request.arguments.action === 'trace' ? 'relai_inspect:trace'
      : request.method === 'tools/call' && request.arguments.action === 'related' ? 'relai_inspect:related'
      : request.method === 'tools/call' && request.arguments.action === 'architecture' ? 'relai_inspect:architecture'
      : request.method === 'tools/call' && request.arguments.action === 'audit' ? 'relai_inspect:audit'
      : request.method === 'tools/call' && request.arguments.action === 'symbol' ? 'relai_inspect:symbol' : 'relai_inspect:diagnostics'
    : httpProbe ? 'relai_validate:http' : checks ? 'relai_validate:checks' : diagnostics ? 'relai_validate:diagnostics' : processWrite ? 'relai_process:write' : processStart ? 'relai_process:start' : processStop ? 'relai_process:stop' : processRead ? 'relai_process:read' : processList ? 'relai_process:list' : isHistory(request) ? 'relai_work:history'
    : isGoalStatus(request) ? 'relai_work:goal_status'
    : isGoalPause(request) ? 'relai_work:goal_pause'
    : isGoalStop(request) ? 'relai_work:goal_stop'
    : isGoalResume(request) ? 'relai_work:goal_resume'
    : isGoalUpdate(request) ? 'relai_work:goal_update'
    : isResult(request) ? 'relai_work:result'
    : isWorkStatus(request) ? 'relai_work:status'
    : isWorkBegin(request) ? 'relai_work:begin'
    : isWorkPlan(request) ? 'relai_work:plan'
    : isWorkFinish(request,'complete') ? 'relai_work:complete'
    : isWorkFinish(request) ? 'relai_work:finish'
    : isWorkStop(request) ? 'relai_work:stop'
    : isWorkCancel(request) ? 'relai_work:cancel'
    : isWorkContext(request) ? 'relai_work:context'
    : isTextSearch(request) ? 'relai_search:text'
    : isCommit(request) ? 'relai_publish:commit'
    : isPush(request) ? 'relai_publish:push'
    : isDraftPr(request) ? 'relai_publish:draft_pr'
    : isEdit(request) ? 'relai_edit:default'
    : isRestore(request) ? 'relai_changes:restore'
    : isDiff(request) ? 'relai_changes:diff'
    : isTidyRun(request) ? 'relai_changes:tidy_run'
    : isTidyPlan(request) ? 'relai_changes:tidy_plan'
    : isCheckpoint(request) ? 'relai_changes:checkpoint'
    : request.method === 'tools/call' && request.tool === 'relai_changes' ? 'relai_changes:replay'
    : request.method === 'tools/call' && request.tool === 'relai_snapshot' ? 'relai_snapshot:default' : 'relai_read:default';
  if (!transport || (request.method === 'tools/call' && !processList && !processRead && !processWrite && !processStart && !processStop && !diagnostics && !checks && !httpProbe && !isCompose(request) && !isUiNetwork(request) && !isUiConsole(request) && !isUiStop(request) && !isUiViewport(request) && !isUiSnapshot(request) && !isUiScreenshot(request) && !isUiInteract(request) && !isUiNavigate(request) && !isUiReload(request) && !isUiStart(request) && !isComputerStatus(request) && !isComputerBatch(request) && !isComputerDisplays(request) && !isComputerStop(request) && !isComputerApp(request) && !isBrowserStatus(request) && !isBrowserTabs(request) && !isBrowserStart(request) && !isBrowserDownload(request) && !isBrowserUpload(request) && !isBrowserCloseTab(request) && !isBrowserNavigate(request) && !isBrowserStop(request) && !isBrowserHandoff(request) && !isBrowserResume(request) && !isBrowserOpenTab(request) && !isBrowserSnapshot(request) && !isBrowserScreenshot(request) && !isBrowserInteract(request) && !isDesktopLaunch(request) && !isIndexedObservation(request) && !isHistory(request) && !isGoalStatus(request) && !isGoalPause(request) && !isGoalStop(request) && !isGoalResume(request) && !isGoalUpdate(request) && !isResult(request) && !isWorkStatus(request) && !isWorkBegin(request) && !isWorkPlan(request) && !isWorkFinish(request) && !isWorkStop(request) && !isWorkCancel(request) && !isWorkContext(request) && !isWorkLeasedAction(request))
    || !object(value) || Object.keys(value).length !== 3 || value.method !== request.method
    || value.transport !== transport || value.routedBinding !== routedBinding) throw refusal();
  return { method:request.method, transport, routedBinding };
}

export function invokeInstalledDefaultAction(config: Record<string, unknown>, request: InstalledRequest, context: Context) {
  if (request.method === 'tools/call' && Object.hasOwn(request, 'snapshotBootstrap')) throw refusal();
  // An observer cannot turn on a binding or ask the host to label a private
  // fixture as production. Both actual public ingress paths use this table.
  const selected = request.method === 'tools/call'
    ? isInstalledRustBinding(request.tool, request.arguments) : isInstalledRustBinding('relai_read');
  if (!selected || isCommit(request) || isPush(request) || isEdit(request) || isDraftPr(request) || isDiff(request) || isRestore(request) || isTidyPlan(request) || isTidyRun(request) || (request.method === 'tools/call' && request.tool === 'relai_process')) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const traceDispatch = process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1'
    && (request.method === 'resources/read' || isWorkLeasedAction(request));
  return invokeInstalledAction(config, request, context, traceDispatch);
}

export function invokeInstalledRustAction(config: Record<string, unknown>, request: InstalledRequest, context: Context) {
  if (request.method === 'tools/call' && (Object.hasOwn(request, 'snapshotBootstrap') || request.tool === 'relai_work')) throw refusal();
  return invokeInstalledAction(config, request, context, false);
}

// Work.context enters only from the existing authorized Work operation.
// The host keeps the first-bind writer; Rust owns the whole public action.
export async function invokeInstalledWorkContext(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {session?: {workspace?: string}}}
) {
  if (!searchOwners.includes(INSTALLED_WORK_CONTEXT_OWNER)) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = String(args.workspace || context.requestTaskContext?.session?.workspace || '').trim();
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_CONTEXT, workspace});
  if (!context.taskId || String(args.work_id || '').trim() !== context.taskId
    || (workspace && !context.authorizedWorkspaces?.includes(workspace))) throw refusal('AUTHORIZATION_DENIED');
  const { installedContextTurn } = await import('./installedContextSource.js');
  const source = installedContextTurn(config, args, context);
  return invokeInstalledAction(config, {
    method:'tools/call', tool:'relai_work', arguments:source.input
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1', source);
}

type ReviewTurn = {alias: string; workId: string | null};
type GitMutationTurn = ReviewTurn & {
  readonly gitMutationScope: 'commit' | 'push';
  readonly finishedGitMutation: boolean;
  observe: (input: unknown, signal: AbortSignal) => Promise<unknown>;
  finish: (value: Record<string, unknown>) => Record<string, unknown>;
};

// Called only inside the ordinary workspace WRITE queue. No arguments for
// Git, repository paths or user text are accepted on the private protocol.
export async function invokeInstalledCommit(
  config: Record<string, unknown>, project: {alias: string; path: string}, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}},
  create: (workId:string | null, authorize:() => void) => GitMutationTurn
) {
  return invokeInstalledGitMutation('commit', config, project, args, context, create);
}

export async function invokeInstalledPush(
  config: Record<string, unknown>, project: {alias: string; path: string}, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}},
  create: (workId:string | null, authorize:() => void) => GitMutationTurn
) {
  return invokeInstalledGitMutation('push', config, project, args, context, create);
}

async function invokeInstalledGitMutation(
  action: 'commit' | 'push', config: Record<string, unknown>, project: {alias: string; path: string},
  args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}},
  create: (workId:string | null, authorize:() => void) => GitMutationTurn
) {
  const alias = project.alias;
  const workId = String(context.taskId || '').trim() || null;
  if (!searchOwners.includes(INSTALLED_READ_OWNER) || !alias || !context.authorizedWorkspaces?.includes(alias)
    || (workId && (context.requestTaskContext?.taskId !== workId || (action === 'commit' && args._taskId !== workId)))
    || (args.work_id && String(args.work_id).trim() !== workId)) throw refusal('AUTHORIZATION_DENIED');
  const authorize = () => assertAuthorizedToolCall({principal:context.principal,operationName:action === 'push' ? OP.PUBLISH_PUSH : OP.PUBLISH_COMMIT,workspace:alias});
  authorize();
  const turn = create(workId,authorize);
  if (turn.alias !== alias || turn.workId !== workId || turn.gitMutationScope !== action) throw refusal();
  if (workId) await withTaskHistoryPersistenceBarrier(config,workId,() => {},context);
  return invokeInstalledAction(config, {
    method:'tools/call',tool:'relai_publish',
    arguments:{action,workspace:alias,...(workId && {work_id:workId})}
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
  undefined,undefined,undefined,undefined,turn);
}

type DiffTurn = ReviewTurn & {
  readonly finished: boolean; scope: string;
  observe: (input: unknown, signal: AbortSignal) => Promise<unknown>;
};

type ReviewReplyTurn = DiffTurn & {
  finish: (value: Record<string, unknown>) => Record<string, unknown>;
  after?: (value: Record<string, unknown>) => Promise<Record<string, unknown>>;
};

// Only the selected ordinary local draft owner can create this observation
// turn. No Git arguments or user-provided text become private authority.
export async function invokeInstalledDraftPr(
  config: Record<string, unknown>, project: {alias: string; path: string}, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}},
  create: (workId:string | null, authorize:() => void) => ReviewReplyTurn
) {
  const alias = project.alias;
  const workId = String(context.taskId || '').trim() || null;
  if (!searchOwners.includes(INSTALLED_READ_OWNER) || !alias
    || !context.authorizedWorkspaces?.includes(alias) || (workId && context.requestTaskContext?.taskId !== workId)
    || (args.work_id && String(args.work_id).trim() !== workId)) throw refusal('AUTHORIZATION_DENIED');
  const authorize = () => assertAuthorizedToolCall({principal:context.principal,operationName:OP.PUBLISH_DRAFT_PR,workspace:alias});
  authorize();
  const turn = create(workId,authorize);
  if (turn.alias !== alias || turn.workId !== workId || turn.scope !== 'draft_pr') throw refusal();
  if (workId) await withTaskHistoryPersistenceBarrier(config,workId,() => {},context);
  return invokeInstalledAction(config, {
    method:'tools/call',tool:'relai_publish',
    arguments:{action:'draft_pr',workspace:alias,...(workId && {work_id:workId})}
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
  undefined, undefined, undefined, undefined, turn);
}

// Edit enters only through its admitted WRITE queue. The ordinary direct
// filesystem override is the sole exception to a configured project alias.
export async function invokeInstalledEdit(
  config: Record<string,unknown>, project: {alias:string;path:string;directFilesystem?:boolean},
  args: Record<string,unknown>,
  context: Context & {taskId?:string;authorizedWorkspaces?:string[];requestTaskContext?:{taskId?:string};workspaceOverride?:unknown},
  create:(workId:string|null,authorize:()=>void)=>ReviewReplyTurn
) {
  const alias = project.alias;
  const workId = String(context.taskId || '').trim() || null;
  const direct = project.directFilesystem === true;
  const access = config.projectAccess;
  if (!INSTALL_OWNERS.has('relai_changes') || !alias
    || (direct ? alias !== '@filesystem' || context.workspaceOverride !== project || !object(access)
      || access.directFilesystem !== true : !context.authorizedWorkspaces?.includes(alias))
    || (workId && context.requestTaskContext?.taskId !== workId)
    || (args.work_id && String(args.work_id).trim() !== workId)) throw refusal('AUTHORIZATION_DENIED');
  const authorize = () => assertAuthorizedToolCall({principal:context.principal,operationName:OP.EDIT,workspace:direct?'':alias});
  authorize();
  const turn = create(workId,authorize);
  if (turn.alias !== alias || turn.workId !== workId || turn.scope !== 'edit' || !turn.after) throw refusal();
  if (workId) await withTaskHistoryPersistenceBarrier(config,workId,()=>{},context);
  return invokeInstalledAction(config,{
    method:'tools/call',tool:'relai_edit',
    arguments:{...(direct ? {root:project.path} : {workspace:alias}),...(workId && {work_id:workId})}
  },context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
  undefined,undefined,undefined,undefined,turn);
}

// Enter only from the ordinary authorized mutation queue, never from a
// private direct invocation. The host obtains one constrained Git turn.
export async function invokeInstalledRestore(
  config: Record<string, unknown>, project: {alias: string; path: string}, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}},
  create: (workId:string | null, authorize:() => void) => ReviewReplyTurn
) {
  const alias = project.alias;
  const workId = String(context.taskId || '').trim() || null;
  if (!isInstalledRustBinding('relai_changes',{action:'restore'}) || !alias
    || !context.authorizedWorkspaces?.includes(alias) || (workId && context.requestTaskContext?.taskId !== workId)
    || (args.work_id && String(args.work_id).trim() !== workId)) throw refusal('AUTHORIZATION_DENIED');
  const authorize = () => assertAuthorizedToolCall({principal:context.principal,operationName:OP.CHANGES_RESTORE,workspace:alias});
  authorize();
  const turn = create(workId,authorize);
  if (turn.alias !== alias || turn.workId !== workId || turn.scope !== 'restore') throw refusal();
  if (workId) await withTaskHistoryPersistenceBarrier(config,workId,() => {},context);
  return invokeInstalledAction(config, {
    method:'tools/call',tool:'relai_changes',
    arguments:{action:'restore',workspace:alias,...(workId && {work_id:workId})}
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
  undefined, undefined, undefined, undefined, turn);
}

// Only the ordinary admitted Changes handler can supply the private observer.
// Direct default invocation, including implicit Diff, has no such capability.
export async function invokeInstalledDiff(
  config: Record<string, unknown>, project: {alias: string; path: string}, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}}
) {
  const alias = project.alias;
  const workId = String(context.taskId || '').trim() || null;
  if (!isInstalledRustBinding('relai_changes',{action:'diff'}) || !alias
    || !context.authorizedWorkspaces?.includes(alias) || (workId && context.requestTaskContext?.taskId !== workId)
    || (args.work_id && String(args.work_id).trim() !== workId)) throw refusal('AUTHORIZATION_DENIED');
  const authorize = () => assertAuthorizedToolCall({principal:context.principal, operationName:OP.CHANGES_DIFF, workspace:alias});
  authorize();
  const {diffObservation} = await import('./installedDiffObservation.js');
  const turn: DiffTurn = diffObservation(config,project,args,workId,authorize);
  if (workId) await withTaskHistoryPersistenceBarrier(config,workId,() => {},context);
  return invokeInstalledAction(config, {
    method:'tools/call',tool:'relai_changes',
    arguments:{action:'diff', workspace:alias, ...(workId && {work_id:workId}),
      scope:args.scope, path:args.path, staged:args.staged, maxBytes:args.maxBytes, redactSensitive:args.redactSensitive}
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
  undefined, undefined, undefined, undefined, turn);
}

type TidyTurn = ReviewTurn & {
  readonly finishedTidy: boolean;
  readonly runId: string | null;
  readonly grantedPaths: string[];
  readonly journalReceipt?: {planId:string; candidateCount?:number; appliedCount?:number};
  planAtRisk: boolean;
  observe: (input: unknown, signal: AbortSignal) => Promise<unknown>;
};

// Enter only through the existing admitted workspace mutation queue. No
// plan or caller-selected path can bypass the WRITE gate or the Work lease.
export async function invokeInstalledTidyRun(
  config: Record<string, unknown>, project: {alias: string; path: string}, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}}
) {
  const alias = project.alias;
  const workId = String(context.taskId || '').trim();
  if (!isInstalledRustBinding('relai_changes',{action:'tidy_run'}) || !alias || !workId
    || !context.authorizedWorkspaces?.includes(alias) || context.requestTaskContext?.taskId !== workId
    || String(args.work_id || '').trim() !== workId) throw refusal('AUTHORIZATION_DENIED');
  const planId = args.planId;
  if (typeof planId !== 'string' || !/^tidy_[a-z0-9]{1,13}_[a-f0-9]{12}$/.test(planId)
    || args.dryRun !== undefined || args.apply !== undefined) throw refusal('INVALID_TOOL_ARGUMENTS');
  const authorize = () => assertAuthorizedToolCall({principal:context.principal,operationName:OP.CHANGES_TIDY_RUN,workspace:alias});
  authorize();
  const {tidyObservation} = await import('./installedTidyObservation.js');
  const turn: TidyTurn = tidyObservation(config,project,workId,authorize,planId);
  await withTaskHistoryPersistenceBarrier(config,workId,() => {},context);
  try {
    return await invokeInstalledAction(config, {
      method:'tools/call',tool:'relai_changes',arguments:{action:'tidy_run',workspace:alias,work_id:workId,planId}
    },context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,turn);
  } catch (error) {
    if (!turn.planAtRisk) throw error;
    throw Object.assign(new Error('Tidy changes may have occurred. Inspect the workspace before continuing.'),{
      code:'TIDY_RUN_OUTCOME_UNKNOWN',retryable:false,mutationEffect:'unknown',possibleChangedFiles:turn.grantedPaths
    });
  }
}

export async function invokeInstalledTidyPlan(
  config: Record<string, unknown>, project: {alias: string; path: string}, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}}
) {
  const alias = project.alias;
  const workId = String(context.taskId || '').trim();
  if (!isInstalledRustBinding('relai_changes',{action:'tidy_plan'}) || !alias || !workId
    || !context.authorizedWorkspaces?.includes(alias) || context.requestTaskContext?.taskId !== workId
    || String(args.work_id || '').trim() !== workId) throw refusal('AUTHORIZATION_DENIED');
  const authorize = () => assertAuthorizedToolCall({principal:context.principal,operationName:OP.CHANGES_TIDY_PLAN,workspace:alias});
  authorize();
  const {tidyObservation} = await import('./installedTidyObservation.js');
  const turn: TidyTurn = tidyObservation(config,project,workId,authorize);
  await withTaskHistoryPersistenceBarrier(config,workId,() => {},context);
  try {
    return await invokeInstalledAction(config, {
      method:'tools/call',tool:'relai_changes',
      arguments:{action:'tidy_plan',workspace:alias,work_id:workId,mode:args.mode,maxCandidates:args.maxCandidates}
    }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined, undefined, undefined, undefined, turn);
  } catch (error) {
    if (turn.planAtRisk) throw Object.assign(
      new Error('The tidy plan may have been saved. Do not repeat this operation.'),
      {code:'TIDY_PLAN_OUTCOME_UNKNOWN',retryable:false});
    throw error;
  }
}

type CheckpointTurn = {
  alias: string; workId: string | null; observe: (input: unknown, signal: AbortSignal) => Promise<unknown>;
  checkpointAtRisk: boolean;
};

// This runs in the same admitted queue turn as Diff. The installed owner
// re-authorizes the normalized workspace and holds a real Work read claim.
// There is no separately routable checkpoint producer or public host callback.
export async function invokeInstalledCheckpoint(
  config: Record<string, unknown>, project: {alias: string; path: string}, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]; requestTaskContext?: {taskId?: string}},
  observe: (signal: AbortSignal) => Promise<unknown>
) {
  const alias = project.alias;
  const workId = String(context.taskId || '').trim() || null;
  if (!isInstalledRustBinding('relai_changes',{action:'checkpoint'}) || !alias
    || !context.authorizedWorkspaces?.includes(alias) || (workId && context.requestTaskContext?.taskId !== workId)
    || (args.work_id && String(args.work_id).trim() !== workId)) throw refusal('AUTHORIZATION_DENIED');
  const authorize = () => {
    for (const operationName of [OP.CHANGES_CHECKPOINT, OP.CHANGES_DIFF]) {
      assertAuthorizedToolCall({principal:context.principal, operationName, workspace:alias});
    }
  };
  authorize();
  const scope = args.scope === 'workspace' || !workId ? 'workspace' : 'task';
  const turn: CheckpointTurn = {
    alias, workId, checkpointAtRisk:false,
    async observe(input,signal) {
      if (!object(input) || Object.keys(input).length !== 4 || input.workspace !== alias
        || input.workId !== workId || input.scope !== scope || typeof input.root !== 'string') throw refusal();
      const verify = () => {
        signal.throwIfAborted();
        authorize();
        if (realpathSync.native(project.path) !== input.root) throw refusal('REVIEW_CHECKPOINT_UNAVAILABLE');
      };
      verify();
      const review = await observe(signal);
      verify();
      return review;
    }
  };
  // No integrity initialization or Work mutation is allowed under the read
  // lease. The generic caller finished its write; wait for that producer.
  if (workId) await withTaskHistoryPersistenceBarrier(config,workId,() => {},context);
  try {
    return await invokeInstalledAction(config, {
      method:'tools/call',tool:'relai_changes',
      arguments:{action:'checkpoint', workspace:alias, ...(workId && {work_id:workId}),
        scope:args.scope, path:args.path, staged:args.staged, maxBytes:args.maxBytes, redactSensitive:args.redactSensitive}
    }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined, undefined, undefined, undefined, turn);
  } catch (error) {
    // Once Diff bytes have been handed to the issuer, a timeout, transport
    // loss, failed custody check or missing ack cannot prove non-publication.
    if (turn.checkpointAtRisk) throw Object.assign(
      new Error('The review checkpoint may have been saved. Do not repeat this operation.'),
      {code:'REVIEW_CHECKPOINT_OUTCOME_UNKNOWN',retryable:false});
    throw error;
  }
}

// Start stays in the same authorized mutation turn. No command, environment,
// stdin or executable is part of the native decision. Don't issue a successful
// dispatch until the original manager confirms the launch or reuse.
export function invokeInstalledProcessStart(
  config: Record<string, unknown>, metadata: Record<string, unknown>, context: Context & {taskId?: unknown},
  observe: () => ManagedProcessObservation, deferStart: (publish: () => void) => void
) {
  if (INSTALLED_PROCESS_START_OWNER === 'unselected'
    || String(metadata.work_id || '').trim() !== String(context.taskId || '').trim()) throw refusal('AUTHORIZATION_DENIED');
  const {workspace,work_id,independent,kind,purposeLength,lifecycle,pty,columns,rows,startupWaitMs,maxLogBytes,reuseExisting} = metadata;
  return invokeInstalledAction(config, {method:'tools/call',tool:'relai_process',arguments:{
    action:'start',workspace,work_id,independent,kind,purposeLength,lifecycle,pty,columns,rows,startupWaitMs,maxLogBytes,reuseExisting
  }}, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1', undefined,
  Object.assign(() => observe(), {deferStart}));
}

// Public Process List runs inside the single generic Work/queue turn. Its
// manager observation exists only after the canonical child requests it by
// entering running; public inputs never supply a roster or a second turn.
export function invokeInstalledProcessList(
  config: Record<string, unknown>, args: Record<string, unknown>, context: Context & { taskId?: unknown },
  observe: () => ManagedProcessObservation
) {
  if (INSTALLED_PROCESS_LIST_OWNER === 'unselected'
    || String(args.work_id || '').trim() !== String(context.taskId || '').trim()) throw refusal('AUTHORIZATION_DENIED');
  return invokeInstalledAction(config, {method:'tools/call',tool:'relai_process',arguments:{...args,action:'list'}},
    context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1', undefined, observe);
}

export function invokeInstalledProcessRead(
  config: Record<string, unknown>, args: Record<string, unknown>, context: Context & { taskId?: unknown },
  observe: (childClosed: Promise<void>) => Promise<ManagedProcessObservation>
) {
  if (INSTALLED_PROCESS_READ_OWNER === 'unselected'
    || String(args.work_id || '').trim() !== String(context.taskId || '').trim()) throw refusal('AUTHORIZATION_DENIED');
  return invokeInstalledAction(config, {method:'tools/call',tool:'relai_process',arguments:{...args,action:'read'}},
    context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1', undefined, observe);
}

// Only the live manager holds the controller. Once the admitted command
// reaches it, no transport or acknowledgment error retries the operation.
export async function invokeInstalledProcessStop(
  config: Record<string, unknown>, args: Record<string, unknown>, context: Context & {taskId?: unknown},
  observe: (childClosed: Promise<void>) => Promise<ProcessStopObservation>
) {
  if (INSTALLED_PROCESS_STOP_OWNER === 'unselected'
    || String(args.work_id || '').trim() !== String(context.taskId || '').trim()) throw refusal('AUTHORIZATION_DENIED');
  const turn: {observation?: ProcessStopObservation} = {};
  try {
    return await invokeInstalledAction(config, {method:'tools/call',tool:'relai_process',arguments:{...args,action:'stop'}},
      context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1', undefined,
      async closed => (turn.observation = await observe(closed)));
  } catch (error) {
    throw turn.observation?.stop.failure(error) ?? error;
  }
}

// The writer remains private to this already scheduled process turn. Only
// size/geometry and the existing scope fields are ever serialized.
export async function invokeInstalledProcessWrite(
  config: Record<string, unknown>, metadata: Record<string, unknown>, context: Context & {taskId?: unknown},
  observe: () => ProcessWriteObservation
) {
  if (INSTALLED_PROCESS_WRITE_OWNER === 'unselected' || Object.hasOwn(metadata,'input')
    || String(metadata.work_id || '').trim() !== String(context.taskId || '').trim()) throw refusal('AUTHORIZATION_DENIED');
  const turn: {observation?: ProcessWriteObservation} = {};
  try {
    return await invokeInstalledAction(config, {method:'tools/call',tool:'relai_process',arguments:{...metadata,action:'write'}},
      context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1', undefined,
      () => (turn.observation = observe()));
  } catch (error) {
    const failure = turn.observation?.write.failure(error) ?? error;
    // Preserve the original application errors for pre-delivery validation.
    if (failure === error && error instanceof Error && 'code' in error) {
      switch (error.code) {
        case 'PROCESS_INPUT_CLOSED': throw new Error(`Process ${String(metadata.processId).trim()} is not accepting input.`);
        case 'PROCESS_INPUT_REQUIRED': throw new Error('relai_process action "write" requires input or PTY columns+rows.');
        case 'PROCESS_INPUT_TOO_LARGE': throw new Error('Process input exceeds 1 MiB.');
        case 'PROCESS_RESIZE_NOT_PTY': throw new Error('PTY resize requires a running pty:true process.');
        case 'PROCESS_RESIZE_INCOMPLETE': throw new Error('PTY resize requires both columns and rows.');
      }
    }
    throw failure;
  }
}

// The ordinary Work queue has already checked the Work owner and applied
// any inline plan. A public caller cannot supply this session or principal.
type GoalContext = Context & {taskId?: unknown; authorizedWorkspaces?: string[];
  requestTaskContext?: {taskId?: unknown; session?: {workspace?: unknown}}};
type GoalMutation = Readonly<{
  conversationId?: string;
  settled(): void;
  admit(revision: unknown): void;
  atRisk: boolean;
  confirmed(revision: unknown): boolean;
  exchange(sequence: number, intent: Record<string, unknown>, owner: string, checkOpen: () => void): unknown;
}>;

export async function invokeInstalledGoalStatus(
  config: Record<string, unknown>, args: Record<string, unknown>, context: GoalContext
) {
  if (!hasInstalledGoalStatus()) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  return invokeInstalledGoalControl(config, args, context, 'goal_status');
}

export async function invokeInstalledGoalPause(
  config: Record<string, unknown>, args: Record<string, unknown>, context: GoalContext
) {
  if (!hasInstalledGoalPause()) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  return invokeInstalledGoalControl(config, args, context, 'goal_pause');
}

export async function invokeInstalledGoalStop(
  config: Record<string, unknown>, args: Record<string, unknown>, context: GoalContext
) {
  if (!hasInstalledGoalStop()) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  return invokeInstalledGoalControl(config, args, context, 'goal_stop');
}

export async function invokeInstalledGoalResume(
  config: Record<string, unknown>, args: Record<string, unknown>, context: GoalContext
) {
  if (!hasInstalledGoalResume()) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  return invokeInstalledGoalControl(config, args, context, 'goal_resume');
}

export async function invokeInstalledGoalUpdate(
  config: Record<string, unknown>, args: Record<string, unknown>, context: GoalContext
) {
  if (!hasInstalledGoalUpdate()) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  return invokeInstalledGoalControl(config, args, context, 'goal_update');
}

async function invokeInstalledGoalControl(
  config: Record<string, unknown>, args: Record<string, unknown>, context: GoalContext, action: 'goal_status' | 'goal_pause' | 'goal_stop' | 'goal_resume' | 'goal_update'
) {
  const workId = String(args.work_id || '').trim();
  const admitted = context.requestTaskContext;
  if (!workId || workId !== context.taskId || workId !== admitted?.taskId || !admitted.session) {
    throw refusal('AUTHORIZATION_DENIED');
  }
  const workspace = String(admitted.session.workspace || '').trim();
  if (workspace && !context.authorizedWorkspaces?.includes(workspace)) throw refusal('AUTHORIZATION_DENIED');
  const operationName = action === 'goal_update' ? OP.GOAL_UPDATE : action === 'goal_resume' ? OP.GOAL_RESUME : action === 'goal_stop' ? OP.GOAL_STOP : action === 'goal_pause' ? OP.GOAL_PAUSE : OP.GOAL_STATUS;
  assertAuthorizedToolCall({principal:context.principal, operationName, workspace});
  const mutation: GoalMutation | undefined = action === 'goal_status' ? undefined
    : (await import('./installedGoalMutation.js')).installedGoalMutation(config, workId, workspace, action, args.conversationUrl,
      action === 'goal_update' ? {args,context} : undefined);
  try {
    return await invokeInstalledAction(config, {
      method:'tools/call', tool:'relai_work', arguments:{action,workspace,work_id:workId,mode:args.mode,
        conversationId:mutation?.conversationId,...(action === 'goal_update'
          ? {objective:args.objective,strategy:args.strategy,brief:args.brief,successCriteria:args.successCriteria} : {})}
    }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined, undefined, undefined, undefined, undefined, undefined, undefined, undefined, undefined, mutation);
  } catch (error) {
    if (mutation?.atRisk) throw Object.assign(new Error(
      'Goal ' + (action === 'goal_update' ? 'Update' : action === 'goal_resume' ? 'Resume' : action === 'goal_stop' ? 'Stop' : 'Pause')
        + ' outcome could not be confirmed. Check goal_status for this work_id. Do not repeat the request.'
    ), {code:action === 'goal_update' ? 'GOAL_UPDATE_OUTCOME_UNKNOWN' : action === 'goal_resume' ? 'GOAL_RESUME_OUTCOME_UNKNOWN' : action === 'goal_stop' ? 'GOAL_STOP_OUTCOME_UNKNOWN' : 'GOAL_PAUSE_OUTCOME_UNKNOWN',retryable:false});
    switch ((error as {code?: string})?.code) {
      case 'GOAL_REVISION_EXHAUSTED': throw new Error('Goal revision exceeds the supported range.');
      case 'GOAL_NOT_FOUND': throw new Error('Goal Mode record not found for this authorized task.');
      case 'GOAL_MODE_MISMATCH': throw new Error('The requested command mode does not match this work session.');
      case 'GOAL_RESUME_TERMINAL': throw new Error('Cannot resume a finished, cancelled or unavailable work session.');
      case 'GOAL_RESUME_ORIGINAL': throw new Error((await import('../chatgptGoalMode.js')).ORIGINAL_CHAT_REQUIRED);
      case 'GOAL_RESUME_LINKED': throw new Error('Stop this goal before changing its linked conversation.');
      case 'GOAL_RESUME_UNSETTLED': throw new Error('Reconcile the unresolved continuation in its original conversation before rebinding.');
      case 'GOAL_UPDATE_MODE': throw new Error('Select goal or loop to activate monitoring for this task.');
      case 'GOAL_UPDATE_TERMINAL': throw new Error('Cannot activate Goal Mode on a finished or cancelled task.');
      case 'GOAL_UPDATE_OBJECTIVE': throw new Error('Goal objective must be 1-500 characters.');
      case 'GOAL_UPDATE_CRITERIA': throw new Error('Success criteria must contain at most 12 nonempty strings of at most 500 characters.');
      case 'GOAL_UPDATE_BRIEF': throw new Error('Loop brief must be at most 2000 characters.');
      case 'INVALID_GOAL_PAIRING': throw new Error('Invalid chat pairing marker.');
      default: throw error;
    }
  } finally {
    mutation?.settled();
  }
}

type ObservationTurn = Readonly<{
  exchange(value: Record<string, unknown>, signal: AbortSignal, requestId: string): Promise<unknown>;
  finish(body: Record<string, unknown>): Promise<Record<string, unknown>>;
  drain(): Promise<void>;
  checkInteraction?(): void;
  verifyDisplay?(): void;
  verifyLaunch?(): void;
  admitLaunch?(): void;
  checkBrowserHandoff?(): void;
  checkOpenTab?(): void;
  checkBrowserResume?(): void;
  checkBrowserStop?(): void;
  checkBrowserDownload?(): void;
  checkBrowserUpload?(): void;
  checkBrowserInteract?(): void;
  deferStartDispatch?(publish: () => void): void;
}>;

// This is also used inside Edit. The caller already holds the only execution
// turn. Never acquire a second Work lease or use a wire-supplied principal.
export function invokeInstalledChecks(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'checks'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  const caller = context.signal;
  const coordinator = new AbortController();
  const abort = () => coordinator.abort(caller?.reason);
  const detach = () => caller?.removeEventListener('abort', abort);
  if (caller?.aborted) abort();
  else caller?.addEventListener('abort', abort, {once:true});
  const turn: ObservationTurn = {
    ...host,
    async exchange(value, channel, requestId) {
      channel.throwIfAborted();
      caller?.throwIfAborted();
      // During the admitted plan, cancellation goes to the actual process
      // group. Keep the coordinator alive to report drained partial results.
      if (value.phase === 'plan') detach();
      const response = await host.exchange(value, caller ? AbortSignal.any([caller, channel]) : channel, requestId);
      channel.throwIfAborted();
      if (value.phase === 'plan' && !caller?.aborted) caller?.addEventListener('abort', abort, {once:true});
      return response;
    },
    async finish(body) {
      if (caller?.aborted && (body.ok !== false || body.shouldRecord || body.finalize
        || (isTimeoutAbort(caller) ? !body.timedOut : !body.cancelled))) throw refusal('NATIVE_CHECKS_UNAVAILABLE');
      return host.finish(body);
    }
  };
  return invokeInstalledAction(config, {method:'tools/call',tool:'relai_validate',arguments:args},
    {...context,signal:coordinator.signal}, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined, undefined, undefined, undefined, undefined, turn).finally(detach);
}

// The existing authenticated Work turn owns the only configured endpoint.
// The child can request an observation by ordinal, never a new URL.
export function invokeInstalledHttpProbe(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'http'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.VALIDATE_HTTP,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_validate',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,host);
}

// Compose is already authorized by callTool and deliberately holds no outer
// workspace queue. Child slots must enter through that same dispatcher.
export function invokeInstalledCompose(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || typeof args.workspace !== 'string'
    || (args.workspace && !context.authorizedWorkspaces?.includes(args.workspace))
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.COMPOSE,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_compose',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

// Keep the original authenticated Computer queue entry, Work writer and session state.
export function invokeInstalledComputerStatus(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || (args.action !== 'status' && !((args.action === 'batch' || args.action === 'displays' || args.action === 'stop' || args.action === 'approve_app' || args.action === 'revoke_app') && args.enabled === true))
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.COMPUTER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_computer',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

// Reuse the ordinary Desktop queue and canonical Ready/Go. Like the legacy
// bridge, a desktop launch is not cancellable after dispatch to the OS. Do not kill or
// report rollback after handing Go to the bounded one-shot effect.
export function invokeInstalledDesktopAssociation(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  const action = args.action;
  if (action !== 'open_uri' && action !== 'launch_application') throw refusal('AUTHORIZATION_DENIED');
  return invokeInstalledDesktopLaunch(action, config, args, context, host);
}

export function invokeInstalledDesktopPath(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  const action = args.action;
  if (action !== 'reveal_path' && action !== 'open_path') throw refusal('AUTHORIZATION_DENIED');
  return invokeInstalledDesktopLaunch(action, config, args, context, host);
}

async function invokeInstalledDesktopLaunch(
  action: 'open_uri' | 'reveal_path' | 'open_path' | 'launch_application',
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER !== 'linux-x64-deb-rust' || args.action !== action
    || installedActionTransport(context.principal) !== 'authenticated-http' || !host.verifyLaunch
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.DESKTOP,workspace:args.workspace});
  const caller = context.signal;
  const coordinator = new AbortController();
  const abort = () => coordinator.abort(caller?.reason);
  const detach = () => caller?.removeEventListener('abort', abort);
  if (caller?.aborted) abort();
  else caller?.addEventListener('abort', abort, {once:true});
  let sent = false;
  try {
    const turn: ObservationTurn = {...host, admitLaunch() {
      caller?.throwIfAborted();
      detach();
      sent = true;
    }};
    return await invokeInstalledAction(config,{method:'tools/call',tool:'relai_desktop',arguments:args},
      {...context, signal:coordinator.signal},process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
      undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,turn);
  } catch (error) {
    // A lost owner acknowledgement cannot establish absence of an OS launch.
    if (sent && action === 'launch_application') {
      if (object(error) && error.code === 'NATIVE_DESKTOP_APPLICATION_FAILED') {
        throw Object.assign(new Error("Application '" + String(args.application) + "' could not be launched."),
          {code:error.code,retryable:false});
      }
      throw refusal('NATIVE_DESKTOP_APPLICATION_OUTCOME_UNKNOWN');
    }
    if (sent) throw refusal(action === 'reveal_path'
      ? 'NATIVE_DESKTOP_REVEAL_OUTCOME_UNKNOWN' : action === 'open_path'
        ? 'NATIVE_DESKTOP_OPEN_PATH_OUTCOME_UNKNOWN' : 'NATIVE_DESKTOP_OPEN_URI_OUTCOME_UNKNOWN');
    throw error;
  } finally { detach(); }
}

// Keep the original authenticated UI queue entry, Work writer and session state.
export function invokeInstalledUi(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || (args.action !== 'network' && args.action !== 'console' && args.action !== 'stop' && args.action !== 'viewport' && args.action !== 'snapshot' && args.action !== 'screenshot' && args.action !== 'interact' && args.action !== 'navigate' && args.action !== 'reload' && args.action !== 'start')
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.UI,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_ui',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

// Keep the original authenticated Browser queue entry, Work writer and session state.
export function invokeInstalledBrowserStatus(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  return invokeInstalledBrowserObservation(config,args,context,host,'status');
}

export function invokeInstalledBrowserTabs(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  return invokeInstalledBrowserObservation(config,args,context,host,'tabs');
}

export function invokeInstalledBrowserNavigate(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  return invokeInstalledBrowserObservation(config,args,context,host,'navigate');
}

function invokeInstalledBrowserObservation(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn,
  action: 'status' | 'tabs' | 'navigate' | 'open_tab' | 'resume' | 'start' | 'interact'
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== action
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.BROWSER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_browser',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledBrowserDownload(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'download' || typeof args.path !== 'string'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.BROWSER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_browser',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledBrowserUpload(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'upload'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.BROWSER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_browser',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledBrowserCloseTab(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'close_tab'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.BROWSER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_browser',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledBrowserStop(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'stop'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.BROWSER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_browser',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledBrowserHandoff(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'handoff'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.BROWSER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_browser',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledBrowserStart(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  return invokeInstalledBrowserObservation(config,args,context,host,'start');
}

export function invokeInstalledBrowserScreenshot(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'screenshot' || typeof args.fullPage !== 'boolean'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.BROWSER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_browser',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledBrowserSnapshot(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'snapshot'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.BROWSER,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_browser',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledBrowserOpenTab(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  return invokeInstalledBrowserObservation(config,args,context,host,'open_tab');
}

export function invokeInstalledBrowserResume(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  return invokeInstalledBrowserObservation(config,args,context,host,'resume');
}

export function invokeInstalledBrowserInteract(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  return invokeInstalledBrowserObservation(config,args,context,host,'interact');
}

// Inspect remains behind the existing optional Work admission,
// first-bind, inline settlement, cancellation and read-only queue.
// Semantic Search is admitted by the ordinary Work queue, like Related.
// Its observation bridge is not authorized to run text Search or Inspect.
export function invokeInstalledSemanticSearch(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (!searchOwners.includes(INSTALLED_SEARCH_OWNER) || INSTALLED_READ_OWNER === 'unselected'
    || args.action !== 'semantic' || typeof args.workspace !== 'string'
    || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.SEARCH_SEMANTIC,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_search',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

export function invokeInstalledInspect(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: ObservationTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || (args.action !== 'impact' && args.action !== 'diagnostics' && args.action !== 'symbol' && args.action !== 'trace' && args.action !== 'related' && args.action !== 'architecture' && args.action !== 'audit' && args.action !== 'hover' && args.action !== 'references' && args.action !== 'definition' && args.action !== 'implementation')
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  assertAuthorizedToolCall({principal:context.principal,operationName:OP.INSPECT,workspace:args.workspace});
  return invokeInstalledAction(config,{method:'tools/call',tool:'relai_inspect',arguments:args},
    context,process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined,host);
}

type DiagnosticTurn = Readonly<{
  inputs(): unknown;
  plan(value: Record<string, unknown>, signal: AbortSignal): Promise<Iterable<unknown>>;
  rows(value: Record<string, unknown>): void;
  finish(body: Record<string, unknown>): Record<string, unknown>;
  drain(): Promise<void>;
}>;

// Diagnostics is a single public, already-admitted Work command operation.
// It must not acquire a Read lease, create a second turn, or publish Exec
// receipts for individual check units.
export function invokeInstalledDiagnostics(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {taskId?: string; authorizedWorkspaces?: string[]}, host: DiagnosticTurn
) {
  if (INSTALLED_READ_OWNER === 'unselected' || args.action !== 'diagnostics'
    || typeof args.workspace !== 'string' || !context.authorizedWorkspaces?.includes(args.workspace)
    || (String(context.taskId || '').trim() || null) !== args.work_id) throw refusal('AUTHORIZATION_DENIED');
  // Before the first admitted unit (and again after a normal plan), the
  // caller can kill the interpreter directly. During the plan it must abort
  // the journalled commands, not the interpreter that reports their drain.
  const caller = context.signal;
  const coordinator = new AbortController();
  const abort = () => coordinator.abort(caller?.reason);
  const detach = () => caller?.removeEventListener('abort', abort);
  let admitted = false, terminal: 'timedOut' | 'cancelled' | undefined;
  if (caller?.aborted) abort();
  else caller?.addEventListener('abort', abort, {once:true});
  const turn: DiagnosticTurn = {
    ...host,
    async plan(value, channel) {
      if (admitted) throw refusal();
      channel.throwIfAborted();
      admitted = true;
      detach();
      const observations = await host.plan(value, caller ? AbortSignal.any([caller, channel]) : channel);
      channel.throwIfAborted();
      if (caller?.aborted) terminal = isTimeoutAbort(caller) ? 'timedOut' : 'cancelled';
      else caller?.addEventListener('abort', abort, {once:true});
      return observations;
    },
    finish(body) {
      if (terminal && (body.ok !== false || body.timedOut !== (terminal === 'timedOut')
        || body.cancelled !== (terminal === 'cancelled'))) throw refusal('NATIVE_DIAGNOSTICS_UNAVAILABLE');
      return host.finish(body);
    }
  };
  return invokeInstalledAction(config, { method:'tools/call', tool:'relai_validate', arguments:args },
    {...context, signal:coordinator.signal}, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined, undefined, turn).finally(detach);
}

type ResultSource = {
  observe(sequence: number, waitMs: number, signal: AbortSignal): Promise<unknown>;
  finish(plan: Record<string, unknown>): Promise<Record<string, unknown>>;
};

// This is reached only from the authorized, compact Work observation turn.
// No second mutation, admission reservation or background producer is created.
export async function invokeInstalledWorkResult(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {connector?: boolean; authorizedWorkspaces?: string[]; taskId?: unknown; resultWaitSignal?: AbortSignal}
) {
  if (!searchOwners.includes(INSTALLED_WORK_RESULT_OWNER)) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = String(args.workspace || '').trim();
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_RESULT, workspace});
  if ((workspace && !context.authorizedWorkspaces?.includes(workspace))
    || String(args.work_id || '').trim() !== String(context.taskId || '').trim()) throw refusal('AUTHORIZATION_DENIED');
  const {operationId, work_id, independent, waitMs, maxResponseBytes} = args;
  return invokeInstalledAction(config, {
    method:'tools/call',tool:'relai_work',
    arguments:{action:'result',workspace,operationId,work_id,independent,waitMs,maxResponseBytes}
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1', undefined, undefined, undefined,
  installedResultSource(config,args,context));
}

// The existing host has already checked ownership and reactivated a same-conversation
// inactive Work, if applicable. This observation must never restart that writer.
export async function invokeInstalledWorkStatus(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {connector?: boolean; authorizedWorkspaces?: string[]; taskId?: unknown; backgroundStatusMode?: boolean; requestTaskContext?: unknown}
) {
  if (!searchOwners.includes(INSTALLED_WORK_STATUS_OWNER)) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = String(args.workspace || '').trim();
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_STATUS, workspace});
  if ((workspace && !context.authorizedWorkspaces?.includes(workspace))
    || String(args.work_id || '').trim() !== String(context.taskId || '').trim()) throw refusal('AUTHORIZATION_DENIED');
  const {operationId, work_id, independent, operationLimit, operationCursor, includeResult, maxResponseBytes, maxBytes, detail} = args;
  return invokeInstalledAction(config, {
    method:'tools/call',tool:'relai_work',
    arguments:{action:'status',workspace,operationId,work_id,independent,operationLimit,operationCursor,includeResult,maxResponseBytes,maxBytes,detail}
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1', undefined, undefined, undefined,
  installedStatusSource(config,args,context));
}

type PlanTurn = {
  finish(body: Record<string, unknown>): Promise<Record<string, unknown>>;
  unavailable?(error: Error): void;
};

type BeginTurn = PlanTurn & {
  deferDispatch(publish: () => void): void;
};

type FinishTurn = PlanTurn & {
  readonly finishAtRisk: boolean;
  exchange(intent: Record<string, unknown>, fingerprint: string, checkOpen: () => void): Promise<unknown>;
};

// The outer Work mutation already owns the task, tracker and terminal CAS.
// No queue re-entry or borrowed application path crosses this private channel.
export async function invokeInstalledWorkFinish(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {authorizedWorkspaces?: string[]; taskId?: string;
    requestTaskContext?: {planWriter?: unknown; session?: {workspace?: string}}}
) {
  if (!searchOwners.includes(INSTALLED_WORK_FINISH_OWNER)) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = String(context.requestTaskContext?.session?.workspace || '').trim();
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_FINISH, workspace});
  if (!context.taskId || String(args.work_id || '').trim() !== context.taskId
    || (workspace && !context.authorizedWorkspaces?.includes(workspace))) throw refusal('AUTHORIZATION_DENIED');
  const {installedFinishTurn} = await import('./installedFinishSource.js');
  const turn = installedFinishTurn(config,args,context);
  try {
    // A fixed Goal finalized by Plan is not an independent public Finish.
    return await invokeInstalledAction(config, {
      method:'tools/call',tool:'relai_work',arguments:turn.input
    }, context, !context.requestTaskContext?.planWriter && process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined, undefined, undefined, undefined, undefined, undefined, undefined, turn);
  } catch (error) {
    if (turn.finishAtRisk) throw Object.assign(new Error(
      'Work completion could not be confirmed. Inspect relai_work status for this work_id. Do not repeat the request.'
    ), {code:'WORK_FINISH_OUTCOME_UNKNOWN',retryable:false});
    if (turn.terminalStatus === 'failed' || turn.terminalStatus === 'cancelled') throw Object.assign(new Error(
      "Cannot complete a work session whose terminal status is '" + turn.terminalStatus
      + "'. Start a new work session for additional work."
    ), {code:'INVALID_TASK_STATE',retryable:false});
    throw error;
  }
}

type StopTurn = PlanTurn & {
  readonly stopAtRisk: boolean;
  readonly localControl: boolean;
  exchange(intent: Record<string, unknown>, fingerprint: string): unknown;
};

// Only the existing task-control turn can stop a live operation. The host
// holds these process-local cancellation handles; there is no second writer.
export async function invokeInstalledWorkStop(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {connector?: boolean; authorizedWorkspaces?: string[]; taskId?: string;
    requestTaskContext?: {session?: {workspace?: string}}}
) {
  if (!searchOwners.includes(INSTALLED_WORK_STOP_OWNER)) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = String(context.requestTaskContext?.session?.workspace || '').trim();
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_STOP, workspace});
  if (!context.taskId || String(args.work_id || '').trim() !== context.taskId
    || (workspace && !context.authorizedWorkspaces?.includes(workspace))) throw refusal('AUTHORIZATION_DENIED');
  const {installedStopTurn} = await import('./installedStopSource.js');
  const turn = installedStopTurn(config,args,context);
  try {
    return await invokeInstalledAction(config, {
      method:'tools/call',tool:'relai_work',arguments:turn.input
    }, context, !turn.localControl && process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined, undefined, undefined, undefined, undefined, undefined, undefined, turn);
  } catch (error) {
    if (turn.stopAtRisk) throw Object.assign(new Error(
      'A stop may have been requested. Check relai_work status for this work_id. Do not repeat the request.'
    ), {code:'WORK_STOP_OUTCOME_UNKNOWN',retryable:false});
    throw error;
  }
}

// Public cancellation is an operation on an existing Work, never a second
// durable writer. The Work signal it aborts is distinct from the bounded
// caller control signal that must still carry its original receipt.
export async function invokeInstalledWorkCancel(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {connector?: boolean; authorizedWorkspaces?: string[]; taskId?: string;
    cancelControlSignal?: AbortSignal; requestTaskContext?: {session?: {workspace?: string}}}
) {
  if (!searchOwners.includes(INSTALLED_WORK_CANCEL_OWNER)) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = String(context.requestTaskContext?.session?.workspace || '').trim();
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_CANCEL, workspace});
  if (!context.taskId || String(args.work_id || '').trim() !== context.taskId
    || (workspace && !context.authorizedWorkspaces?.includes(workspace))) throw refusal('AUTHORIZATION_DENIED');
  const {installedCancelTurn} = await import('./installedCancelSource.js');
  const turn = installedCancelTurn(config,args,context);
  const control: Context = {...context};
  if (context.cancelControlSignal) control.signal = context.cancelControlSignal;
  else if (Object.hasOwn(context,'cancelControlSignal')) delete control.signal;
  try {
    return await invokeInstalledAction(config, {
      method:'tools/call',tool:'relai_work',arguments:turn.input
    }, control,
    !turn.localControl && process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
    undefined, undefined, undefined, undefined, undefined, undefined, undefined, turn);
  } catch (error) {
    if (turn.stopAtRisk) throw Object.assign(new Error(
      'Cancellation may have taken effect. Check relai_work status for this work_id. Do not repeat the request.'
    ), {code:'WORK_CANCEL_OUTCOME_UNKNOWN',retryable:false});
    throw error;
  } finally {
    await turn.drain();
  }
}

// Begin must fail before tracker creation if the selected executable is
// unavailable. A private grant is not a successful public dispatch: defer
// forwarding its evidence until the existing Work writer seals the outcome.
export async function invokeInstalledWorkBegin(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {conversationId?: unknown; authorizedWorkspaces?: string[]},
  id: string, epoch: string
) {
  if (!hasInstalledWorkBegin()) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = String(args.workspace || '').trim();
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_BEGIN, workspace});
  if (workspace && !context.authorizedWorkspaces?.includes(workspace)) throw refusal('AUTHORIZATION_DENIED');
  const { installedBeginTurn } = await import('./installedBeginSource.js');
  const turn = installedBeginTurn(config,args,context,id,epoch);
  const reply = await invokeInstalledAction(config, {
    method:'tools/call',tool:'relai_work',arguments:turn.input
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
  undefined, undefined, undefined, undefined, undefined, undefined, undefined, turn);
  if (reply.ok !== true) throw refusal();
  return turn.grant();
}

// Work Plan enters the existing authenticated task-write queue. Native code
// issues a single immutable replacement; only the parent has write authority.
export async function invokeInstalledWorkPlan(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {authorizedWorkspaces?: string[]; taskId?: unknown; requestTaskContext?: {planWriter?: {unavailable?(error: Error): void}}}
) {
  if (!searchOwners.includes(INSTALLED_WORK_PLAN_OWNER)) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = String(args.workspace || '').trim();
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_PLAN, workspace});
  if (!context.taskId || String(args.work_id || '').trim() !== context.taskId
    || (workspace && !context.authorizedWorkspaces?.includes(workspace))) throw refusal('AUTHORIZATION_DENIED');
  const { installedPlanTurn } = await import('./installedPlanSource.js');
  const writer = await installedPlanTurn(config,args,context);
  if (writer.input.workspace && !context.authorizedWorkspaces?.includes(writer.input.workspace)) {
    throw refusal('AUTHORIZATION_DENIED');
  }
  return invokeInstalledAction(config, {
    method:'tools/call',tool:'relai_work',arguments:writer.input
  }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1',
  undefined, undefined, undefined, undefined, undefined, undefined, undefined, writer);
}

function invalidHistory(message: string): Error {
  return Object.assign(new Error(message), { code:'INVALID_HISTORY_REQUEST', retryable:true });
}

// Only this action's existing handler calls the installed owner. The public
// router already validated the schema, classified work.history, established
// the queue principal and applied its ordinary observation policy.
export async function invokeInstalledWorkHistory(
  config: Record<string, unknown>, args: Record<string, unknown>,
  context: Context & {authorizedWorkspaces?: string[]}
) {
  if (!hasInstalledWorkHistory()) throw refusal('NATIVE_ACTION_OWNER_UNAVAILABLE');
  const workspace = typeof args.workspace === 'string' ? args.workspace.trim() : '';
  if (!workspace) throw invalidHistory('Workspace is required for history.');
  assertAuthorizedToolCall({principal:context.principal, operationName:OP.WORK_HISTORY, workspace});
  if (!context.authorizedWorkspaces?.includes(workspace)) throw refusal('AUTHORIZATION_DENIED');
  if (args.taskId && args.kind !== 'activity') {
    throw invalidHistory('taskId applies to kind activity. Omit taskId to list task summaries.');
  }
  const {kind,taskId,limit,cursor,maxResponseBytes} = args;
  try {
    return await invokeInstalledAction(config, {
      method:'tools/call', tool:'relai_work', arguments:{action:'history',workspace,kind,taskId,limit,cursor,maxResponseBytes}
    }, context, process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1');
  } catch (error) {
    if ((error as {code?: string})?.code === 'INVALID_HISTORY_REQUEST') {
      throw invalidHistory('Invalid history cursor for this principal, workspace, kind, or taskId. Start a new history page without cursor.');
    }
    throw error;
  }
}

function decodeHistoryPage(value: unknown, alias: unknown) {
  if (!object(value) || value.ok !== true || value.workspace !== alias
    || (value.kind !== 'tasks' && value.kind !== 'activity') || typeof value.hasMore !== 'boolean'
    || typeof value.cursor !== 'string') throw refusal();
  const tasks = value.kind === 'tasks';
  const items = tasks ? value.tasks : value.entries;
  if (!Array.isArray(items) || items.length > 100) throw refusal();
  // A Rust UTF-8 String cannot represent a lone JS surrogate. Only restore
  // bounded display fields that the canonical projector encoded explicitly.
  const fields = tasks ? ['work_id','title','status','updatedAt','startedAt','endedAt']
    : ['eventId','operationId','work_id','timestamp','tool','status','summary','errorCode'];
  for (const item of items) {
    if (!object(item) || item.workspace !== alias || typeof item.cursor !== 'string'
      || Object.keys(item).length !== fields.length + 2) throw refusal();
    for (const key of fields) {
      const field = item[key];
      if (typeof field === 'string') continue;
      if (!object(field) || Object.keys(field).length !== 1 || !Array.isArray(field.utf16)
        || field.utf16.length > (key === 'summary' ? 600 : key === 'title' ? 400 : 200)
        || !field.utf16.every(u => Number.isInteger(u) && u >= 0 && u <= 65535)) throw refusal();
      item[key] = String.fromCharCode(...field.utf16);
    }
  }
  return value;
}

// Unlike first startup, a live history observation must never equate a
// missing database/epoch with an initialized revision of zero.
function existingHistoryRevision(config: Record<string, unknown>): string {
  const value = withStateDatabase(config, db => {
    if (stateMetaValue(db,'task_history_clear_revision_v1',null) === null) throw refusal('TASK_HISTORY_UNAVAILABLE');
    return taskHistoryClearRevision(db);
  }, {readonly:true, transaction:true, missingValue:null});
  if (value === null) throw refusal('TASK_HISTORY_UNAVAILABLE');
  return value;
}

function admittedObservation(alias: unknown, history?: {config: Record<string, unknown>; budget: unknown}, processFailure?: string,
  goal?: {config: Record<string, unknown>; workId: unknown; mutation: GoalMutation | undefined}, result?: ResultSource | PlanTurn, review?: ReviewTurn, validation?: ObservationTurn) {
  return {
    async schedule(scope: ReadyScope, observe: (signal: AbortSignal) => Promise<Record<string, unknown>>, signal: AbortSignal) {
      if (review) {
        if (scope.workspaceAlias !== review.alias || scope.workId !== review.workId
          || scope.workPhase !== (review.workId ? 'active' : 'independent')) throw refusal();
      } else if (processFailure || goal || result ? scope.workPhase !== 'host' : (scope.workspaceAlias !== alias || scope.workPhase !== 'independent'
        || scope.workId !== null || scope.clearRevision !== null)) throw refusal();
      signal.throwIfAborted();
      // Existing migration is a host writer capability, invoked only in
      // this authenticated turn after Rust has admitted scope and cursor.
      if (history) ensureCurrentHistory(history.config);
      // Flush only this Work's already-pending audit before Go; Rust
      // independently checks the owner, Work, Goal/link and clear generation.
      const revision = goal ? await withTaskHistoryPersistenceBarrier(goal.config, goal.workId,
        () => existingHistoryRevision(goal.config), {signal}) : history && existingHistoryRevision(history.config);
      signal.throwIfAborted();
      if (goal?.mutation) goal.mutation.admit(revision);
      const body = await observe(signal);
      signal.throwIfAborted();
      if (goal) {
        if (body.ok !== true || body.historyRevision !== revision || !object(body.goal)
          || body.goal.ok !== true || body.goal.work_id !== goal.workId || existingHistoryRevision(goal.config) !== revision
          || (goal.mutation && !goal.mutation.confirmed(body.goal.revision))) {
          throw refusal('TASK_HISTORY_UNAVAILABLE');
        }
        return body.goal;
      }
      if (validation) return validation.finish(body);
      if (result) return result.finish(body);
      if (!history) return body;
      if (body.ok !== true || typeof revision !== 'string' || body.historyRevision !== revision) {
        throw refusal('TASK_HISTORY_UNAVAILABLE');
      }
      const page = decodeHistoryPage(body.page, alias);
      const reply = boundResponsePayload(page, responseByteLimit(history.budget) - 1024);
      if (existingHistoryRevision(history.config) !== revision) throw refusal('TASK_HISTORY_UNAVAILABLE');
      return reply;
    },
    markRunning() { /* The outer authenticated operation is already running. */ },
    markFailure(error: unknown) { return error; },
    finishRefusal() { throw refusal(result ? 'FALLBACK_RECOVERY_UNAVAILABLE' : processFailure ?? (history || goal ? 'TASK_HISTORY_UNAVAILABLE' : 'SNAPSHOT_UNAVAILABLE')); }
  };
}

async function invokeInstalledAction(
  config: Record<string, unknown>, request: InstalledRequest, context: Context, traceDispatch: boolean,
  workContext?: ObservationTurn, rosterSource?: ((childClosed: Promise<void>) => ManagedProcessObservation | Promise<ManagedProcessObservation>)
    & {deferStart?: (publish: () => void) => void},
  diagnostics?: DiagnosticTurn, resultSource?: ResultSource, review?: CheckpointTurn | DiffTurn | ReviewReplyTurn | TidyTurn | GitMutationTurn, checks?: ObservationTurn,
  httpProbe?: ObservationTurn, writer?: PlanTurn | StopTurn | FinishTurn | BeginTurn, readiness?: ObservationTurn, mutation?: GoalMutation, automationStatus?: ObservationTurn, compose?: ObservationTurn
): Promise<Record<string, unknown>> {
  const validation = request.method === 'tools/call' && request.tool === 'relai_validate';
  if (Boolean(diagnostics) !== (validation && request.arguments.action === 'diagnostics')
    || Boolean(checks) !== (validation && request.arguments.action === 'checks')
    || Boolean(httpProbe) !== (validation && request.arguments.action === 'http')
    || (validation && !checks && !diagnostics && !httpProbe)) throw refusal();
  if (Boolean(compose) !== isCompose(request)) throw refusal();
  const uiConsole = isUiConsole(request);
  const uiNetwork = isUiNetwork(request);
  const uiStop = isUiStop(request), uiViewport = isUiViewport(request), uiSnapshot = isUiSnapshot(request), uiReload = isUiReload(request);
  const uiScreenshot = isUiScreenshot(request), uiInteract = isUiInteract(request), uiNavigate = isUiNavigate(request), uiStart = isUiStart(request);
  if (Boolean(automationStatus?.deferStartDispatch) !== uiStart
    || Boolean(automationStatus?.checkInteraction) !== uiInteract) throw refusal();
  const browserOpenTab = isBrowserOpenTab(request);
  if (Boolean(automationStatus?.checkOpenTab) !== browserOpenTab) throw refusal();
  const browserStop = isBrowserStop(request);
  if (Boolean(automationStatus?.checkBrowserStop) !== browserStop) throw refusal();
  const browserCloseTab = isBrowserCloseTab(request);
  const browserSnapshot = isBrowserSnapshot(request);
  const browserStart = isBrowserStart(request);
  const browserUpload = isBrowserUpload(request);
  if (Boolean(automationStatus?.checkBrowserUpload) !== browserUpload) throw refusal();
  const browserScreenshot = isBrowserScreenshot(request);
  const browserInteract = isBrowserInteract(request);
  if (Boolean(automationStatus?.checkBrowserInteract) !== browserInteract) throw refusal();
  const browserTabs = isBrowserTabs(request);
  const browserNavigate = isBrowserNavigate(request);
  const browserResume = isBrowserResume(request);
  if (Boolean(automationStatus?.checkBrowserResume) !== browserResume) throw refusal();
  const browserDownload = isBrowserDownload(request);
  if (Boolean(automationStatus?.checkBrowserDownload) !== browserDownload) throw refusal();
  const browserStatus = isBrowserStatus(request) || browserTabs;
  const browserHandoff = isBrowserHandoff(request);
  if (Boolean(automationStatus?.checkBrowserHandoff) !== browserHandoff) throw refusal();
  const computerBatch = isComputerBatch(request);
  const computerDisplays = isComputerDisplays(request);
  const desktopLaunch = isDesktopLaunch(request);
  if (Boolean(automationStatus?.verifyLaunch) !== desktopLaunch
    || Boolean(automationStatus?.admitLaunch) !== desktopLaunch
    || (request.method === 'tools/call' && (request.tool === 'relai_desktop') !== desktopLaunch)) throw refusal();
  if (Boolean(automationStatus?.verifyDisplay) !== computerDisplays) throw refusal();
  const computerStop = isComputerStop(request);
  const computerApp = isComputerApp(request);
  const statusFailure = uiNetwork ? 'NATIVE_UI_NETWORK_UNAVAILABLE' : uiConsole ? 'NATIVE_UI_CONSOLE_UNAVAILABLE' : uiStart ? 'NATIVE_UI_START_UNAVAILABLE' : uiInteract ? 'NATIVE_UI_INTERACT_UNAVAILABLE' : uiNavigate ? 'NATIVE_UI_NAVIGATE_UNAVAILABLE' : uiScreenshot ? 'NATIVE_UI_SCREENSHOT_UNAVAILABLE' : uiReload ? 'NATIVE_UI_RELOAD_UNAVAILABLE' : uiSnapshot ? 'NATIVE_UI_SNAPSHOT_UNAVAILABLE' : uiViewport ? 'NATIVE_UI_VIEWPORT_UNAVAILABLE' : uiStop ? 'NATIVE_UI_STOP_UNAVAILABLE' : browserTabs ? 'NATIVE_BROWSER_TABS_UNAVAILABLE' : browserStatus ? 'NATIVE_BROWSER_STATUS_UNAVAILABLE'
    : browserStart ? 'NATIVE_BROWSER_START_UNAVAILABLE'
    : browserResume ? 'NATIVE_BROWSER_RESUME_UNAVAILABLE'
    : browserUpload ? 'NATIVE_BROWSER_UPLOAD_UNAVAILABLE'
    : browserStop ? 'NATIVE_BROWSER_STOP_UNAVAILABLE'
    : browserDownload ? 'NATIVE_BROWSER_DOWNLOAD_UNAVAILABLE'
    : browserHandoff ? 'NATIVE_BROWSER_HANDOFF_UNAVAILABLE'
    : browserSnapshot ? 'NATIVE_BROWSER_SNAPSHOT_UNAVAILABLE'
    : browserScreenshot ? 'NATIVE_BROWSER_SCREENSHOT_UNAVAILABLE'
    : browserOpenTab ? 'NATIVE_BROWSER_OPEN_TAB_UNAVAILABLE'
    : browserCloseTab ? 'NATIVE_BROWSER_CLOSE_TAB_UNAVAILABLE'
    : browserNavigate ? 'NATIVE_BROWSER_NAVIGATE_UNAVAILABLE'
    : browserInteract ? 'NATIVE_BROWSER_INTERACT_UNAVAILABLE'
    : computerBatch ? 'NATIVE_COMPUTER_BATCH_UNAVAILABLE'
    : isDesktopReveal(request) ? 'NATIVE_DESKTOP_REVEAL_UNAVAILABLE'
    : isDesktopOpenPath(request) ? 'NATIVE_DESKTOP_OPEN_PATH_UNAVAILABLE'
    : isDesktopApplication(request) ? 'NATIVE_DESKTOP_APPLICATION_UNAVAILABLE'
    : desktopLaunch ? 'NATIVE_DESKTOP_OPEN_URI_UNAVAILABLE'
    : computerDisplays ? 'NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE'
      : computerStop ? 'NATIVE_COMPUTER_STOP_UNAVAILABLE'
      : computerApp ? 'NATIVE_COMPUTER_APP_UNAVAILABLE' : 'NATIVE_COMPUTER_STATUS_UNAVAILABLE';
  if (Boolean(automationStatus) !== (isComputerStatus(request) || computerBatch || computerDisplays || computerStop || computerApp || desktopLaunch || browserStart || browserDownload || browserUpload || browserStatus || browserOpenTab || browserCloseTab || browserStop || browserNavigate || browserHandoff || browserResume || browserSnapshot || browserScreenshot || browserInteract || uiNetwork || uiConsole || uiStop || uiViewport || uiSnapshot || uiScreenshot || uiReload || uiInteract || uiNavigate || uiStart)
    || (request.method === 'tools/call' && (request.tool === 'relai_computer' || request.tool === 'relai_browser' || request.tool === 'relai_ui')
      && !automationStatus)) throw refusal();
  if (Boolean(readiness) !== isIndexedObservation(request)
    || (request.method === 'tools/call' && request.tool === 'relai_inspect' && !readiness)) throw refusal();
  if (Boolean(resultSource) !== (isResult(request) || isWorkStatus(request))) throw refusal();
  const stop = writer && 'stopAtRisk' in writer ? writer : undefined;
  const completion = writer && 'finishAtRisk' in writer ? writer : undefined;
  const begin = writer && 'deferDispatch' in writer ? writer : undefined;
  if (Boolean(begin) !== isWorkBegin(request)) throw refusal();
  const plan = !stop && !completion && !begin ? writer : undefined;
  if (Boolean(completion) !== isWorkFinish(request) || Boolean(stop) !== (isWorkStop(request) || isWorkCancel(request)) || Boolean(plan) !== isWorkPlan(request)) throw refusal();
  if (Boolean(mutation) !== (isGoalPause(request) || isGoalStop(request) || isGoalResume(request) || isGoalUpdate(request))) throw refusal();
  if (Boolean(workContext) !== isWorkContext(request)) throw refusal();
  const snapshotScan = request.method === 'tools/call' && (request.tool === 'relai_snapshot'
    || (workContext && request.arguments.workspace && request.arguments.bootstrap !== 'none'));
  const checkpoint = review && 'checkpointAtRisk' in review ? review : undefined;
  const diff = review && 'finished' in review ? review : undefined;
  const reviewReply = diff && 'finish' in diff ? diff as ReviewReplyTurn : undefined;
  const commit = review && 'gitMutationScope' in review ? review : undefined;
  const push = isPush(request);
  if ((commit?.gitMutationScope === 'commit') !== isCommit(request)
    || (commit?.gitMutationScope === 'push') !== push) throw refusal();
  const tidy = review && 'planAtRisk' in review ? review : undefined;
  if (Boolean(checkpoint) !== isCheckpoint(request) || Boolean(diff) !== (isDiff(request) || isDraftPr(request) || isRestore(request) || isEdit(request))
    || Boolean(reviewReply) !== (isDraftPr(request) || isRestore(request) || isEdit(request))
    || (reviewReply && reviewReply.scope !== (isEdit(request) ? 'edit' : isRestore(request) ? 'restore' : 'draft_pr'))
    || Boolean(tidy) !== (isTidyPlan(request) || isTidyRun(request))
    || Boolean(tidy?.runId) !== isTidyRun(request)) throw refusal();
  if (Boolean(rosterSource) !== (request.method === 'tools/call' && request.tool === 'relai_process')) throw refusal();
  const processRead = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'read';
  const processWrite = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'write';
  const processStart = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'start';
  const processStop = request.method === 'tools/call' && request.tool === 'relai_process' && request.arguments.action === 'stop';
  if (Boolean(rosterSource?.deferStart) !== processStart) throw refusal();
  const processFailure = processStart ? 'PROCESS_START_UNAVAILABLE' : processStop ? 'PROCESS_STOP_UNAVAILABLE' : processWrite ? 'PROCESS_WRITE_UNAVAILABLE' : processRead ? 'PROCESS_READ_UNAVAILABLE' : 'PROCESS_LIST_UNAVAILABLE';
  const started = Date.now();
  const frame = installedActionEnvelope(context.principal, request, traceDispatch,
    stop?.localControl && isWorkCancel(request) ? 'cancel' : stop?.localControl);
  if (!frame) throw refusal('AUTHORIZATION_DENIED');
  const { requestId, principalFingerprint, role } = frame;
  if (process.platform !== 'linux' || process.arch !== 'x64' || (desktopLaunch && role !== 'authenticated-http')) throw refusal();
  const binary = await openInstalledActionOwner(config).catch(() => {
    const error = refusal();
    // Only a failed descriptor open precedes every child, action and writer.
    // A lost acknowledgement, timeout or later refusal cannot issue this proof.
    writer?.unavailable?.(error);
    throw error;
  });
  try {
    context.signal?.throwIfAborted();
    const limit = push ? 240_000 : compose ? 130_000 : desktopLaunch ? 8_000 : 60_000;
    const timeout = context.deadlineAtMs && context.deadlineAtMs > 0
      ? Math.min(limit, context.deadlineAtMs - Date.now()) : limit;
    if (timeout <= 0) throw refusal('TIMEOUT');
    let deadlineAtMs = Date.now() + timeout;
    const lifecycle = request.method !== 'tools/call' ? null
      : review ? admittedObservation(review.alias, undefined, undefined, undefined, undefined, review)
      : compose ? admittedObservation(request.arguments.workspace, undefined, 'NATIVE_COMPOSE_UNAVAILABLE', undefined, undefined, undefined, compose)
      : automationStatus ? admittedObservation(request.arguments.workspace, undefined, statusFailure, undefined, undefined, undefined, automationStatus)
      : readiness ? admittedObservation(request.arguments.workspace, undefined, 'NATIVE_INSPECT_READINESS_UNAVAILABLE', undefined, undefined, undefined, readiness)
      : httpProbe ? admittedObservation(request.arguments.workspace, undefined, 'NATIVE_HTTP_PROBE_UNAVAILABLE', undefined, undefined, undefined, httpProbe)
      : checks ? admittedObservation(request.arguments.workspace, undefined, 'NATIVE_CHECKS_UNAVAILABLE', undefined, undefined, undefined, checks)
      : writer ? admittedObservation(request.arguments.workspace, undefined, undefined, undefined, writer)
      : resultSource ? admittedObservation(request.arguments.workspace, undefined, undefined, undefined, resultSource)
      : isHistory(request) ? admittedObservation(request.arguments.workspace, {config,budget:request.arguments.maxResponseBytes})
      : isGoalStatus(request) || mutation ? admittedObservation(request.arguments.workspace, undefined, undefined, {config,workId:request.arguments.work_id,mutation})
      : workContext ? admittedObservation(request.arguments.workspace, undefined, 'NATIVE_WORK_CONTEXT_UNAVAILABLE')
      : rosterSource || diagnostics
        ? admittedObservation(request.arguments.workspace, undefined, diagnostics ? 'NATIVE_DIAGNOSTICS_UNAVAILABLE' : rosterSource ? processFailure : undefined)
        : createInstalledActionLifecycle({
      config, name:request.tool,
      executionName:request.tool === 'relai_changes' ? OP.CHANGES_REPLAY : request.tool === 'relai_read' ? OP.READ
        : request.tool === 'relai_snapshot' ? OP.SNAPSHOT : isTextSearch(request) ? OP.SEARCH_TEXT : request.tool,
      context, started, deadlineAtMs
    });
    const search = isTextSearch(request);
    let searchScope: ReadyScope | null = null;
    const witnessed: { receipt: NativeReadDispatch | null; childPid?: number } = { receipt:null };
    const completed = await new Promise<Record<string, unknown>>((resolve, reject) => {
      // Execute the descriptor verified at startup and hashed for this
      // invocation. There is no PATH lookup, shell, or fallback child.
      const child = spawn(`/proc/${process.pid}/fd/${binary.fd}`, ['--installed-mcp-action', role], {
        env: profileEnvironment(computerDisplays, isDesktopOpenUri(request) || isDesktopOpenPath(request) || isDesktopApplication(request), isDesktopReveal(request)), shell: false, stdio: ['pipe', 'pipe', 'ignore'],
        signal: context.signal, timeout:diagnostics || checks || httpProbe || readiness || commit || uiStart || uiInteract || browserDownload || browserUpload || browserInteract || computerBatch ? 0 : timeout, killSignal: 'SIGKILL'
      });
      let closed = false;
      const childClosed = new Promise<void>(done => {
        child.once('close', () => {
          closed = true;
          done();
        });
      });
      let size = 0;
      let chunks: Buffer[] = [];
      let final: Record<string, unknown> | null = null;
      let writingWork = false;
      let writingHints = false;
      let checkpointDrain: Promise<void> | undefined;
      let diffDrain: Promise<void> | undefined;
      let diffSequence = 0;
      let commitDrain: Promise<void> | undefined;
      let commitSequence = 0;
      let reviewAcknowledged = false;
      let tidyDrain: Promise<void> | undefined;
      let tidySequence = 0;
      let writingProcess = false;
      let processWriteDrain: Promise<void> | undefined;
      let processStopDrain: Promise<void> | undefined;
      let hintSequence = 0;
      let resultSequence = 0;
      let finishSequence = 0;
      let finishDrain: Promise<void> | undefined;
      let goalSequence = 0;
      let ownerOperationPending = false;
      let seenIntent = false;
      let seenReady = false;
      let snapshotProgress: string | undefined;
      let roster: ManagedProcessObservation | undefined;
      let rosterExpires = 0;
      let runAdmitted = false;
      let running = false;
      let resolveEffect: ((value: Record<string, unknown>) => void) | undefined;
      let rejectEffect: ((error: Error) => void) | undefined;
      const channelEnd = new AbortController();
      const signal = context.signal ? AbortSignal.any([context.signal, channelEnd.signal]) : channelEnd.signal;
      const stopChild = (error: Error) => {
        if (channelEnd.signal.aborted) return false;
        channelEnd.abort(error);
        child.kill('SIGKILL');
        return true;
      };
      const fail = (error: Error) => {
        if (!stopChild(error)) return;
        if (ownerOperationPending) {
          // Preflight, settlement, the queue and the live effect share one
          // terminal chain. In particular, Ready alone does not mean the
          // effect promise exists yet. Let that chain unwind before reply.
          rejectEffect?.(error);
          return;
        }
        reject(lifecycle ? lifecycle.markFailure(error) : error);
      };
      const rejectOwnerOperation = async (error: unknown) => {
        const failure = error instanceof Error ? error : refusal();
        stopChild(failure);
        await childClosed;
        reject(lifecycle ? lifecycle.markFailure(failure) : failure);
      };
      // The normal 60s protocol watchdog must not replace a validation
      // unit's own deadline (up to 24h), nor allow an idle owner to hang.
      // Suspend only while the journalled plan runs. The host's abort signal
      // and actual per-command timeout remain active throughout that interval.
      let diagnosticWatch: ReturnType<typeof setTimeout> | undefined;
      const watchDiagnostics = (ms: number) => {
        clearTimeout(diagnosticWatch);
        diagnosticWatch = setTimeout(() => fail(refusal('TIMEOUT')), ms);
        diagnosticWatch.unref();
      };
      if (diagnostics || checks || httpProbe || readiness || commit || uiStart || uiInteract || browserStart || browserDownload || browserUpload || browserInteract || computerBatch) {
        watchDiagnostics(timeout);
        child.once('close', () => clearTimeout(diagnosticWatch));
      }
      const checkOpen = () => {
        signal.throwIfAborted();
        if (closed) throw refusal();
        if (Date.now() >= deadlineAtMs) throw refusal('TIMEOUT');
      };
      const holdProcessLogs = () => {
        // Only the log-reading observation holds the two writer queues. Stop
        // cannot take that hold until its lifecycle persistence has drained.
        const hold = setTimeout(() => fail(refusal(processFailure)), Math.min(3000,Math.max(1,deadlineAtMs - Date.now())));
        hold.unref();
        void childClosed.then(() => clearTimeout(hold));
      };
      const sendRoster = (captured: ManagedProcessObservation, finalObservation: boolean) => {
        if (captured.principal !== principalFingerprint) throw refusal('AUTHORIZATION_DENIED');
        const observedMs = Date.now();
        rosterExpires = Math.min(deadlineAtMs, observedMs + 3000);
        // Existing one-MiB frames are retained per record. The full
        // observation, not a host-capped page, can span many frames.
        function* stream() {
          const count = captured.rows.length;
          yield JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,principal:captured.principal,
            workId:captured.workId,workWorkspace:captured.workWorkspace,count,revision:captured.revision,observedMs,expiresMs:rosterExpires}) + '\n';
          for (const row of captured.rows) yield JSON.stringify(row) + '\n';
          yield JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,count,principal:captured.principal,
            revision:captured.revision,observedMs}) + '\n';
        }
        writingProcess = false;
        Readable.from(stream()).on('error', () => fail(refusal(processFailure))).pipe(child.stdin,{end:finalObservation});
      };
      const recoverScopedWork = async (workId: string) => {
        checkOpen();
        await retryStateDatabaseBusy(async () => {
          checkOpen();
          const db = openStateDatabase(config);
          if (!db) throw refusal('TASK_HISTORY_UNAVAILABLE');
          try {
            await recoverAbandonedWorkReadLease(db, workId);
            checkOpen();
            // Refuse a retained/live/unknown claim before the ordinary
            // lifecycle accepts an in-memory change. Its actual pending
            // reservation still performs the same guard atomically.
            db.exec('BEGIN IMMEDIATE');
            try {
              assertWorkMutationAllowed(db, workId);
              db.exec('COMMIT');
            } catch (error) {
              if (db.isTransaction) db.exec('ROLLBACK');
              throw error;
            }
          } finally { db.close(); }
        }, {signal, deadlineAtMs});
        checkOpen();
      };
      function finishFrame() {
        const sizeOfFrame = size;
        const value: unknown = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(chunks, size)));
        size = 0;
        chunks = [];
        if (!object(value) || value.version !== INSTALLED_ACTION_VERSION || value.requestId !== requestId) throw refusal();
        if (value.ok === false && Object.hasOwn(value, 'workScopeIntent')) {
          if (review || writingWork || seenIntent || seenReady || sizeOfFrame > WORK_INTENT_LIMIT || Object.keys(value).length !== 4) {
            throw refusal('NATIVE_WORK_SETTLEMENT_UNAVAILABLE');
          }
          const intent = workIntent(request, principalFingerprint, value.workScopeIntent);
          seenIntent = writingWork = ownerOperationPending = true;
          void (async () => {
            // First-bind/inline settlement is a Work mutation, so recover
            // only this already-authorized Work before invoking its writer.
            await recoverScopedWork(intent.workId);
            const ack = await commitInstalledReadWorkScope(config, intent, { signal, deadlineAtMs });
            checkOpen();
            writingWork = ownerOperationPending = false;
            child.stdin.write(JSON.stringify({ version: INSTALLED_ACTION_VERSION, requestId, workScopeAck: ack }) + '\n');
          })().catch(() => rejectOwnerOperation(refusal('NATIVE_WORK_SETTLEMENT_UNAVAILABLE')));
          return;
        }
        if (writingWork) throw refusal();
        if (Object.hasOwn(value, 'ready')) {
          if (!lifecycle || seenReady || Object.keys(value).length !== 3 || sizeOfFrame > WORK_INTENT_LIMIT) {
            throw refusal();
          }
          const scope = readyScope(request, value.ready);
          if (search) {
            if (scope.workPhase === 'terminal') throw refusal('TASK_NOT_ACTIVE');
            searchScope = scope;
          }
          seenReady = ownerOperationPending = true;
          void (async () => {
            checkOpen();
            const workId = isWorkLeasedAction(request) ? scope.workId : null;
            if (workId) await recoverScopedWork(workId);
            checkOpen();
            // Capture the actual pinned child only after its matched Ready,
            // before scheduling can write Work and before any Go is sent.
            if (workId && child.pid === undefined) throw refusal('TASK_HISTORY_HANDOFF_UNAVAILABLE');
            const custody = workId ? await captureWorkReadProcessCustody(child.pid!, requestId) : null;
            checkOpen();
            return lifecycle.schedule(scope, async (effectSignal?: AbortSignal) => {
              effectSignal?.throwIfAborted();
              let lease: DatabaseSync | null = null;
              let snapshot: ReturnType<typeof snapshotTurn> | undefined;
              let complete = false;
              let searchDeadline: ReturnType<typeof setTimeout> | undefined;
              let displayDeadline: ReturnType<typeof setTimeout> | undefined;
              const result = new Promise<Record<string, unknown>>((done, stop) => {
                resolveEffect = done;
                rejectEffect = stop;
              });
              // The child can fail while acquisition waits. Observe rejection now
              // and await the same original result after the Go write.
              void result.catch(() => {});
              const abort = () => fail(refusal('NATIVE_ACTION_CANCELLED'));
              effectSignal?.addEventListener('abort', abort, {once:true});
              try {
                if (scope.workId && isWorkLeasedAction(request)) {
                  const workId = scope.workId;
                  const claimOptions = {signal:effectSignal ?? signal,deadlineAtMs};
                  lease = await retryStateDatabaseBusy(() => withTaskHistoryPersistenceBarrier(
                    config, workId, () => {
                      checkOpen();
                      effectSignal?.throwIfAborted();
                      const db = openStateDatabase(config);
                      if (!db) throw refusal('TASK_HISTORY_UNAVAILABLE');
                      try {
                        if (!acquireWorkReadLease(db, workId, requestId, custody)) {
                          throw refusal('TASK_HISTORY_READ_IN_PROGRESS');
                        }
                        return db;
                      } catch (error) {
                        db.close();
                        throw error;
                      }
                    }, claimOptions
                  ), claimOptions);
                }
                checkOpen();
                effectSignal?.throwIfAborted();
                if (snapshotScan && request.method === 'tools/call') {
                  snapshot = snapshotTurn(JSON.stringify([role, principalFingerprint,
                    workContext ? ['context',request.arguments.epoch] : null, scope.workspaceAlias,
                    scope.workId, scope.clearRevision]));
                }
                automationStatus?.checkInteraction?.();
                automationStatus?.checkBrowserHandoff?.();
                automationStatus?.checkOpenTab?.();
                automationStatus?.checkBrowserResume?.();
                automationStatus?.checkBrowserStop?.();
                automationStatus?.checkBrowserDownload?.();
                automationStatus?.checkBrowserUpload?.();
                automationStatus?.checkBrowserInteract?.();
                automationStatus?.verifyDisplay?.();
                automationStatus?.verifyLaunch?.();
                automationStatus?.admitLaunch?.();
                if (computerDisplays) {
                  // Xlib runs in this exact child, so cancellation/deadline
                  // uses the ordinary kill/reap path without a subprocess.
                  displayDeadline = setTimeout(() => fail(refusal('NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE')),
                    Math.min(30_000, Math.max(1, deadlineAtMs - Date.now())));
                  displayDeadline.unref();
                }
                runAdmitted = true;
                const permit = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,runAdmitted:true,
                  ...(snapshot?.progress && {snapshotProgress:snapshot.progress})}) + '\n';
                if (search) {
                  // Inside a single regex the child cannot cooperatively check
                  // the clock. Bound that effect from Go, never reset on hints,
                  // and use the same kill, reap and Work release as cancellation.
                  if (request.method === 'tools/call' && request.arguments.fixed !== true) {
                    searchDeadline = setTimeout(() => fail(refusal('TIMEOUT')),
                      Math.min(25_000, Math.max(1, deadlineAtMs - Date.now())));
                    searchDeadline.unref();
                  }
                  child.stdin.write(permit);
                } else if (stop || completion || workContext || rosterSource || diagnostics || resultSource || review || checks || httpProbe || readiness || mutation || automationStatus || compose) child.stdin.write(permit);
                else child.stdin.end(permit);
                const body = workContext ? await workContext.finish(await result) : await result;
                complete = body.ok === true && !effectSignal?.aborted;
                return body;
              } catch (error) {
                stopChild(error instanceof Error ? error : refusal());
                throw error;
              } finally {
                if (searchDeadline) clearTimeout(searchDeadline);
                if (displayDeadline) clearTimeout(displayDeadline);
                effectSignal?.removeEventListener('abort', abort);
                // The lease covers the actual process lifetime, including
                // abort/kill and any final native postcondition. Do not retain
                // a SQLite transaction through a subprocess effect.
                await childClosed;
                if (finishDrain) await finishDrain;
                if (processWriteDrain) await processWriteDrain;
                if (processStopDrain) await processStopDrain;
                if (checkpointDrain) await checkpointDrain;
                if (diffDrain) await diffDrain;
                if (commitDrain) await commitDrain;
                if (tidyDrain) await tidyDrain;
                if (diagnostics) await diagnostics.drain();
                if (checks) await checks.drain();
                if (httpProbe) await httpProbe.drain();
                if (compose) await compose.drain();
                if (automationStatus) await automationStatus.drain();
                if (readiness) await readiness.drain();
                if (workContext) await workContext.drain();
                snapshot?.finish(complete, snapshotProgress);
                if (lease && scope.workId) {
                  const db = lease;
                  const workId = scope.workId;
                  try {
                    // A canceled/expired request still has to release its own
                    // lease before generic Work activity/audit can write.
                    const released = await retryStateDatabaseBusy(() => releaseWorkReadLease(db, workId, requestId));
                    if (!released) throw refusal('TASK_HISTORY_HANDOFF_UNAVAILABLE');
                  } finally {
                    db.close();
                  }
                }
              }
            }, signal);
          })().then(resolve, rejectOwnerOperation);
          return;
        }
        if (Object.hasOwn(value, 'running')) {
          if (!lifecycle || !runAdmitted || running || Object.keys(value).length !== 3 || value.running !== true) throw refusal();
          running = true;
          lifecycle.markRunning();
          if (diagnostics) {
            checkOpen();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION, requestId,
              diagnostics:diagnostics.inputs()}) + '\n';
            if (Buffer.byteLength(message) > 8 * 1024 * 1024) throw refusal('NATIVE_DIAGNOSTICS_UNAVAILABLE');
            child.stdin.write(message);
          }
          if (rosterSource) {
            checkOpen();
            if (processRead) holdProcessLogs();
            writingProcess = true;
            void (async () => {
              const captured = await rosterSource(childClosed);
              checkOpen();
              if (Boolean(captured.write) !== processWrite || Boolean(captured.stop) !== processStop) throw refusal(processFailure);
              roster = captured;
              sendRoster(captured,!processWrite && !processStop);
            })().catch(error => fail(error instanceof Error ? error : refusal(processFailure)));
          }
          return;
        }
        if (Object.hasOwn(value, 'finishRequest')) {
          if (!completion || !running || witnessed.receipt || sizeOfFrame > 4096 || Object.keys(value).length !== 4
            || !object(value.finishRequest) || finishSequence >= 2 || value.sequence !== finishSequence + 1) throw refusal();
          checkOpen();
          const sequence = ++finishSequence;
          writingHints = true;
          finishDrain = completion.exchange(value.finishRequest,principalFingerprint,checkOpen).then(finishFacts => {
            checkOpen();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,sequence,finishFacts}) + '\n';
            if (Buffer.byteLength(message) > 4096) throw refusal('NATIVE_WORK_FINISH_UNAVAILABLE');
            writingHints = false;
            child.stdin.write(message);
          }).catch(error => fail(error instanceof Error ? error : refusal('NATIVE_WORK_FINISH_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'stopRequest')) {
          if (!stop || !running || witnessed.receipt || sizeOfFrame > 4096 || Object.keys(value).length !== 3
            || !object(value.stopRequest)) throw refusal();
          checkOpen();
          const acknowledge = (stopReceipt: unknown) => {
            checkOpen();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,stopReceipt}) + '\n';
            if (Buffer.byteLength(message) > 1024 * 1024) throw refusal('NATIVE_WORK_STOP_UNAVAILABLE');
            writingHints = false;
            child.stdin.end(message);
          };
          const pending = stop.exchange(value.stopRequest, principalFingerprint);
          if (isWorkCancel(request)) {
            writingHints = true;
            void Promise.resolve(pending).then(acknowledge).catch(error =>
              fail(error instanceof Error ? error : refusal('NATIVE_WORK_CANCEL_UNAVAILABLE')));
          } else acknowledge(pending);
          return;
        }
        if (Object.hasOwn(value, 'goalMutation')) {
          // The existing fixed envelope plus at most six JSON bytes per
          // UTF-16 unit: objective, brief, and twelve legacy stored criteria.
          // Neither other mutations nor the 1 KiB acknowledgement expand.
          const limit = isGoalUpdate(request) ? 1024 + 6 * (500 + 2000 + 12 * 500) : 1024;
          if (!mutation || !running || witnessed.receipt || sizeOfFrame > limit || Object.keys(value).length !== 4
            || !object(value.goalMutation) || goalSequence >= 2 || value.sequence !== goalSequence + 1) throw refusal();
          checkOpen();
          const sequence = ++goalSequence;
          const intent = value.goalMutation;
          // An unrelated history flush may own the SQLite writer after Go.
          // Wait on this same frame only before the updater enters; each
          // attempt rechecks the original epoch, owner, revision and fence.
          // Never replay a write or a lost acknowledgement.
          writingHints = true;
          void retryStateDatabaseBusy(() => {
            checkOpen();
            return mutation.exchange(sequence, intent, principalFingerprint, checkOpen);
          }, {signal,deadlineAtMs,shouldRetry:() => !mutation.atRisk}).then(goalMutation => {
            checkOpen();
            writingHints = false;
            child.stdin.write(JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,sequence,goalMutation}) + '\n');
          }).catch(() => fail(refusal()));
          return;
        }
        if (Object.hasOwn(value,'composeRequest')) {
          if (!compose || !running || witnessed.receipt || sizeOfFrame > 64 * 1024
            || Object.keys(value).length !== 3 || !object(value.composeRequest)) throw refusal();
          writingHints = true;
          void compose.exchange(value.composeRequest,signal,requestId).then(event => {
            checkOpen();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,compose:event}) + '\n';
            if (Buffer.byteLength(message) > 1024 * 1024) throw refusal('NATIVE_COMPOSE_UNAVAILABLE');
            writingHints = false;
            child.stdin.write(message);
          }).catch(() => fail(refusal('NATIVE_COMPOSE_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value,'uiNetworkRequest') || Object.hasOwn(value,'uiConsoleRequest') || Object.hasOwn(value,'uiStartRequest') || Object.hasOwn(value,'uiInteractRequest') || Object.hasOwn(value,'uiNavigateRequest') || Object.hasOwn(value,'uiScreenshotRequest') || Object.hasOwn(value,'uiReloadRequest') || Object.hasOwn(value,'uiSnapshotRequest') || Object.hasOwn(value,'uiViewportRequest') || Object.hasOwn(value,'uiStopRequest') || Object.hasOwn(value,'browserStopRequest') || Object.hasOwn(value,'browserStartRequest') || Object.hasOwn(value,'browserDownloadRequest') || Object.hasOwn(value,'browserUploadRequest') || Object.hasOwn(value,'browserStatusRequest') || Object.hasOwn(value,'browserNavigateRequest') || Object.hasOwn(value,'browserHandoffRequest') || Object.hasOwn(value,'browserResumeRequest') || Object.hasOwn(value,'browserOpenTabRequest') || Object.hasOwn(value,'browserSnapshotRequest') || Object.hasOwn(value,'browserScreenshotRequest') || Object.hasOwn(value,'browserInteractRequest') || Object.hasOwn(value,'browserCloseTabRequest') || Object.hasOwn(value,'computerStatusRequest')
          || Object.hasOwn(value,'computerBatchRequest') || Object.hasOwn(value,'computerStopRequest') || Object.hasOwn(value,'computerAppRequest')) {
          const observationRequest = uiNetwork ? value.uiNetworkRequest : uiConsole ? value.uiConsoleRequest : uiStart ? value.uiStartRequest : uiInteract ? value.uiInteractRequest : uiNavigate ? value.uiNavigateRequest : uiScreenshot ? value.uiScreenshotRequest : uiReload ? value.uiReloadRequest : uiSnapshot ? value.uiSnapshotRequest : uiViewport ? value.uiViewportRequest : uiStop ? value.uiStopRequest : browserStart ? value.browserStartRequest : browserDownload ? value.browserDownloadRequest : browserUpload ? value.browserUploadRequest : browserStatus ? value.browserStatusRequest
            : browserNavigate ? value.browserNavigateRequest : browserHandoff ? value.browserHandoffRequest : browserResume ? value.browserResumeRequest
            : browserOpenTab ? value.browserOpenTabRequest : browserSnapshot ? value.browserSnapshotRequest : browserScreenshot ? value.browserScreenshotRequest : browserInteract ? value.browserInteractRequest : browserStop ? value.browserStopRequest : browserCloseTab ? value.browserCloseTabRequest : computerBatch ? value.computerBatchRequest
              : computerStop ? value.computerStopRequest : computerApp ? value.computerAppRequest : value.computerStatusRequest;
          if (!automationStatus || !running || witnessed.receipt || sizeOfFrame > 1024
            || Object.keys(value).length !== 3 || !object(observationRequest)) throw refusal();
          if (uiStart || uiInteract || browserStart || browserDownload || browserUpload || browserInteract || computerBatch) {
            // Do not charge the protocol watchdog to an admitted launch or
            // interaction or the live browser stream. A second publication
            // approval still checks the original caller deadline and signal.
            if (!browserDownload || observationRequest.ordinal !== 1) checkOpen();
            else { signal.throwIfAborted(); if (closed) throw refusal(statusFailure); }
            const callerDeadline = context.deadlineAtMs;
            if (callerDeadline && callerDeadline > 0 && callerDeadline <= Date.now()) throw refusal('TIMEOUT');
            if (callerDeadline && callerDeadline > 0) watchDiagnostics(Math.max(1,callerDeadline - Date.now()));
            else clearTimeout(diagnosticWatch);
          }
          writingHints = true;
          void automationStatus.exchange(observationRequest,signal,requestId).then(observation => {
            if (uiStart || uiInteract || browserStart || browserDownload || browserUpload || browserInteract || computerBatch) {
              signal.throwIfAborted();
              if (closed) throw refusal(statusFailure);
              const callerDeadline = context.deadlineAtMs;
              const remaining = callerDeadline && callerDeadline > 0 ? callerDeadline - Date.now() : 60_000;
              if (remaining <= 0) throw refusal('TIMEOUT');
              if (computerBatch) deadlineAtMs = Date.now() + Math.min(60_000,remaining);
              watchDiagnostics(Math.min(60_000,remaining));
            } else checkOpen();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,
              [uiNetwork ? 'uiNetwork' : uiConsole ? 'uiConsole' : uiStart ? 'uiStart' : uiInteract ? 'uiInteract' : uiNavigate ? 'uiNavigate' : uiScreenshot ? 'uiScreenshot' : uiReload ? 'uiReload' : uiSnapshot ? 'uiSnapshot' : uiViewport ? 'uiViewport' : uiStop ? 'uiStop' : browserStart ? 'browserStart' : browserDownload ? 'browserDownload' : browserUpload ? 'browserUpload' : browserStatus ? 'browserStatus' : browserStop ? 'browserStop' : browserCloseTab ? 'browserCloseTab' : browserNavigate ? 'browserNavigate' : browserHandoff ? 'browserHandoff' : browserResume ? 'browserResume' : browserOpenTab ? 'browserOpenTab' : browserSnapshot ? 'browserSnapshot' : browserScreenshot ? 'browserScreenshot' : browserInteract ? 'browserInteract' : computerStop ? 'computerStop' : computerApp ? 'computerApp' : computerBatch ? 'computerBatch' : 'computerStatus']:observation}) + '\n';
            if (Buffer.byteLength(message) > (uiNetwork || uiConsole || browserSnapshot || browserScreenshot || browserStatus || browserStart || browserDownload || browserStop || browserNavigate || uiStop || uiViewport || uiSnapshot || uiScreenshot || uiReload || uiInteract || uiNavigate || uiStart || computerBatch ? 4096 : browserUpload || browserInteract || browserOpenTab || browserCloseTab || browserHandoff || browserResume || computerStop || computerApp ? 1024 : 1024 * 1024)) throw refusal(statusFailure);
            writingHints = false;
            child.stdin.write(message);
          }).catch(() => fail(refusal(statusFailure)));
          return;
        }
        if (Object.hasOwn(value, 'contextRequest')) {
          if (!workContext || !running || witnessed.receipt || sizeOfFrame > 4096
            || Object.keys(value).length !== 3 || !object(value.contextRequest)) throw refusal();
          writingHints = true;
          void workContext.exchange(value.contextRequest, signal, requestId).then(contextFacts => {
            checkOpen();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,contextFacts}) + '\n';
            if (Buffer.byteLength(message) > 64 * 1024) throw refusal('NATIVE_WORK_CONTEXT_UNAVAILABLE');
            writingHints = false;
            child.stdin.end(message);
          }).catch(() => fail(refusal('NATIVE_WORK_CONTEXT_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value,'processStop')) {
          const plan = value.processStop;
          const controller = roster?.stop;
          if (!processStop || !running || !controller || !roster || processStopDrain || witnessed.receipt
            || sizeOfFrame > 1024 || Object.keys(value).length !== 3 || !object(plan)
            || Date.now() >= rosterExpires || !roster.current()) throw refusal(processFailure);
          checkOpen();
          const processStopRevision = roster.revision;
          writingProcess = true;
          processStopDrain = controller.deliver(plan,signal,holdProcessLogs).then(after => {
            checkOpen();
            child.stdin.write(JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,processStopRevision}) + '\n');
            sendRoster(after,true);
          }).catch(error => fail(error instanceof Error ? error : refusal(processFailure)));
          return;
        }
        if (Object.hasOwn(value,'processWrite')) {
          const plan = value.processWrite;
          const writer = roster?.write;
          if (!processWrite || !running || !writer || !roster || processWriteDrain || witnessed.receipt
            || sizeOfFrame > 1024 || Object.keys(value).length !== 3 || !object(plan)
            || Date.now() >= rosterExpires || !roster.current()) throw refusal(processFailure);
          checkOpen();
          writingProcess = true;
          // Never issue a second command. Even if the child disappears while
          // the write is pending, keep this turn until the live waiter drains.
          processWriteDrain = writer.deliver(plan,signal).then(processWriteStatus => {
            checkOpen();
            writingProcess = false;
            child.stdin.end(JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,processWriteStatus}) + '\n');
          }).catch(error => fail(error instanceof Error ? error : refusal(processFailure)));
          return;
        }
        if (Object.hasOwn(value, 'readinessRequest')) {
          if (!readiness || !running || witnessed.receipt || sizeOfFrame > 1024
            || Object.keys(value).length !== 3 || !object(value.readinessRequest)) throw refusal();
          // Only the initial query can wait for the existing worker budgets.
          // No later selection frame may extend or repeat that observation.
          if (value.readinessRequest.ordinal === 0) clearTimeout(diagnosticWatch);
          writingHints = true;
          void readiness.exchange(value.readinessRequest,signal,requestId).then(observation => {
            signal.throwIfAborted();
            if (closed) throw refusal();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,readiness:observation}) + '\n';
            if (Buffer.byteLength(message) > 24 * 1024) throw refusal('NATIVE_INSPECT_READINESS_UNAVAILABLE');
            writingHints = false;
            watchDiagnostics(60_000);
            child.stdin.write(message);
          }).catch(() => fail(refusal('NATIVE_INSPECT_READINESS_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'httpProbeRequest')) {
          if (!httpProbe || !running || witnessed.receipt || sizeOfFrame > 1024
            || Object.keys(value).length !== 3 || !object(value.httpProbeRequest)) throw refusal();
          // The original single probe timer and the caller signal stay active
          // across all redirects and reads. The 60s child watchdog covers idle
          // time on the pipe only, not an authorized long response.
          clearTimeout(diagnosticWatch);
          writingHints = true;
          void httpProbe.exchange(value.httpProbeRequest,signal,requestId).then(observation => {
            signal.throwIfAborted();
            if (closed) throw refusal();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,httpProbe:observation}) + '\n';
            if (Buffer.byteLength(message) > 24 * 1024) throw refusal('NATIVE_HTTP_PROBE_UNAVAILABLE');
            writingHints = false;
            watchDiagnostics(60_000);
            child.stdin.write(message);
          }).catch(() => fail(refusal('NATIVE_HTTP_PROBE_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'checksRequest')) {
          if (!checks || !running || witnessed.receipt || sizeOfFrame > 1024 * 1024
            || Object.keys(value).length !== 3 || !object(value.checksRequest)) throw refusal();
          if (value.checksRequest.phase === 'plan') clearTimeout(diagnosticWatch);
          writingHints = true;
          void checks.exchange(value.checksRequest, signal, requestId).then(observation => {
            signal.throwIfAborted();
            if (closed) throw refusal();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,checks:observation}) + '\n';
            if (Buffer.byteLength(message) > 8 * 1024 * 1024) throw refusal('NATIVE_CHECKS_UNAVAILABLE');
            writingHints = false;
            watchDiagnostics(60_000);
            child.stdin.write(message);
          }).catch(error => fail(error instanceof Error ? error : refusal('NATIVE_CHECKS_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'diagnosticPlan')) {
          if (!diagnostics || !running || witnessed.receipt || sizeOfFrame > 64 * 1024
            || Object.keys(value).length !== 3 || !object(value.diagnosticPlan)) throw refusal();
          clearTimeout(diagnosticWatch);
          writingHints = true;
          const host = diagnostics;
          void host.plan(value.diagnosticPlan, signal).then(observations => {
            signal.throwIfAborted();
            if (closed) throw refusal();
            writingHints = false;
            watchDiagnostics(60_000);
            function* stream() {
              for (const observation of observations) {
                const message = JSON.stringify({version:INSTALLED_ACTION_VERSION, requestId, diagnostics:observation}) + '\n';
                if (Buffer.byteLength(message) > 96 * 1024 * 1024 + 16 * 1024) throw refusal();
                yield message;
              }
            }
            Readable.from(stream()).on('error', () => fail(refusal('NATIVE_DIAGNOSTICS_UNAVAILABLE'))).pipe(child.stdin);
          }).catch(() => fail(refusal('NATIVE_DIAGNOSTICS_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'diagnosticRows')) {
          if (!diagnostics || !running || witnessed.receipt || Object.keys(value).length !== 3
            || !object(value.diagnosticRows)) throw refusal();
          diagnostics.rows(value.diagnosticRows);
          watchDiagnostics(60_000);
          return;
        }
        if (Object.hasOwn(value, 'snapshotProgress')) {
          if (!snapshotScan || !running
            || snapshotProgress !== undefined || Object.keys(value).length !== 3
            || typeof value.snapshotProgress !== 'string' || !value.snapshotProgress
            || sizeOfFrame > 1024 * 1024 || Buffer.byteLength(value.snapshotProgress) > 512 * 1024) throw refusal();
          snapshotProgress = value.snapshotProgress;
          return;
        }
        if (Object.hasOwn(value, 'commitProbe')) {
          if (!commit || !running || witnessed.receipt || commit.finishedGitMutation || Object.keys(value).length !== 4
            || sizeOfFrame > 8 * 1024 * 1024 || value.sequence !== commitSequence + 1 || commitSequence >= 10) throw refusal();
          const sequence = ++commitSequence;
          writingHints = true;
          // As for Checks: retain the public deadline and the supervised
          // command's own timeout instead of cutting a live Git hook at 60s.
          clearTimeout(diagnosticWatch);
          commitDrain = (async () => {
            signal.throwIfAborted();
            if (closed) throw refusal();
            const commitFacts = await commit.observe(value.commitProbe,signal);
            signal.throwIfAborted();
            if (closed) throw refusal();
            const bytes = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,sequence,commitFacts}) + '\n';
            if (Buffer.byteLength(bytes) > 8 * 1024 * 1024) throw refusal(push ? 'PUBLISH_PUSH_UNAVAILABLE' : 'PUBLISH_COMMIT_UNAVAILABLE');
            writingHints = false;
            watchDiagnostics(60_000);
            if (commit.finishedGitMutation) child.stdin.end(bytes);
            else child.stdin.write(bytes);
          })().catch(error => fail(error instanceof Error ? error : refusal(push ? 'PUBLISH_PUSH_UNAVAILABLE' : 'PUBLISH_COMMIT_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'tidyProbe')) {
          if (!tidy || !running || witnessed.receipt || tidy.finishedTidy || Object.keys(value).length !== 4
            || sizeOfFrame > WORK_INTENT_LIMIT || value.sequence !== tidySequence + 1 || tidySequence >= (tidy.runId ? 4 : 3)) throw refusal();
          const sequence = ++tidySequence;
          writingHints = true;
          tidyDrain = (async () => {
            checkOpen();
            const tidyFacts = await tidy.observe(value.tidyProbe,signal);
            checkOpen();
            const bytes = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,sequence,tidyFacts}) + '\n';
            if (Buffer.byteLength(bytes) > 8 * 1024 * 1024) throw refusal('TIDY_PLAN_UNAVAILABLE');
            writingHints = false;
            // Run needs a separate grant *after* all-or-nothing preflight.
            if (sequence === (tidy.runId ? 3 : 2)) tidy.planAtRisk = true;
            if (tidy.finishedTidy) child.stdin.end(bytes);
            else child.stdin.write(bytes);
          })().catch(error => fail(error instanceof Error ? error : refusal('TIDY_PLAN_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'diffProbe')) {
          if (!diff || !running || witnessed.receipt || diff.finished || Object.keys(value).length !== 4
            || sizeOfFrame > 1024 * 1024 || value.sequence !== diffSequence + 1 || diffSequence >= 131_075) throw refusal();
          const sequence = ++diffSequence;
          writingHints = true;
          diffDrain = (async () => {
            checkOpen();
            const diffFacts = await diff.observe(value.diffProbe,signal);
            checkOpen();
            const bytes = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,sequence,diffFacts}) + '\n';
            if (Buffer.byteLength(bytes) > 64 * 1024 * 1024) throw refusal('REVIEW_DIFF_UNAVAILABLE');
            writingHints = false;
            if (diff.finished) child.stdin.end(bytes);
            else child.stdin.write(bytes);
          })().catch(error => fail(error instanceof Error ? error : refusal('REVIEW_DIFF_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'checkpointReview')) {
          if (!checkpoint || !running || witnessed.receipt || checkpointDrain || Object.keys(value).length !== 3
            || sizeOfFrame > WORK_INTENT_LIMIT) throw refusal();
          writingHints = true;
          checkpointDrain = (async () => {
            checkOpen();
            const checkpointReview = await checkpoint.observe(value.checkpointReview, signal);
            checkOpen();
            const bytes = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,checkpointReview}) + '\n';
            if (Buffer.byteLength(bytes) > 64 * 1024 * 1024) throw refusal('REVIEW_CHECKPOINT_UNAVAILABLE');
            writingHints = false;
            checkpoint.checkpointAtRisk = true;
            child.stdin.end(bytes);
          })().catch(error => fail(error instanceof Error ? error : refusal('REVIEW_CHECKPOINT_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'operationResult') || Object.hasOwn(value, 'operationStatus')) {
          if (!resultSource || !running || witnessed.receipt || Object.keys(value).length !== 4
            || sizeOfFrame > 512 || value.sequence !== resultSequence + 1) throw refusal();
          const status = isWorkStatus(request);
          let waitMs = 0;
          if (status) {
            if (value.operationStatus !== true || resultSequence >= 32) throw refusal();
          } else {
            if (!isResult(request) || resultSequence >= 2 || !object(value.operationResult)
              || Object.keys(value.operationResult).length !== 1
              || typeof value.operationResult.waitMs !== 'number') throw refusal();
            waitMs = value.operationResult.waitMs;
          }
          const sequence = ++resultSequence;
          writingHints = true;
          void (async () => {
            checkOpen();
            const observation = await resultSource.observe(sequence,waitMs,signal);
            checkOpen();
            const field = status ? 'operationStatus' : 'operationResult';
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION,requestId,sequence,[field]:observation}) + '\n';
            if (Buffer.byteLength(message) > 64 * 1024) throw refusal('FALLBACK_RECOVERY_UNAVAILABLE');
            writingHints = false;
            child.stdin.write(message);
          })().catch(error => fail(error instanceof Error ? error : refusal('FALLBACK_RECOVERY_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'searchHints')) {
          if (!running || !searchScope || witnessed.receipt || Object.keys(value).length !== 4
            || sizeOfFrame > 5 * 1024 * 1024 || hintSequence >= 8 || value.sequence !== hintSequence + 1) {
            throw refusal('NATIVE_SEARCH_HINTS_UNAVAILABLE');
          }
          const scope = searchScope;
          const query = searchHintQuery(value.searchHints);
          if (!scope.workId && (!query.graph || query.packages.length)) throw refusal('NATIVE_SEARCH_HINTS_UNAVAILABLE');
          const sequence = ++hintSequence;
          writingHints = true;
          void (async () => {
            checkOpen();
            const { installedSearchHints } = await import('../tools/handlers.js');
            const searchHints = await installedSearchHints(config, scope, query, signal);
            checkOpen();
            const message = JSON.stringify({version:INSTALLED_ACTION_VERSION, requestId, sequence, searchHints}) + '\n';
            if (Buffer.byteLength(message) > 64 * 1024) throw refusal('NATIVE_SEARCH_HINTS_UNAVAILABLE');
            writingHints = false;
            child.stdin.write(message);
          })().catch(() => fail(refusal('NATIVE_SEARCH_HINTS_UNAVAILABLE')));
          return;
        }
        if (Object.hasOwn(value, 'dispatchReceipt')) {
          if (!traceDispatch || witnessed.receipt || Object.keys(value).length !== 3 || sizeOfFrame > 512
            || (lifecycle && !running)) throw refusal();
          witnessed.receipt = readDispatchReceipt(value.dispatchReceipt, request, role);
          const owner = processStart ? INSTALLED_PROCESS_START_OWNER : processStop ? INSTALLED_PROCESS_STOP_OWNER : processWrite ? INSTALLED_PROCESS_WRITE_OWNER : processRead ? INSTALLED_PROCESS_READ_OWNER : rosterSource ? INSTALLED_PROCESS_LIST_OWNER : request.method === 'tools/call' && request.tool === 'relai_snapshot'
            ? INSTALLED_SNAPSHOT_OWNER : request.method === 'tools/call' && request.tool === 'relai_changes'
              ? INSTALLED_REPLAY_OWNER : (isTextSearch(request) || isSemanticSearch(request)) ? INSTALLED_SEARCH_OWNER
              : isHistory(request) ? INSTALLED_WORK_HISTORY_OWNER
              : isGoalStatus(request) ? INSTALLED_GOAL_STATUS_OWNER
              : isGoalPause(request) ? INSTALLED_GOAL_PAUSE_OWNER : isGoalStop(request) ? INSTALLED_GOAL_STOP_OWNER
              : isGoalResume(request) ? INSTALLED_GOAL_RESUME_OWNER
              : isGoalUpdate(request) ? INSTALLED_GOAL_UPDATE_OWNER
              : isWorkStatus(request) ? INSTALLED_WORK_STATUS_OWNER
              : isWorkCancel(request) ? INSTALLED_WORK_CANCEL_OWNER
              : begin ? INSTALLED_WORK_BEGIN_OWNER
              : completion ? INSTALLED_WORK_FINISH_OWNER
              : stop ? INSTALLED_WORK_STOP_OWNER : workContext ? INSTALLED_WORK_CONTEXT_OWNER : plan ? INSTALLED_WORK_PLAN_OWNER
              : resultSource ? INSTALLED_WORK_RESULT_OWNER : INSTALLED_READ_OWNER;
          if (owner === 'linux-x64-deb-rust' && process.env.REL_AI_MCP_PARENT_CONTROL === '1'
            && role === 'authenticated-http' && child.pid !== undefined) witnessed.childPid = child.pid;
          return;
        }
        if (request.method === 'tools/call' && request.tool === 'relai_snapshot'
          && value.ok === true && object(value.value) && value.value.ok === true) {
          decodeSnapshotPrefixes(value.value);
        }
        if (workContext && value.ok === true && object(value.value) && object(value.value.bootstrap)) {
          decodeSnapshotPrefixes(value.value.bootstrap);
        }
        if (commit && value.ok === true && object(value.value)) {
          if (!commit.finishedGitMutation || (traceDispatch && Boolean(witnessed.receipt) !== (value.value.ok === true))) throw refusal();
          value.value = commit.finish(value.value);
          reviewAcknowledged = true;
        } else if (tidy?.runId && value.ok === true && object(value.value) && value.value.ok === true) {
          const body = value.value, ack = tidy.journalReceipt, paths = tidy.grantedPaths;
          if (!tidy.finishedTidy || !tidy.planAtRisk || !ack || tidySequence !== 4
            || body.workspace !== tidy.alias || body.operation !== 'workspaceTidyApply'
            || body.planId !== tidy.runId || ack.planId !== tidy.runId || ack.appliedCount !== paths.length
            || body.appliedCount !== paths.length || body.changed !== Boolean(paths.length)
            || body.mutationEffect !== (paths.length ? 'applied' : 'none')
            || JSON.stringify(body.changedFiles) !== JSON.stringify(paths) || !Array.isArray(body.applied)
            || body.applied.length !== paths.length || body.applied.some((entry,i) => !object(entry)
              || entry.path !== paths[i] || entry.action !== 'tidied_untracked_file'
              || typeof entry.sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(entry.sha256)
              || !Number.isSafeInteger(entry.sizeBytes) || Object.keys(entry).length !== 4)
            || typeof body.message !== 'string' || Object.keys(body).length !== 10) throw refusal();
        } else if (tidy && value.ok === true && object(value.value) && value.value.ok === true) {
          const body = value.value, ack = tidy.journalReceipt;
          if (!tidy.finishedTidy || !tidy.planAtRisk || !ack || Object.keys(body).length !== 12
            || body.workspace !== tidy.alias || body.operation !== 'workspaceTidyPlan' || body.mode !== 'session_untracked'
            || body.planId !== ack.planId || body.candidateCount !== ack.candidateCount || body.ttlSeconds !== 900
            || typeof body.expiresAt !== 'string' || typeof body.next !== 'string'
            || !Array.isArray(body.candidates) || body.candidates.length !== body.candidateCount
            || !Array.isArray(body.skipped) || body.skipped.length !== body.skippedCount
            || body.candidates.length + body.skipped.length > 100) throw refusal();
        } else if (reviewReply && value.ok === true && object(value.value) && value.value.ok === true) {
          if (!reviewReply.finished) throw refusal();
          value.value = reviewReply.finish(value.value);
          reviewAcknowledged = true;
        } else if (diff && value.ok === true && object(value.value) && value.value.ok === true) {
          if (!diff.finished || Object.keys(value.value).length !== 2 || typeof value.value.diffJson !== 'string') throw refusal();
          const live: unknown = JSON.parse(value.value.diffJson);
          if (!object(live) || typeof live.ok !== 'boolean' || live.workspace !== diff.alias
            || live.reviewScope !== diff.scope || live.reviewedScope !== diff.scope
            || live.sensitiveValuesReturned !== false || typeof live.diff !== 'string'
            || !Array.isArray(live.reviewedFiles) || !Array.isArray(live.sensitiveReview)
            || typeof live.reviewHash !== 'string' || !/^[a-f0-9]{64}$/.test(live.reviewHash)
            || ['checkpointId','workspaceKey','principalFingerprint','root','diffFacts','diffProbe'].some(key => key in live)) throw refusal();
          value.value = live;
        } else if (checkpoint && value.ok === true && object(value.value) && value.value.ok === true) {
          if (!checkpoint.checkpointAtRisk || Object.keys(value.value).length !== 2
            || typeof value.value.checkpointJson !== 'string') throw refusal();
          const saved: unknown = JSON.parse(value.value.checkpointJson);
          if (!object(saved) || saved.ok !== true || saved.workspace !== checkpoint.alias || saved.replayed !== false
            || typeof saved.checkpointId !== 'string' || !/^review_[A-Za-z0-9_-]{32}$/.test(saved.checkpointId)
            || typeof saved.createdAt !== 'string' || typeof saved.payloadSha256 !== 'string'
            || !/^[a-f0-9]{64}$/.test(saved.payloadSha256)) throw refusal();
          value.value = saved;
        } else if (request.method === 'tools/call' && request.tool === 'relai_changes'
          && value.ok === true && object(value.value) && value.value.ok === true) {
          // Decode the canonical private wire without re-projecting, reading
          // state, checking the digest here, or reserializing saved JSON.
          if (Object.keys(value.value).length !== 2 || typeof value.value.replayJson !== 'string') throw refusal();
          const replay: unknown = JSON.parse(value.value.replayJson);
          if (!object(replay) || replay.replayed !== true
            || replay.checkpointId !== request.arguments.checkpointId
            || typeof replay.createdAt !== 'string' || typeof replay.payloadSha256 !== 'string'
            || !/^[a-f0-9]{64}$/.test(replay.payloadSha256)) throw refusal();
          value.value = replay;
        }
        final = value;
        if (!child.stdin.writableEnded) child.stdin.end();
      }
      child.once('error', () => fail(refusal()));
      child.stdin.once('error', () => fail(refusal()));
      child.stdout.on('data', (chunk: Buffer) => {
        try {
          for (let start = 0; start < chunk.length;) {
            if (final || writingWork || writingHints || writingProcess) throw refusal();
            const newline = chunk.indexOf(10, start);
            const end = newline < 0 ? chunk.length : newline;
            const part = chunk.subarray(start, end);
            size += part.length;
            if (size > JSON_LIMIT) throw refusal();
            chunks.push(part);
            if (newline < 0) return;
            finishFrame();
            start = newline + 1;
          }
        } catch { fail(refusal()); }
      });
      child.once('close', status => {
        if (status !== 0 || size !== 0 || !final || Object.keys(final).length !== 4) {
          fail(refusal()); return;
        }
        if (final.ok === false && typeof final.errorCode === 'string' && /^[A-Z0-9_]{1,80}$/.test(final.errorCode)) {
          fail(refusal(final.errorCode,request.method)); return;
        }
        if (final.ok !== true || !object(final.value)) { fail(refusal()); return; }
        if (lifecycle) {
          if (!running) {
            if (!preEffectRefusal(final.value)) { fail(refusal()); return; }
            if (!seenReady) {
              resolve(lifecycle.finishRefusal(final.value)); return;
            }
          }
          if (!resolveEffect) { fail(refusal()); return; }
          if ((isRestore(request) || isCommit(request) || push || isEdit(request)) && !reviewAcknowledged) { fail(refusal()); return; }
          if (tidy?.runId && final.value.ok !== true) {
            const body = final.value;
            if (tidy.planAtRisk || tidy.journalReceipt || tidySequence !== 2
              || body.operation !== 'workspaceTidyApply:preflight' || body.workspace !== tidy.alias
              || body.planId !== tidy.runId || body.changed !== false || !Array.isArray(body.changedFiles)
              || body.changedFiles.length || !Array.isArray(body.applied) || body.applied.length
              || !Array.isArray(body.refused) || !body.refused.length || typeof body.message !== 'string'
              || Object.keys(body).length !== 9) { fail(refusal()); return; }
          } else if (tidy && final.value.ok !== true) {
            if (preEffectRefusal(final.value) && final.value.errorCode === 'TIDY_PLAN_NOT_PUBLISHED'
              && !tidy.journalReceipt && tidySequence === 2) {
              tidy.planAtRisk = false;
              fail(refusal('TIDY_PLAN_UNAVAILABLE')); return;
            }
            if (tidy.planAtRisk || !tidy.finishedTidy || tidySequence !== 1
              || final.value.reason !== 'no_session_baseline' || final.value.workspace !== tidy.alias
              || final.value.operation !== 'workspaceTidyPlan' || final.value.mode !== 'session_untracked'
              || final.value.candidateCount !== 0 || !Array.isArray(final.value.candidates) || final.value.candidates.length
              || !Array.isArray(final.value.skipped) || final.value.skipped.length
              || typeof final.value.message !== 'string' || Object.keys(final.value).length !== 9) {
              fail(refusal()); return;
            }
          }
          if (checkpoint && final.value.ok !== true) {
            if (!preEffectRefusal(final.value) || final.value.errorCode === 'REVIEW_CHECKPOINT_OUTCOME_UNKNOWN') {
              fail(refusal()); return;
            }
            checkpoint.checkpointAtRisk = false;
            fail(Object.assign(new Error(String(final.value.error)), {code:final.value.errorCode,retryable:false}));
            return;
          }
          if ((uiNetwork || uiConsole || uiStop || uiViewport || uiSnapshot || uiScreenshot || uiReload || uiInteract || uiNavigate || uiStart || browserStart || browserDownload || browserUpload || browserCloseTab || browserStop || browserNavigate || browserHandoff || browserResume || browserOpenTab || browserSnapshot || browserScreenshot || browserInteract || computerBatch || computerDisplays || desktopLaunch || computerStop || computerApp) && traceDispatch && Boolean(witnessed.receipt) !== (final.value.ok === true)) {
            fail(refusal(statusFailure)); return;
          }
          if (rosterSource) {
            try {
              if (!roster || !roster.current() || (processStart && traceDispatch && !witnessed.receipt) || (processWrite
                ? !processWriteDrain || !roster.write?.completed(final.value) || (traceDispatch && !witnessed.receipt)
                : Date.now() >= rosterExpires || (processStop
                  && (!processStopDrain || !roster.stop?.completed(final.value)
                    || (traceDispatch && Boolean(witnessed.receipt) !== (final.value.ok === true)))))) throw refusal(processFailure);
            } catch { fail(refusal(processFailure)); return; }
          }
          if (diagnostics) {
            try { resolveEffect(diagnostics.finish(final.value)); }
            catch { fail(refusal('NATIVE_DIAGNOSTICS_UNAVAILABLE')); }
            return;
          }
          resolveEffect(final.value);
        } else {
          resolve(final.value);
        }
      });
      child.stdin.write(frame.bytes);
    });
    const reply = isEdit(request) && reviewReply?.after ? await reviewReply.after(completed) : completed;
    automationStatus?.checkInteraction?.();
    automationStatus?.checkBrowserHandoff?.();
    automationStatus?.checkOpenTab?.();
    automationStatus?.checkBrowserResume?.();
    automationStatus?.checkBrowserStop?.();
    automationStatus?.checkBrowserDownload?.();
    automationStatus?.checkBrowserUpload?.();
    automationStatus?.checkBrowserInteract?.();
    if (witnessed.receipt && (request.method === 'resources/read' || reply.ok === true)) {
      // Child stderr is still ignored. Forward only the validated fixed
      // protocol evidence after the same operation's public success, never
      // request data or hashes asserted by the child or its environment.
      const productionDispatch = { entrypoint:'installed-production-default', ...witnessed.receipt,
        handler:'rust', implementationCrate:'relai-mcp', usedLegacyFallback:false, correlation:requestId };
      // Only an observed desktop child needs a join key. The host supplies
      // it from the actual spawn, never from the wire or the child receipt.
      const evidence = { productionDispatch, childPid:witnessed.childPid };
      const publish = () => {
        try { writeSync(2, 'REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=' + JSON.stringify(evidence) + '\n'); }
        catch { /* The gate can report missing evidence; the user's result is unchanged. */ }
      };
      if (begin) begin.deferDispatch(publish);
      else if (rosterSource?.deferStart) rosterSource.deferStart(publish);
      else if (automationStatus?.deferStartDispatch) automationStatus.deferStartDispatch(publish);
      else publish();
    }
    if (request.method === 'tools/call' && (request.tool === 'relai_snapshot' || workContext || search)
      && reply.ok === true && typeof reply.workspace === 'string') {
      const { scheduleInstalledIntelligenceWarmup } = await import('../tools/handlers.js');
      scheduleInstalledIntelligenceWarmup(config, reply.workspace);
    }
    return reply;
  } finally { await binary.close(); }
}

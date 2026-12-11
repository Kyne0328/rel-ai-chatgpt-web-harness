import { readGitObservation } from './repo/gitObservation.js';
import * as fs from 'node:fs';
import * as path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';

import { resolveWorkspace } from './config.js';
import { runProcess } from './process.js';
import { parseGitStatus, gitStatusEntryPaths } from './repo/gitStatus.js';
import { readJsonFile } from './durableState.ts';
import { getStateDir } from './statePaths.js';
import { setStateMeta, stateDatabasePath, stateMetaValue, withStateDatabase } from './stateDatabase.ts';
import { OPERATION_IDS as OP } from './tools/operationIds.js';
import { fileSha256, isPathInside, realRootOf, resolveSafePath } from './safety.js';

const STORE_VERSION = 1;
// Integrity writes share durable-state.sqlite with short analytics transactions.
// Allow brief writer handoff without restoring the multi-second synchronous stall.
const INTEGRITY_SQLITE_TIMEOUT_MS = 250;
const INTEGRITY_SQLITE_RETRY_ATTEMPTS = 2;
const INTEGRITY_SQLITE_RETRY_DELAY_MS = 25;
const LEGACY_INTEGRITY_MIGRATION_KEY = 'task_integrity_legacy_migrated_v1';
const AMBIENT_OWNER = '@ambient';
const migratedIntegrityDatabases = new Set<string>();
const pendingBaselineCaptures = new Map<string, Promise<IntegrityAuthority | null>>();
const CODE_MUTATING_TOOLS = new Set<string>([
  OP.EDIT,
  OP.CHANGES_TIDY_RUN,
  OP.CHANGES_RESTORE
]);
const REPOSITORY_RECONCILE_TOOLS = new Set<string>([
  OP.VALIDATE_CHECKS,
  OP.PUBLISH_COMMIT,
  OP.WORK_FINISH,
  OP.WORK_CANCEL
]);

type IntegrityConfig = Record<string, any>;
type IntegrityEvent = Record<string, any>;

interface RepositoryBaseline {
  pending?: boolean;
  branch: string;
  head: string;
  unborn: boolean;
  changedFiles: string[];
  opaqueDirectories?: string[];
  observationComplete?: boolean;
}

interface IntegrityAuthority extends Record<string, any> {
  version: number;
  taskId: string;
  workspace: string;
  workspacePath: string;
  createdAt: string;
  updatedAt: string;
  baseline: RepositoryBaseline;
  taskOwnedChangedFiles: string[];
  ephemeralWorkspaceFiles: Array<{ path: string; sha256: string; sizeBytes: number; markedAt: string }>;
  ambientChangedFiles: string[];
  externalChangedFiles: string[];
  mutationGeneration: number;
  latestValidatedMutationGeneration: number;
  validatedWorkspaceGeneration: number;
  validationResult: string;
  hasPassedValidation: boolean;
  latestPassedValidationAt: string;
  validationAt: string;
  validationLevel: string;
  validationFingerprint: string;
  validationScope: string[];
  validatedRepositoryFingerprint: string;
  conflictingExternalMutations: string[];
  finalCompletionGeneration: number | null;
  completedAt: string;
  cancelledAt: string;
  lastMutationAt: string;
  lastMutationTool: string;
}

interface WorkspaceIntegrityState extends Record<string, any> {
  version: number;
  workspace: string;
  generation: number;
  updatedAt: string;
  lastMutation: Record<string, any> | null;
  uncommittedOwners: Record<string, string[]>;
}

interface IntegrityProjection {
  taskMutationGeneration: number;
  taskValidatedMutationGeneration: number;
  taskWorkspaceGeneration: number;
  taskOwnedChangedFiles: string[];
  taskUncommittedChangedFiles: string[];
  taskConflictingChangedFiles: string[];
  externalChangedFiles: string[];
}

interface OwnershipProjection {
  ownedFiles: string[];
  conflictingFiles: string[];
}

interface RepositoryEventState {
  baseline: RepositoryBaseline | null;
  changedFiles: string[] | null;
  statusOutput?: string;
  opaqueDirectories?: string[];
}

class TaskIntegrityError extends Error {
  readonly code: string;
  readonly retryable: boolean;

  constructor(code: string, message: string, options: ErrorOptions = {}) {
    super(message, options);
    this.name = 'TaskIntegrityError';
    this.code = code;
    this.retryable = code === 'TASK_INTEGRITY_PERSISTENCE_FAILED';
  }
}

async function recordTaskIntegrityEvent(config: IntegrityConfig, event: IntegrityEvent = {}): Promise<IntegrityProjection | null> {
  const taskId = clean(event.taskId);
  const workspaceAlias = clean(event.workspace);
  if (!workspaceAlias || event.taskIntegrityEligible === false || event.taskResultFactsEligible === false) return null;
  if (taskId && Number(event.taskIdentityVersion || 0) < 2) return null;

  try {
    if (!integrityEventRequiresPersistence(event)) {
      return taskId ? readIntegrityProjection(config, taskId, workspaceAlias) : null;
    }
    const workspace = resolveWorkspace(config, workspaceAlias);
    const repository = await repositoryStateForEvent(workspace, config, event);
    return await withIntegrityTransactionRetry(config, db => {
      if (!taskId) {
        const workspaceState = normalizeWorkspaceState(readWorkspaceRow(db, workspace.alias) || createWorkspaceState(workspace.alias));
        applyWorkspaceIntegrityEvent(workspaceState, event, repository.changedFiles, repository.opaqueDirectories);
        writeWorkspaceRow(db, workspace.alias, workspaceState);
        reconcilePeerWorkspaceOwners(db, config, workspace, repository.statusOutput === undefined ? null : repository.changedFiles, repository.opaqueDirectories);
        return null;
      }
      let authority = readTaskRow(db, taskId);
      if (!authority) {
        const tool = clean(event.tool);
        if (tool === OP.WORK_FINISH || tool === OP.WORK_CANCEL) return null;
        if (tool !== OP.WORK_BEGIN) {
          throw new TaskIntegrityError(
            'TASK_INTEGRITY_STATE_MISSING',
            `Authoritative integrity state is missing for logical task '${taskId}'. Omit work_id to run at workspace scope, or start a new durable work session.`
          );
        }
        authority = createAuthority(taskId, workspace, event, repository.baseline);
      }
      const ownedWorkspace = resolveWorkspace(config, authority.workspace || workspaceAlias);
      const workspaceState = readWorkspaceRow(db, ownedWorkspace.alias) || createWorkspaceState(ownedWorkspace.alias);
      applyIntegrityEvent(authority, workspaceState, ownedWorkspace, event, repository.changedFiles, repository.opaqueDirectories);
      writeTaskRow(db, taskId, authority);
      writeWorkspaceRow(db, ownedWorkspace.alias, workspaceState);
      reconcilePeerWorkspaceOwners(db, config, ownedWorkspace, repository.statusOutput === undefined ? null : repository.changedFiles, repository.opaqueDirectories);
      return integrityProjection(authority, workspaceState, physicalTaskOwnership(db, config, authority, workspaceState));
    });
  } catch (error) {
    if (error instanceof TaskIntegrityError) throw error;
    throw new TaskIntegrityError(
      'TASK_INTEGRITY_PERSISTENCE_FAILED',
      `Workspace/task integrity state could not be persisted for '${workspaceAlias}'.`,
      { cause: error }
    );
  }
}

// Called only under the same BEGIN IMMEDIATE as a matched projectless
// Work binding. Use the existing integrity owner and deferred baseline;
// there is no repository observation or file mutation at Read admission.
function bindDeferredWorkIntegrity(
  db: DatabaseSync, config: IntegrityConfig, taskId: string, workspaceAlias: string
): void {
  // Don't let an unimported legacy row lose ownership to a new binding.
  if (stateMetaValue(db, LEGACY_INTEGRITY_MIGRATION_KEY, '') !== '1'
    && fs.existsSync(integrityDir(config))) {
    throw new TaskIntegrityError('TASK_INTEGRITY_STATE_INVALID', 'Existing Work integrity must be recovered before binding.');
  }
  const workspace = resolveWorkspace(config, workspaceAlias);
  if (workspace.alias !== workspaceAlias) throw new Error('The admitted Work project is no longer configured.');
  const prior = readTaskRow(db, taskId);
  if (prior) {
    if (prior.workspace !== workspaceAlias || prior.workspacePath !== workspace.path
      || prior.completedAt || prior.cancelledAt) {
      throw new TaskIntegrityError('TASK_INTEGRITY_STATE_INVALID', 'Existing Work integrity cannot be rebound.');
    }
    return;
  }
  const event = { tool: OP.WORK_BEGIN, workspace: workspaceAlias, deferBaseline: true };
  const authority = createAuthority(taskId, workspace, event,
    { pending: true, branch: '', head: '', unborn: false, changedFiles: [] });
  const workspaceState = readWorkspaceRow(db, workspaceAlias) || createWorkspaceState(workspaceAlias);
  applyIntegrityEvent(authority, workspaceState, workspace, event);
  writeTaskRow(db, taskId, authority);
  writeWorkspaceRow(db, workspaceAlias, workspaceState);
}

// Capture the ownership baseline before the first operation can change files,
// inside its workspace queue. Creating an identity must not wait on Git.
async function ensureTaskBaseline(
  config: IntegrityConfig,
  taskId: string,
  workspaceAlias: string,
  options: { signal?: AbortSignal; onStatusOutput?: (statusOutput: string) => void } = {}
): Promise<IntegrityAuthority | null> {
  options.signal?.throwIfAborted?.();
  const initial = assertTaskWorkspaceRoot(config, taskId, resolveWorkspace(config, workspaceAlias));
  if (!initial?.baseline.pending) return initial;
  const key = `${stateDatabasePath(config)}\0${workspaceAlias}\0${taskId}`;
  const existing = pendingBaselineCaptures.get(key);
  if (existing) return existing;
  const capture = captureTaskBaseline(config, taskId, workspaceAlias, options);
  pendingBaselineCaptures.set(key, capture);
  try {
    return await capture;
  } finally {
    if (pendingBaselineCaptures.get(key) === capture) pendingBaselineCaptures.delete(key);
  }
}

async function captureTaskBaseline(
  config: IntegrityConfig,
  taskId: string,
  workspaceAlias: string,
  options: { signal?: AbortSignal; onStatusOutput?: (statusOutput: string) => void } = {}
): Promise<IntegrityAuthority | null> {
  options.signal?.throwIfAborted?.();
  const workspace = resolveWorkspace(config, workspaceAlias);
  const repository = await repositoryStateForEvent(workspace, config, { tool: OP.WORK_BEGIN }, options);
  if (repository.statusOutput !== undefined) options.onStatusOutput?.(repository.statusOutput);
  return withIntegrityTransactionRetry(config, db => {
    const authority = readTaskRow(db, taskId);
    if (!authority?.baseline.pending || !repository.baseline) return authority;
    authority.baseline = repository.baseline;
    authority.ambientChangedFiles = repository.baseline.changedFiles;
    const state = normalizeWorkspaceState(readWorkspaceRow(db, workspaceAlias) || createWorkspaceState(workspaceAlias));
    reconcileWorkspaceOwners(state, repository.baseline.changedFiles, repository.baseline.opaqueDirectories);
    for (const file of repository.baseline.changedFiles) {
      if (!state.uncommittedOwners[file]?.length) addWorkspaceOwner(state, file, AMBIENT_OWNER);
    }
    writeTaskRow(db, taskId, authority);
    writeWorkspaceRow(db, workspaceAlias, state);
    reconcilePeerWorkspaceOwners(db, config, workspace, repository.statusOutput === undefined ? null : repository.baseline.changedFiles, repository.baseline.opaqueDirectories);
    return authority;
  }, options.signal ? { signal: options.signal } : {});
}

function readTaskIntegrity(config: IntegrityConfig, taskId: unknown, workspaceAlias = ''): IntegrityAuthority | null {
  try {
    const authority = withIntegrityDatabase(config, db => readTaskRow(db, taskId));
    if (!authority) return null;
    if (workspaceAlias && authority.workspace !== workspaceAlias) return null;
    return authority;
  } catch (error) {
    if (error instanceof TaskIntegrityError) throw error;
    throw new TaskIntegrityError('TASK_INTEGRITY_STATE_INVALID', `Authoritative integrity state is unreadable for logical task '${String(taskId || '')}'.`, { cause: error });
  }
}

function assertTaskWorkspaceRoot(config: IntegrityConfig, taskId: string, workspace: { alias: string; path: string }): IntegrityAuthority | null {
  const authority = readTaskIntegrity(config, taskId, workspace.alias);
  if (authority?.workspacePath && physicalOwnershipPath(authority.workspacePath) !== physicalOwnershipPath(workspace.path)) {
    throw new TaskIntegrityError('TASK_WORKSPACE_ROOT_CHANGED',
      'This work session belongs to a different physical project folder. Start a new work session for the current folder; existing file ownership was preserved.');
  }
  return authority;
}

function taskOwnedChangedFiles(config: IntegrityConfig, taskId: unknown, workspaceAlias = ''): string[] {
  const authority = readTaskIntegrity(config, taskId, workspaceAlias);
  return deliverableTaskOwnedFiles(authority);
}

function taskCommitOwnership(config: IntegrityConfig, taskId: unknown, workspaceAlias = ''): OwnershipProjection {
  return withIntegrityDatabase(config, db => {
    const authority = readTaskRow(db, taskId);
    if (!authority || (workspaceAlias && authority.workspace !== workspaceAlias)) return { ownedFiles: [], conflictingFiles: [] };
    const workspace = normalizeWorkspaceState(readWorkspaceRow(db, authority.workspace) || createWorkspaceState(authority.workspace));
    return filterEphemeralOwnership(physicalTaskOwnership(db, config, authority, workspace), authority);
  }, { transaction: true, readonly: true });
}

function claimTaskChangedFiles(config: IntegrityConfig, taskId: unknown, workspaceAlias: unknown, changedFiles: unknown[] = []): OwnershipProjection {
  const owner = clean(taskId);
  const workspace = clean(workspaceAlias);
  const files = exactPaths(changedFiles);
  if (!owner || !workspace || !files.length) return { ownedFiles: [], conflictingFiles: [] };
  return withIntegrityTransaction(config, db => {
    const authority = readTaskRow(db, owner);
    if (!authority || authority.workspace !== workspace) return { ownedFiles: [], conflictingFiles: [] };
    const workspaceState = normalizeWorkspaceState(readWorkspaceRow(db, workspace) || createWorkspaceState(workspace));
    for (const file of files) addWorkspaceOwner(workspaceState, file, owner);
    writeWorkspaceRow(db, workspace, workspaceState);
    return physicalTaskOwnership(db, config, authority, workspaceState);
  });
}

// Capture only known native-edit paths beneath an opaque baseline directory.
function captureNativeMutationPaths(config: IntegrityConfig, taskId: string, workspaceAlias: string, paths: readonly string[], options: { operation?: string; proposedContent?: string } = {}): void {
  const authority = readTaskIntegrity(config, taskId, workspaceAlias);
  if (!authority) return;
  const roots = authority.baseline.opaqueDirectories || [];
  const dirty = exactPaths(paths).map(file => resolveSafePath(authority.workspacePath, file, {
    operation: options.operation || 'write', ...(options.proposedContent !== undefined ? { proposedContent: options.proposedContent } : {})
  }).relativePath).filter(file => {
    if (!fs.existsSync(path.resolve(authority.workspacePath, file))) return false;
    const previous = authority.nativeFileStates?.[file];
    if (previous) {
      const current = nativeFileState(authority.workspacePath, file, options);
      return previous === 'unavailable' || current === 'unavailable' || previous !== current;
    }
    return authority.baseline.observationComplete === false || roots.some(root => file.startsWith(root));
  });
  if (!dirty.length) return;
  withIntegrityTransaction(config, db => {
    const current = readTaskRow(db, taskId);
    if (!current) return;
    const state = normalizeWorkspaceState(readWorkspaceRow(db, workspaceAlias) || createWorkspaceState(workspaceAlias));
    for (const file of dirty) addWorkspaceOwner(state, file, AMBIENT_OWNER);
    current.baseline.changedFiles = unique([...current.baseline.changedFiles, ...dirty]);
    writeTaskRow(db, taskId, current);
    writeWorkspaceRow(db, workspaceAlias, state);
  });
}

function nativeFileState(root: string, file: string, options: { operation?: string; proposedContent?: string } = {}): string {
  try {
    const stat = fs.lstatSync(resolveSafePath(root, file, {
      operation: options.operation || 'read', ...(options.proposedContent !== undefined ? { proposedContent: options.proposedContent } : {})
    }).absolutePath, { bigint: true });
    return [stat.mode, stat.size, stat.mtimeNs, stat.ctimeNs, stat.ino].join(':');
  } catch { return 'unavailable'; }
}

function releaseTaskChangedFiles(config: IntegrityConfig, taskId: unknown, workspaceAlias: unknown, changedFiles: unknown[] = []): OwnershipProjection {
  const owner = clean(taskId);
  const workspace = clean(workspaceAlias);
  const files = exactPaths(changedFiles);
  if (!owner || !workspace || !files.length) return { ownedFiles: [], conflictingFiles: [] };
  return withIntegrityTransaction(config, db => {
    const workspaceState = normalizeWorkspaceState(readWorkspaceRow(db, workspace) || createWorkspaceState(workspace));
    for (const file of files) removeWorkspaceOwner(workspaceState, file, owner);
    writeWorkspaceRow(db, workspace, workspaceState);
    const authority = readTaskRow(db, owner);
    return authority ? physicalTaskOwnership(db, config, authority, workspaceState) : taskCommitOwnershipFromState(workspaceState, owner);
  });
}

function readWorkspaceIntegrity(config: IntegrityConfig, workspaceAlias: unknown, options: { timeoutMs?: number } = {}): WorkspaceIntegrityState {
  try {
    return withIntegrityDatabase(config, db => normalizeWorkspaceState(readWorkspaceRow(db, workspaceAlias) || createWorkspaceState(workspaceAlias)), options);
  } catch (error) {
    if (error instanceof TaskIntegrityError) throw error;
    throw new TaskIntegrityError('TASK_INTEGRITY_STATE_INVALID', `Workspace integrity state is unreadable for '${String(workspaceAlias || '')}'.`, { cause: error });
  }
}

function applyIntegrityEvent(
  authority: IntegrityAuthority,
  workspaceState: WorkspaceIntegrityState,
  workspace: Record<string, any>,
  event: IntegrityEvent,
  repositoryChanged: string[] | null = null,
  opaqueDirectories: string[] = []
): void {
  const tool = clean(event.tool);
  const timestamp = clean(event.ts) || new Date().toISOString();
  const changedFiles = exactChangedFiles(event);
  const ephemeralChangedFiles = exactEphemeralChangedFiles(event).filter(file => changedFiles.includes(file));
  const mutation = eventMutatedCode(event);
  const uncertain = event.mutationEffect === 'unknown' || event.mutationUnknown === true;
  const ownershipFiles = uncertain ? [] : changedFiles;
  const possibleChangedFiles = uncertain ? unique([...changedFiles, ...exactPaths(event.possibleChangedFiles)]) : [];
  normalizeWorkspaceState(workspaceState);
  if (Array.isArray(repositoryChanged)) reconcileWorkspaceOwners(workspaceState, repositoryChanged, opaqueDirectories);
  if (tool === OP.WORK_BEGIN && Array.isArray(repositoryChanged)) {
    for (const file of exactPaths(repositoryChanged)) {
      if (!workspaceState.uncommittedOwners[file]?.length) addWorkspaceOwner(workspaceState, file, AMBIENT_OWNER);
    }
  }

  authority.updatedAt = timestamp;
  authority.workspace = String(workspace.alias || '');
  authority.workspacePath = String(workspace.path || '');

  if (mutation) {
    authority.mutationGeneration += 1;
    authority.taskOwnedChangedFiles = unique([...authority.taskOwnedChangedFiles, ...ownershipFiles]);
    updateEphemeralWorkspaceFiles(authority, workspace, ownershipFiles, ephemeralChangedFiles, timestamp);
    for (const file of ownershipFiles) addWorkspaceOwner(workspaceState, file, authority.taskId);
    // Unknown final bytes are protected ambient work, never an exclusive claim.
    for (const file of possibleChangedFiles) addWorkspaceOwner(workspaceState, file, AMBIENT_OWNER);
    authority.possibleChangedFiles = unique([...(authority.possibleChangedFiles || []), ...possibleChangedFiles]);
    authority.lastMutationUnknown = uncertain;
    if (tool === OP.EDIT && !uncertain) {
      authority.nativeFileStates ||= {};
      for (const file of ownershipFiles.slice(0, 200)) authority.nativeFileStates[file] = nativeFileState(authority.workspacePath, file);
    }
    authority.lastMutationAt = timestamp;
    authority.lastMutationTool = tool;
    authority.validationResult = authority.validationResult === 'passed' ? 'stale' : authority.validationResult;
    authority.validatedRepositoryFingerprint = '';
    workspaceState.generation += 1;
    workspaceState.updatedAt = timestamp;
    workspaceState.lastMutation = {
      taskId: authority.taskId,
      generation: workspaceState.generation,
      changedFiles,
      ...(uncertain ? { mutationUnknown: true, possibleChangedFiles } : {}),
      tool,
      at: timestamp
    };
  }

  if (tool === OP.VALIDATE_CHECKS || (tool === OP.EDIT && clean(event.validationStatus))) {
    applyValidationState(authority, workspaceState, event, timestamp);
  }

  if (event.completionKnown === true || tool === OP.WORK_FINISH && event.ok !== false) {
    authority.finalCompletionGeneration = authority.mutationGeneration;
    authority.completedAt = timestamp;
  }
  if (tool === OP.WORK_CANCEL && event.ok !== false && clean(event.taskCancellationStatus).toLowerCase() !== 'cancelling') {
    authority.cancelledAt = timestamp;
  }
  if (tool === OP.PUBLISH_COMMIT && event.commitCreated === true) {
    const committedFiles = exactCommittedFiles(event);
    for (const file of committedFiles) removeWorkspaceOwner(workspaceState, file, authority.taskId);
    if (committedFiles.length && Array.isArray(authority.ephemeralWorkspaceFiles)) {
      const committed = new Set(committedFiles);
      authority.ephemeralWorkspaceFiles = authority.ephemeralWorkspaceFiles
        .filter(record => !committed.has(normalizePath(record?.path)));
    }
  }

  if (mutation || REPOSITORY_RECONCILE_TOOLS.has(tool)) {
    authority.ambientChangedFiles = Array.isArray(repositoryChanged) ? repositoryChanged : authority.ambientChangedFiles;
    authority.externalChangedFiles = authority.ambientChangedFiles.filter(file =>
      !authority.baseline.changedFiles.includes(file) && !authority.taskOwnedChangedFiles.includes(file)
    );
  }

}

function applyWorkspaceIntegrityEvent(workspaceState: WorkspaceIntegrityState, event: IntegrityEvent, repositoryChanged: string[] | null = null, opaqueDirectories: string[] = []): void {
  const tool = clean(event.tool);
  const timestamp = clean(event.ts) || new Date().toISOString();
  const changedFiles = exactChangedFiles(event);
  const mutation = eventMutatedCode(event);
  normalizeWorkspaceState(workspaceState);
  if (Array.isArray(repositoryChanged)) reconcileWorkspaceOwners(workspaceState, repositoryChanged, opaqueDirectories);
  if (!mutation) return;
  for (const file of unique([...changedFiles, ...exactPaths(event.possibleChangedFiles)])) addWorkspaceOwner(workspaceState, file, AMBIENT_OWNER);
  workspaceState.generation += 1;
  workspaceState.updatedAt = timestamp;
  workspaceState.lastMutation = {
    taskId: '',
    generation: workspaceState.generation,
    changedFiles,
    tool,
    at: timestamp
  };
}

function integrityEventRequiresPersistence(event: IntegrityEvent): boolean {
  const tool = clean(event?.tool);
  const mutation = eventMutatedCode(event);
  return tool === OP.WORK_BEGIN
    || mutation
    || Boolean(clean(event?.validationStatus))
    || REPOSITORY_RECONCILE_TOOLS.has(tool)
    || event?.completionKnown === true;
}

function readIntegrityProjection(config: IntegrityConfig, taskId: string, workspaceAlias: string): IntegrityProjection {
  return withIntegrityDatabase(config, db => {
    const authority = readTaskRow(db, taskId);
    if (!authority) {
      throw new TaskIntegrityError(
        'TASK_INTEGRITY_STATE_MISSING',
        `Authoritative integrity state is missing for logical task '${taskId}'. Start a new logical task rather than reconstructing safety state from audit history.`
      );
    }
    const workspace = clean(authority.workspace || workspaceAlias);
    const workspaceState = readWorkspaceRow(db, workspace) || createWorkspaceState(workspace);
    return integrityProjection(authority, workspaceState, physicalTaskOwnership(db, config, authority, workspaceState));
  }, { transaction: true, readonly: true });
}

function integrityProjection(authority: IntegrityAuthority, workspaceState: WorkspaceIntegrityState, ownership: OwnershipProjection): IntegrityProjection {
  return {
    taskMutationGeneration: authority.mutationGeneration,
    taskValidatedMutationGeneration: authority.latestValidatedMutationGeneration,
    taskWorkspaceGeneration: workspaceState.generation,
    taskOwnedChangedFiles: deliverableTaskOwnedFiles(authority),
    taskUncommittedChangedFiles: filterEphemeralOwnership(ownership, authority).ownedFiles,
    taskConflictingChangedFiles: filterEphemeralOwnership(ownership, authority).conflictingFiles,
    externalChangedFiles: authority.externalChangedFiles
  };
}

function applyValidationState(authority: IntegrityAuthority, workspaceState: WorkspaceIntegrityState, event: IntegrityEvent, timestamp: string): void {
  const validationStatus = clean(event.validationStatus);
  authority.validationResult = validationStatus || (event.ok === false ? 'failed' : 'not_run');
  authority.validationAt = timestamp;
  authority.validationLevel = clean(event.validationLevel);
  authority.validationFingerprint = clean(event.validationFingerprint);
  authority.validationScope = Array.isArray(event.validationScope)
    ? unique(event.validationScope.map(normalizePath).filter(Boolean))
    : authority.validationScope || [];
  if (authority.validationResult !== 'passed') return;
  authority.hasPassedValidation = true;
  authority.latestPassedValidationAt = timestamp;
  authority.latestValidatedMutationGeneration = authority.mutationGeneration;
  authority.validatedWorkspaceGeneration = workspaceState.generation;
  authority.validatedRepositoryFingerprint = authority.validationFingerprint;
  authority.conflictingExternalMutations = [];
}

function createAuthority(taskId: string, workspace: Record<string, any>, event: IntegrityEvent, baseline: RepositoryBaseline | null): IntegrityAuthority {
  if (!baseline) throw new TaskIntegrityError('TASK_INTEGRITY_STATE_INVALID', 'Repository baseline was not captured for task creation.');
  const timestamp = clean(event.ts) || new Date().toISOString();
  return {
    version: STORE_VERSION,
    taskId,
    workspace: String(workspace.alias || ''),
    workspacePath: String(workspace.path || ''),
    createdAt: timestamp,
    updatedAt: timestamp,
    baseline,
    taskOwnedChangedFiles: [],
    ephemeralWorkspaceFiles: [],
    ambientChangedFiles: baseline.changedFiles,
    externalChangedFiles: [],
    mutationGeneration: 0,
    latestValidatedMutationGeneration: 0,
    validatedWorkspaceGeneration: 0,
    validationResult: 'not_run',
    hasPassedValidation: false,
    latestPassedValidationAt: '',
    validationAt: '',
    validationLevel: '',
    validationFingerprint: '',
    validationScope: [],
    validatedRepositoryFingerprint: '',
    conflictingExternalMutations: [],
    finalCompletionGeneration: null,
    completedAt: '',
    cancelledAt: '',
    lastMutationAt: '',
    lastMutationTool: ''
  };
}

function createWorkspaceState(workspace: unknown): WorkspaceIntegrityState {
  return {
    version: STORE_VERSION,
    workspace: clean(workspace),
    generation: 0,
    updatedAt: '',
    lastMutation: null,
    uncommittedOwners: {}
  };
}

async function repositoryStateForEvent(
  workspace: Record<string, any>,
  config: IntegrityConfig,
  event: IntegrityEvent,
  options: { signal?: AbortSignal } = {}
): Promise<RepositoryEventState> {
  const tool = clean(event?.tool);
  if (tool === OP.WORK_BEGIN && event.deferBaseline === true) {
    return { baseline: { pending: true, branch: '', head: '', unborn: false, changedFiles: [] }, changedFiles: null };
  }
  const needsChangedFiles = tool === OP.WORK_BEGIN
    || REPOSITORY_RECONCILE_TOOLS.has(tool)
    || Boolean(clean(event?.validationStatus));
  if (!needsChangedFiles) return { baseline: null, changedFiles: null };
  options.signal?.throwIfAborted?.();
  const statusResult = await readGitObservation(workspace.path, config, { signal: options.signal, timeoutMs: process.platform === 'win32' ? 2000 : 500 });
  options.signal?.throwIfAborted?.();
  const statusOutput = statusResult.exitCode === 0 && !statusResult.stdoutTruncated
    ? String(statusResult.stdout || '')
    : undefined;
  // A failed or truncated read cannot prove the tree is clean. Preserve
  // existing owners until a later successful repository reconciliation.
  if (statusOutput === undefined && tool !== OP.WORK_BEGIN) return { baseline: null, changedFiles: null };
  const parsed = statusOutput !== undefined
    ? parseGitStatus(statusOutput)
    : { branch: null, unborn: false, entries: [] };
  const entries = Array.isArray(parsed.entries) ? parsed.entries : [];
  const opaqueDirectories = entries.filter(entry => entry.opaqueDirectory).map(entry => entry.path);
  const changedFiles: string[] = unique(entries.flatMap(gitStatusEntryPaths).map(normalizePath).filter(Boolean)).sort();
  if (tool !== OP.WORK_BEGIN) return { baseline: null, changedFiles, opaqueDirectories, ...(statusOutput !== undefined ? { statusOutput } : {}) };
  const headResult = await runProcess('git', ['rev-parse', '--verify', 'HEAD'], {
    cwd: workspace.path,
    timeout: 30_000,
    maxOutputBytes: 1024 * 1024,
    ...(options.signal ? { signal: options.signal } : {})
  }, config);
  options.signal?.throwIfAborted?.();
  const head = headResult.exitCode === 0 && !headResult.stdoutTruncated ? String(headResult.stdout || '').trim() : '';
  return {
    changedFiles,
    opaqueDirectories,
    ...(statusOutput !== undefined ? { statusOutput } : {}),
    baseline: {
      branch: parsed.branch || '',
      head,
      unborn: parsed.unborn === true || Boolean(parsed.branch && !head),
      opaqueDirectories,
      observationComplete: statusOutput !== undefined,
      changedFiles
    }
  };
}

function eventMutatedCode(event: IntegrityEvent): boolean {
  const tool = clean(event.tool);
  if (tool !== OP.EXEC && !CODE_MUTATING_TOOLS.has(tool)) return false;
  if (event.executed === false || event.mutationEffect === 'none') return false;
  if (event.mutationEffect === 'applied' || event.mutationEffect === 'unknown') return true;
  if (tool === OP.EXEC) return exactChangedFiles(event).length > 0 || event.mutationUnknown === true;
  return CODE_MUTATING_TOOLS.has(tool)
    && (event.ok !== false || exactChangedFiles(event).length > 0 || event.mutationUnknown === true);
}

function exactChangedFiles(event: IntegrityEvent): string[] {
  return exactPaths(event.changedFiles);
}

function exactEphemeralChangedFiles(event: IntegrityEvent): string[] {
  return exactPaths(event.ephemeralChangedFiles);
}

function exactCommittedFiles(event: IntegrityEvent): string[] {
  return exactPaths(event.committedFiles);
}

function exactPaths(values: unknown): string[] {
  return unique((Array.isArray(values) ? values : []).map(normalizePath).filter(file => file && !file.endsWith('/')));
}

function deliverableTaskOwnedFiles(authority: IntegrityAuthority | null | undefined): string[] {
  const ephemeral = ephemeralWorkspacePathSet(authority);
  return unique((Array.isArray(authority?.taskOwnedChangedFiles) ? authority.taskOwnedChangedFiles : [])
    .map(normalizePath)
    .filter(file => file && !ephemeral.has(file)));
}

function filterEphemeralOwnership(ownership: OwnershipProjection, authority: IntegrityAuthority | null | undefined): OwnershipProjection {
  const ephemeral = ephemeralWorkspacePathSet(authority);
  return {
    ownedFiles: ownership.ownedFiles.filter(file => !ephemeral.has(normalizePath(file))),
    conflictingFiles: ownership.conflictingFiles.filter(file => !ephemeral.has(normalizePath(file)))
  };
}

function ephemeralWorkspacePathSet(authority: IntegrityAuthority | null | undefined): Set<string> {
  const ephemeral = new Set<string>();
  const workspaceRoot = clean(authority?.workspacePath);
  for (const record of Array.isArray(authority?.ephemeralWorkspaceFiles) ? authority.ephemeralWorkspaceFiles : []) {
    const file = normalizePath(record?.path);
    const expectedSha256 = clean(record?.sha256).toLowerCase();
    if (!file || !/^[a-f0-9]{64}$/.test(expectedSha256)) continue;
    if (!workspaceRoot) {
      ephemeral.add(file);
      continue;
    }
    try {
      const safe = resolveSafePath(workspaceRoot, file, { operation: 'read' });
      if (!fs.existsSync(safe.absolutePath)) {
        ephemeral.add(file);
        continue;
      }
      const stat = fs.statSync(safe.absolutePath);
      if (!stat.isFile()) continue;
      if (Number.isSafeInteger(record?.sizeBytes) && Number(record.sizeBytes) !== stat.size) continue;
      if (fileSha256(workspaceRoot, safe.relativePath) === expectedSha256) ephemeral.add(file);
    } catch {}
  }
  return ephemeral;
}

function updateEphemeralWorkspaceFiles(
  authority: IntegrityAuthority,
  workspace: Record<string, any>,
  changedFiles: string[],
  ephemeralChangedFiles: string[],
  timestamp: string
): void {
  const records = new Map<string, { path: string; sha256: string; sizeBytes: number; markedAt: string }>();
  for (const record of Array.isArray(authority.ephemeralWorkspaceFiles) ? authority.ephemeralWorkspaceFiles : []) {
    const file = normalizePath(record?.path);
    const sha256 = clean(record?.sha256).toLowerCase();
    if (!file || !/^[a-f0-9]{64}$/.test(sha256)) continue;
    records.set(file, {
      path: file,
      sha256,
      sizeBytes: Number.isSafeInteger(record?.sizeBytes) ? Number(record.sizeBytes) : 0,
      markedAt: clean(record?.markedAt) || timestamp
    });
  }

  const ephemeral = new Set(ephemeralChangedFiles.map(normalizePath).filter(Boolean));
  for (const file of changedFiles.map(normalizePath).filter(Boolean)) {
    if (!ephemeral.has(file)) records.delete(file);
  }
  for (const file of ephemeral) {
    try {
      const safe = resolveSafePath(workspace.path, file, { operation: 'read' });
      const stat = fs.statSync(safe.absolutePath);
      if (!stat.isFile()) {
        records.delete(file);
        continue;
      }
      records.set(file, {
        path: safe.relativePath,
        sha256: fileSha256(workspace.path, safe.relativePath),
        sizeBytes: stat.size,
        markedAt: timestamp
      });
    } catch {
      records.delete(file);
    }
  }
  authority.ephemeralWorkspaceFiles = [...records.values()].sort((left, right) => left.path.localeCompare(right.path));
}

function normalizeWorkspaceState(workspaceState: WorkspaceIntegrityState): WorkspaceIntegrityState {
  if (!workspaceState.uncommittedOwners || typeof workspaceState.uncommittedOwners !== 'object' || Array.isArray(workspaceState.uncommittedOwners)) {
    workspaceState.uncommittedOwners = {};
  }
  for (const [file, owners] of Object.entries(workspaceState.uncommittedOwners)) {
    const normalizedFile = normalizePath(file);
    const normalizedOwners = unique((Array.isArray(owners) ? owners : []).map(clean).filter(Boolean));
    if (!normalizedFile || !normalizedOwners.length) {
      delete workspaceState.uncommittedOwners[file];
      continue;
    }
    if (normalizedFile !== file) delete workspaceState.uncommittedOwners[file];
    workspaceState.uncommittedOwners[normalizedFile] = normalizedOwners;
  }
  return workspaceState;
}

function addWorkspaceOwner(workspaceState: WorkspaceIntegrityState, file: unknown, owner: unknown): void {
  const normalizedFile = normalizePath(file);
  const normalizedOwner = clean(owner);
  if (!normalizedFile || !normalizedOwner || normalizedFile.endsWith('/')) return;
  workspaceState.uncommittedOwners[normalizedFile] = unique([
    ...(workspaceState.uncommittedOwners[normalizedFile] || []),
    normalizedOwner
  ]);
}

function removeWorkspaceOwner(workspaceState: WorkspaceIntegrityState, file: unknown, owner: unknown): void {
  const normalizedFile = normalizePath(file);
  const normalizedOwner = clean(owner);
  if (!normalizedFile || !normalizedOwner || normalizedFile.endsWith('/')) return;
  const owners = (workspaceState.uncommittedOwners[normalizedFile] || []).filter(value => value !== normalizedOwner);
  if (owners.length) workspaceState.uncommittedOwners[normalizedFile] = owners;
  else delete workspaceState.uncommittedOwners[normalizedFile];
}

function reconcileWorkspaceOwners(workspaceState: WorkspaceIntegrityState, repositoryChanged: unknown, opaqueDirectories: readonly string[] = []): void {
  const dirty = new Set(exactPaths(repositoryChanged));
  for (const file of Object.keys(workspaceState.uncommittedOwners)) {
    if (!dirty.has(file) && !opaqueDirectories.some(directory => file.startsWith(directory))) delete workspaceState.uncommittedOwners[file];
  }
  for (const file of dirty) {
    if (!workspaceState.uncommittedOwners[file]?.length) addWorkspaceOwner(workspaceState, file, AMBIENT_OWNER);
  }
}

function taskCommitOwnershipFromState(workspaceState: WorkspaceIntegrityState, taskId: unknown): OwnershipProjection {
  const owner = clean(taskId);
  const ownedFiles: string[] = [];
  const conflictingFiles: string[] = [];
  for (const [file, owners] of Object.entries(workspaceState?.uncommittedOwners || {})) {
    if (!owners.includes(owner)) continue;
    ownedFiles.push(file);
    if (owners.some(value => value !== owner)) conflictingFiles.push(file);
  }
  return { ownedFiles: unique(ownedFiles).sort(), conflictingFiles: unique(conflictingFiles).sort() };
}

function physicalOwnershipPath(root: string, file = ''): string {
  let physical;
  try { physical = realRootOf(root); }
  catch (error) {
    if (!['ENOENT', 'ENOTDIR'].includes(errorCode(error))) throw error;
    physical = path.resolve(root);
  }
  const absolute = path.resolve(physical, file);
  return process.platform === 'win32' ? absolute.toLowerCase() : absolute;
}

// Keep the existing per-workspace history/generations, but compare claims using
// physical paths. Alias names and nested roots cannot split one file's owners.
function workspaceClaims(db: DatabaseSync, config: IntegrityConfig, alias = '') {
  const rows = db.prepare('SELECT workspace,payload FROM workspace_integrity WHERE workspace<>?').all(alias) as Array<{ workspace: string; payload: string }>;
  const roots = new Map<string, string>();
  const owners = new Map<string, IntegrityAuthority | null>();
  return rows.map(row => {
    const state = normalizeWorkspaceState(parseIntegrityPayload(row.payload, 'workspace') as WorkspaceIntegrityState);
    const claims: Array<{ file: string; owner: string; absolute: string }> = [];
    for (const [file, fileOwners] of Object.entries(state.uncommittedOwners)) {
      for (const owner of fileOwners) {
        if (owner !== AMBIENT_OWNER && !owners.has(owner)) owners.set(owner, readTaskRow(db, owner));
        const root = owners.get(owner)?.workspacePath || config.workspaces?.[row.workspace]?.path;
        if (!root) continue;
        if (!roots.has(root)) roots.set(root, physicalOwnershipPath(root));
        const absolute = path.resolve(roots.get(root)!, file);
        claims.push({ file, owner, absolute: process.platform === 'win32' ? absolute.toLowerCase() : absolute });
      }
    }
    return { alias: row.workspace, state, claims };
  });
}

function physicalTaskOwnership(db: DatabaseSync, config: IntegrityConfig, authority: IntegrityAuthority, state: WorkspaceIntegrityState): OwnershipProjection {
  const own = taskCommitOwnershipFromState(normalizeWorkspaceState(state), authority.taskId);
  if (!own.ownedFiles.length || !authority.workspacePath) return own;
  const root = physicalOwnershipPath(authority.workspacePath);
  const paths = new Map(own.ownedFiles.map(file => {
    const absolute = path.resolve(root, file);
    return [process.platform === 'win32' ? absolute.toLowerCase() : absolute, file];
  }));
  const conflicting = new Set<string>();
  for (const peer of workspaceClaims(db, config)) {
    for (const claim of peer.claims) {
      const file = paths.get(claim.absolute);
      if (file && claim.owner !== authority.taskId) conflicting.add(file);
    }
  }
  return { ownedFiles: own.ownedFiles, conflictingFiles: [...conflicting].sort() };
}

function reconcilePeerWorkspaceOwners(db: DatabaseSync, config: IntegrityConfig, workspace: { alias: string; path: string }, changed: string[] | null, opaque: readonly string[] = []): void {
  if (!Array.isArray(changed)) return;
  // Porcelain -z paths are relative to the Git worktree root even when the
  // authorized workspace is nested beneath it. Never interpret them as cwd paths.
  let observationRoot = physicalOwnershipPath(workspace.path);
  while (!fs.existsSync(path.join(observationRoot, '.git'))) {
    const parent = path.dirname(observationRoot);
    if (parent === observationRoot) return;
    observationRoot = parent;
  }
  const root = observationRoot;
  const key = (file: string) => {
    const absolute = path.resolve(root, file);
    return process.platform === 'win32' ? absolute.toLowerCase() : absolute;
  };
  const dirty = new Set(changed.map(key));
  const directories = opaque.map(key);
  for (const peer of workspaceClaims(db, config, workspace.alias)) {
    let updated = false;
    for (const claim of peer.claims) {
      if (!isPathInside(claim.absolute, root) || dirty.has(claim.absolute)
        || directories.some(directory => isPathInside(claim.absolute, directory))) continue;
      removeWorkspaceOwner(peer.state, claim.file, claim.owner);
      updated = true;
    }
    if (updated) writeWorkspaceRow(db, peer.alias, peer.state);
  }
}

function integrityDir(config: IntegrityConfig): string {
  return path.join(getStateDir(config), 'task-integrity');
}

function withIntegrityDatabase<TResult>(
  config: IntegrityConfig,
  operation: (db: DatabaseSync) => TResult,
  options: { transaction?: boolean; readonly?: boolean; timeoutMs?: number } = {}
): TResult {
  migrateLegacyIntegrity(config);
  return withStateDatabase(config, operation, {
    ...options,
    readonly: options.readonly === true || options.transaction !== true,
    timeoutMs: options.timeoutMs ?? INTEGRITY_SQLITE_TIMEOUT_MS
  }) as TResult;
}

async function withIntegrityTransactionRetry<TResult>(
  config: IntegrityConfig,
  operation: (db: DatabaseSync) => TResult,
  options: { signal?: AbortSignal } = {}
): Promise<TResult> {
  let lastError: unknown;
  for (let attempt = 0; attempt < INTEGRITY_SQLITE_RETRY_ATTEMPTS; attempt += 1) {
    options.signal?.throwIfAborted();
    try {
      return withIntegrityTransaction(config, operation);
    } catch (error) {
      lastError = error;
      if (!isSqliteBusyError(error) || attempt >= INTEGRITY_SQLITE_RETRY_ATTEMPTS - 1) throw error;
      try {
        await delay(INTEGRITY_SQLITE_RETRY_DELAY_MS * (attempt + 1), undefined, { signal: options.signal });
      } catch (delayError) {
        options.signal?.throwIfAborted();
        throw delayError;
      }
    }
  }
  throw lastError;
}

function isSqliteBusyError(error: unknown): boolean {
  let current = error as Record<string, any> | null;
  for (let depth = 0; current && depth < 4; depth += 1) {
    if (Number(current.errcode) === 5 || String(current.code || '') === 'SQLITE_BUSY') return true;
    current = current.cause && typeof current.cause === 'object' ? current.cause as Record<string, any> : null;
  }
  return false;
}

function withIntegrityTransaction<TResult>(config: IntegrityConfig, operation: (db: DatabaseSync) => TResult): TResult {
  return withIntegrityDatabase(config, operation, { transaction: true });
}

function migrateLegacyIntegrity(config: IntegrityConfig): void {
  const databaseKey = stateDatabasePath(config);
  if (migratedIntegrityDatabases.has(databaseKey)) return;
  const directory = integrityDir(config);
  withStateDatabase(config, (db: DatabaseSync) => {
    if (stateMetaValue(db, LEGACY_INTEGRITY_MIGRATION_KEY, '') === '1') return;
    importLegacyIntegrityDirectory(db, path.join(directory, 'tasks'), 'task');
    importLegacyIntegrityDirectory(db, path.join(directory, 'workspaces'), 'workspace');
    setStateMeta(db, LEGACY_INTEGRITY_MIGRATION_KEY, '1');
  }, { transaction: true, timeoutMs: INTEGRITY_SQLITE_TIMEOUT_MS });
  try { fs.rmSync(directory, { recursive: true, force: true }); } catch {}
  migratedIntegrityDatabases.add(databaseKey);
}

function importLegacyIntegrityDirectory(db: DatabaseSync, directory: string, kind: 'task' | 'workspace'): void {
  let entries: fs.Dirent[];
  try {
    entries = fs.readdirSync(directory, { withFileTypes: true });
  } catch (error) {
    const code = errorCode(error);
    if (code === 'ENOENT' || code === 'ENOTDIR') return;
    throw error;
  }
  for (const entry of entries) {
    if (!entry.isFile() || !entry.name.endsWith('.json')) continue;
    const file = path.join(directory, entry.name);
    const value = readJsonFile<Record<string, any>>(file, {
      backup: true,
      validate: item => Boolean(item && typeof item === 'object' && !Array.isArray(item))
    });
    if (!value) throw new Error(`Legacy task integrity record is unreadable: ${file}`);
    if (kind === 'task') {
      const taskId = clean(value.taskId);
      if (!taskId) throw new Error(`Legacy task integrity record has no taskId: ${file}`);
      writeTaskRow(db, taskId, value as IntegrityAuthority);
    } else {
      const workspace = clean(value.workspace);
      if (!workspace) throw new Error(`Legacy workspace integrity record has no workspace: ${file}`);
      writeWorkspaceRow(db, workspace, value as WorkspaceIntegrityState);
    }
  }
}

function readTaskRow(db: DatabaseSync, taskId: unknown): IntegrityAuthority | null {
  const row = db.prepare('SELECT payload FROM task_integrity_tasks WHERE task_id=?').get(clean(taskId)) as { payload?: unknown } | undefined;
  return parseIntegrityPayload(row?.payload, 'task') as IntegrityAuthority | null;
}

function readWorkspaceRow(db: DatabaseSync, workspaceAlias: unknown): WorkspaceIntegrityState | null {
  const row = db.prepare('SELECT payload FROM workspace_integrity WHERE workspace=?').get(clean(workspaceAlias)) as { payload?: unknown } | undefined;
  return parseIntegrityPayload(row?.payload, 'workspace') as WorkspaceIntegrityState | null;
}

function writeTaskRow(db: DatabaseSync, taskId: unknown, value: IntegrityAuthority): void {
  const id = clean(taskId);
  if (!id) throw new Error('Task integrity writes require a taskId.');
  db.prepare(`INSERT INTO task_integrity_tasks(task_id,updated_at_ms,payload) VALUES(?,?,?)
    ON CONFLICT(task_id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,payload=excluded.payload`)
    .run(id, integrityUpdatedAtMs(value), JSON.stringify(value));
}

function writeWorkspaceRow(db: DatabaseSync, workspaceAlias: unknown, value: WorkspaceIntegrityState): void {
  const workspace = clean(workspaceAlias);
  if (!workspace) throw new Error('Workspace integrity writes require a workspace.');
  db.prepare(`INSERT INTO workspace_integrity(workspace,updated_at_ms,payload) VALUES(?,?,?)
    ON CONFLICT(workspace) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,payload=excluded.payload`)
    .run(workspace, integrityUpdatedAtMs(value), JSON.stringify(value));
}

function parseIntegrityPayload(payload: unknown, kind: 'task' | 'workspace'): Record<string, any> | null {
  if (payload == null) return null;
  let value: unknown;
  try { value = JSON.parse(String(payload)) as unknown; }
  catch (error) { throw new TaskIntegrityError('TASK_INTEGRITY_STATE_INVALID', `Stored ${kind} integrity state is not valid JSON.`, { cause: error }); }
  if (!value || typeof value !== 'object' || Array.isArray(value) || Number((value as Record<string, any>).version || 0) !== STORE_VERSION) {
    throw new TaskIntegrityError('TASK_INTEGRITY_STATE_INVALID', `Stored ${kind} integrity state has an unsupported schema.`);
  }
  return value as Record<string, any>;
}

function integrityUpdatedAtMs(value: Record<string, any>): number {
  const timestamp = Date.parse(String(value?.updatedAt || ''));
  return Number.isFinite(timestamp) ? Math.floor(timestamp) : Date.now();
}

function normalizePath(value: unknown): string {
  return clean(value).replaceAll('\\', '/').replace(/^\.\//, '');
}

function clean(value: unknown): string {
  return String(value || '').trim();
}

function unique<T>(values: T[]): T[] {
  return [...new Set(values)];
}

function errorCode(error: unknown): string {
  return error && typeof error === 'object' && 'code' in error ? String(error.code || '') : '';
}

export {
  TaskIntegrityError,
  assertTaskWorkspaceRoot,
  bindDeferredWorkIntegrity,
  claimTaskChangedFiles,
  captureNativeMutationPaths,
  deliverableTaskOwnedFiles,
  readTaskIntegrity,
  readWorkspaceIntegrity,
  recordTaskIntegrityEvent,
  ensureTaskBaseline,
  releaseTaskChangedFiles,
  taskCommitOwnership,
  taskOwnedChangedFiles
};

export type { IntegrityAuthority, IntegrityConfig, IntegrityEvent, IntegrityProjection, OwnershipProjection, WorkspaceIntegrityState };

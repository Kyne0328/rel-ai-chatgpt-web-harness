// Hierarchical workspace/task reader-writer queue.
//
// Normal task-scoped tool calls share a workspace-level read barrier and then
// acquire a task-local reader/writer lane. This keeps ordinary calls within one
// logical task ordered while allowing independent ChatGPT sessions/tasks to work
// in the same workspace concurrently. Source mutations use a separate workspace
// mutation lane and may opt out of the task lane so long edits/commands remain
// mutually exclusive without preventing safe reads or control-plane work in the
// same task. Repository-global operations acquire the workspace barrier as a
// writer, so commit, push, reset, restore, tidy, and worktree changes remain
// exclusive across every task.
//
// Both levels are FIFO-fair: a waiting writer blocks later readers, preventing
// workspace-global maintenance and task-local writes from starving. Waiting calls
// are abort-aware so a disconnected MCP request never remains queued until an
// unrelated operation eventually releases its lock.

import * as fs from 'node:fs';
import * as path from 'node:path';
import { AsyncLocalStorage } from 'node:async_hooks';
import { createWorkspaceQueueState } from './workspaceQueueState.js';

const queueOwnerContext = new AsyncLocalStorage();
const outerWorkspaceOwnership = new AsyncLocalStorage();

function withOuterWorkspaceOwnership(workspace, operation) {
  const held = new Map(outerWorkspaceOwnership.getStore() || []);
  const lease = { phase: 'active', waiting: new AbortController(), entered: new Set() };
  held.set(workspaceIdentity(workspace), lease);
  return outerWorkspaceOwnership.run(held, async () => {
    try {
      return await operation();
    } finally {
      lease.phase = 'draining';
      // Detached nested calls may already be queued under our workspace
      // barrier. Revoke pending admission, and hold the barrier until any
      // already-entered mutation actually settles.
      lease.waiting.abort(new Error('The owning workspace turn ended before execution.'));
      if (lease.entered.size) await Promise.allSettled(lease.entered);
      lease.phase = 'closed';
    }
  });
}
const admission = createWorkspaceQueueState();
let admissionFailed = false;
// These entries hold host callbacks and their redacted diagnostic metadata.
// Only the selected admission engine decides which ticket holds a turn.
const laneCallbacks = new Map();
let lastLane = 0;
const MAX_ID = 0x7fff_ffff;
const nextId = value => (value % MAX_ID) + 1;
const mutationBlocks = new Map();
const workspaceIdentities = new Map();
const mutationBlockListeners = new Set();
const mutationBlockControllers = new Map();

const READ = 'read';
const WRITE = 'write';
const TASK_SCOPE = 'task';
const MUTATION_SCOPE = 'mutation';
const PATH_SCOPE = 'paths';
const WORKSPACE_SCOPE = 'workspace';

function admissionUnavailable() {
  return Object.assign(new Error('Workspace queue admission is unavailable.'), {
    code: 'WORKSPACE_QUEUE_UNAVAILABLE', executed: false, retryable: !admissionFailed
  });
}

function poisonAdmission() {
  admissionFailed = true;
  // The owner may have changed state before a fault. Never invoke it again or
  // resume admission; only already-entered effects retain host drain custody.
  for (const [key, state] of laneCallbacks) {
    for (const [ticket, entry] of state.callbacks) {
      if (entry.phase === 'entered') continue;
      state.callbacks.delete(ticket);
      entry.reject(admissionUnavailable());
    }
    deleteIdleLock(key, state);
  }
  return admissionUnavailable();
}

function requireAdmission() {
  if (admissionFailed) throw admissionUnavailable();
}

function receipt(ok) {
  if (!ok) throw poisonAdmission();
}

function ownerCall(method, ...args) {
  requireAdmission();
  try { return admission[method](...args); }
  catch { throw poisonAdmission(); }
}

function ownerFlag(method, ...args) {
  const flag = ownerCall(method, ...args);
  receipt(flag === 0 || flag === 1 || flag === false || flag === true);
  return Boolean(flag);
}

function ownerInt(method, state, low, high, ...args) {
  const number = ownerCall(method, state.lane, ...args);
  receipt(Number.isSafeInteger(number) && low <= number && number <= high);
  return number;
}

function waitingTicket(state, index) {
  const ticket = ownerInt('waiting', state, 1, MAX_ID, index);
  receipt(state.callbacks.get(ticket)?.phase === 'waiting');
  return ticket;
}

function lockStateFor(key) {
  requireAdmission();
  let state = laneCallbacks.get(key);
  if (!state) {
    if (lastLane === MAX_ID) {
      if (laneCallbacks.size) throw admissionUnavailable();
      lastLane = 0;
    }
    const lane = ++lastLane;
    state = {
      lane, callbacks: new Map(), lastTicket: 0,
      get pending() { return ownerInt('pending', this, 0, this.callbacks.size); },
      get writer() {
        const ticket = ownerInt('writer', this, 0, MAX_ID);
        if (ticket) {
          const entry = this.callbacks.get(ticket);
          receipt(entry?.mode === WRITE && entry.phase !== 'waiting');
        }
        return ticket;
      },
      get activeWriterOwner() { return this.callbacks.get(this.writer)?.owner; }
    };
    laneCallbacks.set(key, state);
  }
  return state;
}

function advance(state) {
  for (;;) {
    // Check the returned ticket against the owner's previous FIFO head and
    // our live callback for that lane, not solely against an allocated ID.
    const pending = state.pending;
    const head = pending ? waitingTicket(state, 0) : 0;
    const now = Date.now();
    const selected = ownerInt('advance', state, -MAX_ID, MAX_ID, now);
    receipt(state.pending === pending - Number(selected !== 0));
    if (!selected) break;
    receipt(Math.abs(selected) === head);
    const entry = state.callbacks.get(head);
    // Timers may be delayed; the owner checks expiry before granting a turn.
    const expired = entry.deadline > 0 && now >= entry.deadline;
    receipt(expired === (selected < 0));
    if (expired) {
      entry.timeout(() => state.callbacks.delete(head));
      continue;
    }
    entry.phase = 'reserved';
    const writer = state.writer;
    receipt(writer === (entry.mode === WRITE ? selected : 0));
    entry.admit();
    if (writer) break;
  }
}

function acquire(state, mode, signal, deadlineAtMs = 0, owner = null, reportedTimeoutMs = 0, onQueueState = null) {
  throwIfAborted(signal);
  const queuedAt = Date.now();
  let ticket;
  do {
    ticket = state.lastTicket = nextId(state.lastTicket);
  } while (state.callbacks.has(ticket));
  return new Promise((resolve, reject) => {
    let timer = null;
    const cleanupWait = () => {
      if (timer) clearTimeout(timer);
      timer = null;
      signal?.removeEventListener?.('abort', onAbort);
    };
    const entry = {
      mode,
      phase: 'waiting',
      deadline: deadlineAtMs,
      owner: owner && typeof owner === 'object' ? { ...owner } : null,
      onQueueState,
      lastQueueState: '',
      reject: error => {
        cleanupWait();
        reject(error);
      },
      timeout: removeCallback => {
        // Keep the callback reachable until any diagnostic owner read succeeds.
        const error = workspaceOperationQueueTimeoutError(reportedTimeoutMs, state, entry.owner);
        removeCallback();
        entry.reject(error);
      },
      admit: () => {
        cleanupWait();
        resolve({ ticket, waitMs: Date.now() - queuedAt });
      }
    };
    const removeCallback = () => state.callbacks.delete(ticket);
    const settleWaitEvent = error => {
      if (entry.phase !== 'waiting' || state.callbacks.get(ticket) !== entry) return;
      try {
        receipt(ownerFlag('remove', state.lane, ticket));
        if (error) {
          removeCallback();
          entry.reject(error);
        } else {
          entry.timeout(removeCallback);
        }
        advance(state);
        notifyQueueStates(state);
      } catch (fault) {
        // An owner fault already rejected every pending effect. In particular,
        // never let it escape an AbortSignal handler or timer callback.
        if (!admissionFailed) throw fault;
      }
    };
    const onAbort = () => settleWaitEvent(workspaceOperationAbortError(signal));
    if (!ownerFlag('enqueue', state.lane, ticket, Number(mode === WRITE), deadlineAtMs)) {
      reject(admissionUnavailable());
      return;
    }
    state.callbacks.set(ticket, entry);
    signal?.addEventListener?.('abort', onAbort, { once: true });
    if (deadlineAtMs > 0) {
      timer = setTimeout(() => settleWaitEvent(null), Math.max(1, deadlineAtMs - Date.now()));
    }
    advance(state);
    notifyQueueStates(state);
  });
}

function notifyQueueStates(state) {
  let precedingWriter = null;
  const activeWriterOwner = state.activeWriterOwner;
  const activeReaderCount = ownerInt('readers', state, 0, state.callbacks.size);
  // Resolve the whole snapshot before invoking an observer which can itself
  // enqueue or cancel work. Observers never acquire authority.
  const observations = [], seen = new Set();
  for (let index = 0, pending = state.pending; index < pending; index += 1) {
    const ticket = waitingTicket(state, index);
    receipt(!seen.has(ticket));
    seen.add(ticket);
    const entry = state.callbacks.get(ticket);
    const owner = activeWriterOwner || precedingWriter?.owner;
    if (!precedingWriter && entry.mode === WRITE) precedingWriter = entry;
    if (typeof entry.onQueueState !== 'function') continue;
    observations.push({ ticket, entry, details: {
      queuePosition: index + 1,
      blocking: disclosedQueueOwner(owner, entry.owner),
      activeReaderCount
    } });
  }
  for (const { ticket, entry, details } of observations) {
    if (state.callbacks.get(ticket) !== entry) continue;
    const signature = JSON.stringify(details);
    if (signature === entry.lastQueueState) continue;
    entry.lastQueueState = signature;
    try { entry.onQueueState(details); } catch { /* Diagnostics cannot strand a queue. */ }
  }
}

function deleteIdleLock(key, state) {
  if (!state.callbacks.size && laneCallbacks.get(key) === state) laneCallbacks.delete(key);
}

function release(key, state, ticket) {
  if (!state.callbacks.has(ticket)) return; // Already discarded by poison before effect.
  try {
    if (!admissionFailed) receipt(ownerFlag('release', state.lane, ticket));
    state.callbacks.delete(ticket);
    if (!admissionFailed) {
      advance(state);
      notifyQueueStates(state);
    }
  } catch (fault) {
    // The actual callback already settled. Its outcome must not be replaced
    // by a misleading "not executed" error or trigger another native release.
    if (!admissionFailed) throw fault;
    state.callbacks.delete(ticket);
  } finally {
    deleteIdleLock(key, state);
  }
}

async function withLock(key, mode, operation, signal, deadlineAtMs = 0, owner = null, reportedTimeoutMs = 0, onQueueState = null) {
  const state = lockStateFor(key);
  let permit;
  try {
    permit = await acquire(state, mode, signal, deadlineAtMs, owner, reportedTimeoutMs, onQueueState);
  } catch (error) {
    deleteIdleLock(key, state);
    throw error;
  }
  try {
    // A callback resolved before a subsequent owner fault is only reserved.
    // Check the permanent fault latch before it can start any effect.
    requireAdmission();
    const entry = state.callbacks.get(permit.ticket);
    receipt(entry?.phase === 'reserved');
    throwIfAborted(signal);
    if (deadlineAtMs > 0 && Date.now() >= deadlineAtMs) {
      throw workspaceOperationQueueTimeoutError(reportedTimeoutMs);
    }
    entry.phase = 'entered';
    return await queueOwnerContext.run(owner, () => operation(permit.waitMs, state));
  } finally {
    release(key, state, permit.ticket);
  }
}

function workspaceIdentity(workspace) {
  return workspaceIdentities.get(String(workspace || '').trim()) || String(workspace || '').trim();
}

function canonicalPath(value) {
  let resolved;
  try { resolved = fs.realpathSync.native(path.resolve(value)); }
  catch (error) {
    if (!['ENOENT', 'ENOTDIR'].includes(error?.code)) throw error;
    resolved = path.resolve(value);
  }
  return process.platform === 'win32' ? resolved.toLowerCase() : resolved;
}

function readSmallMetadata(file) {
  const stat = fs.statSync(file);
  if (!stat.isFile() || stat.size > 8192) throw new Error('Git identity metadata is not a bounded regular file.');
  const descriptor = fs.openSync(file, 'r');
  try {
    const bytes = Buffer.alloc(8193);
    const count = fs.readSync(descriptor, bytes, 0, bytes.length, 0);
    if (count > 8192) throw new Error('Git identity metadata exceeded its byte limit.');
    return bytes.subarray(0, count).toString('utf8').trim();
  } finally { fs.closeSync(descriptor); }
}

function canonicalWorkspaceAuthority(directory) {
  const physical = canonicalPath(directory);
  let current = physical;
  for (;;) {
    const marker = path.join(current, '.git');
    let stat;
    try { stat = fs.statSync(marker); }
    catch (error) {
      if (!['ENOENT', 'ENOTDIR'].includes(error?.code)) throw error;
    }
    if (stat) {
      let admin = marker;
      if (stat.isFile()) {
        const match = /^gitdir:\s+(.+)$/u.exec(readSmallMetadata(marker));
        if (!match) throw new Error('Cannot establish Git worktree identity.');
        admin = path.resolve(current, match[1]);
      } else if (!stat.isDirectory()) throw new Error('Cannot establish Git directory identity.');
      let common = admin;
      try { common = path.resolve(admin, readSmallMetadata(path.join(admin, 'commondir'))); }
      catch (error) { if (error?.code !== 'ENOENT') throw error; }
      return 'repo:' + canonicalPath(common);
    }
    const parent = path.dirname(current);
    if (parent === current) return 'path:' + physical;
    current = parent;
  }
}

// Bind before admission. Aliases remain the public label, while queue and
// quarantine authority use one physical repository identity (including worktrees).
function bindWorkspaceOperationIdentity(workspaceAlias, directory) {
  const alias = String(workspaceAlias || '').trim();
  if (!alias || !directory) return;
  const identity = canonicalWorkspaceAuthority(directory);
  const previous = workspaceIdentity(alias);
  if (previous === identity) return;
  if ([...laneCallbacks.keys()].some(key => key === 'workspace:' + previous || key.startsWith('workspace:' + previous + ':'))) {
    throw Object.assign(new Error('Workspace identity changed while operations were active. Retry after they settle.'), { code: 'WORKSPACE_IDENTITY_BUSY', retryable: true });
  }
  const block = mutationBlocks.get(previous);
  workspaceIdentities.set(alias, identity);
  if (previous === alias && block && !mutationBlocks.has(identity)) mutationBlocks.set(identity, block);
  for (const listener of mutationBlockListeners) {
    try { listener({ alias, mutationBlock: workspaceMutationBlockSummary(alias) }); } catch {}
  }
}

function workspaceOperationAliases(workspaceAlias) {
  const alias = String(workspaceAlias || '').trim();
  const identity = workspaceIdentity(alias);
  return [...new Set([alias, ...[...workspaceIdentities].filter(([, value]) => value === identity).map(([key]) => key)])];
}

function workspaceKey(workspace) {
  return `workspace:${workspaceIdentity(workspace)}`;
}

function taskKey(workspace, taskId) {
  return `workspace:${workspaceIdentity(workspace)}:task:${taskId}`;
}

function mutationKey(workspace) {
  return `workspace:${workspaceIdentity(workspace)}:mutation`;
}

function pathMutationKey(workspace, file) {
  return `workspace:${workspaceIdentity(workspace)}:path:${file}`;
}

function notifyWait(options, waitMs, details) {
  if (typeof options.onWait !== 'function') return;
  try {
    options.onWait(waitMs, details);
  } catch {
    // Observability must never strand an acquired lock or fail the operation.
  }
}

function workspaceOperationAbortError(signal) {
  const reason = signal?.reason;
  if (reason?.code === 'WORKSPACE_MUTATION_BLOCKED') return reason;
  const message = reason instanceof Error && reason.message
    ? reason.message
    : 'Workspace operation was cancelled before execution.';
  const error = new Error(message, reason instanceof Error ? { cause: reason } : undefined);
  error.name = 'AbortError';
  error.code = 'WORKSPACE_OPERATION_ABORTED';
  error.executed = false;
  error.retryable = true;
  return error;
}

// A shared workspace lock does not grant access to another principal's task.
// Unattributed callers receive only generic queue diagnostics.
function disclosedQueueOwner(owner, requester) {
  const principal = String(requester?.principalFingerprint || '');
  if (!principal || principal !== String(owner?.principalFingerprint || '')) return {};
  return {
    owner: owner.operation || '', operationId: owner.operationId || '', taskId: owner.taskId || '',
    ...(owner.startedAt ? { startedAt: owner.startedAt } : {})
  };
}

function workspaceOperationQueueTimeoutError(timeoutMs, state = {}, requester = null) {
  const disclosed = disclosedQueueOwner(state.activeWriterOwner, requester);
  const blocker = { ...disclosed, operation: disclosed.owner };
  const blockerLabel = blocker?.operation ? ` Blocked by ${blocker.operation}${blocker.taskId ? ` in task ${blocker.taskId}` : ''}.` : '';
  const error = new Error(`Workspace operation queue wait exceeded ${timeoutMs}ms.${blockerLabel} The waiting operation was not started; retry after the blocker finishes or stop it.`);
  error.code = 'WORKSPACE_OPERATION_QUEUE_TIMEOUT';
  error.executed = false;
  error.retryable = true;
  error.queueTimeoutMs = timeoutMs;
  if (blocker?.taskId) error.blockingTaskId = String(blocker.taskId);
  if (blocker?.operationId) error.blockingOperationId = String(blocker.operationId);
  if (blocker?.operation) error.blockingOperation = String(blocker.operation);
  if (blocker?.startedAt) error.blockingStartedAt = blocker.startedAt;
  return error;
}

function workspaceMutationBlockedError(workspace, block) {
  const detail = String(block?.reason || 'Rel.AI could not confirm that a previous mutating process stopped.');
  const error = new Error(`Workspace '${workspace}' mutations are blocked for safety: ${detail} Rel.AI will retry execution inspection automatically; inspect the retained operation rather than rerunning it.`);
  error.code = 'WORKSPACE_MUTATION_BLOCKED';
  error.retryable = false;
  error.blockedAt = block?.blockedAt || null;
  return error;
}

function throwIfWorkspaceMutationBlocked(workspace) {
  const block = mutationBlocks.get(workspaceIdentity(workspace));
  if (block) throw workspaceMutationBlockedError(workspace, block);
}

function mutationBlockControllerFor(workspace) {
  workspace = workspaceIdentity(workspace);
  let controller = mutationBlockControllers.get(workspace);
  if (!controller) {
    controller = new AbortController();
    mutationBlockControllers.set(workspace, controller);
  }
  return controller;
}

function mutationQueueSignal(workspace, callerSignal) {
  const blockSignal = mutationBlockControllerFor(workspace).signal;
  if (!callerSignal) return blockSignal;
  if (typeof AbortSignal.any === 'function') return AbortSignal.any([callerSignal, blockSignal]);
  const controller = new AbortController();
  const forward = signal => {
    if (!controller.signal.aborted) controller.abort(signal.reason);
  };
  if (callerSignal.aborted) forward(callerSignal);
  else callerSignal.addEventListener('abort', () => forward(callerSignal), { once: true });
  if (blockSignal.aborted) forward(blockSignal);
  else blockSignal.addEventListener('abort', () => forward(blockSignal), { once: true });
  return controller.signal;
}

function blockWorkspaceMutations(workspaceAlias, reason) {
  const workspace = String(workspaceAlias || '').trim();
  if (!workspace) return null;
  const existing = mutationBlocks.get(workspaceIdentity(workspace));
  if (existing) return { created: false, blockedAt: existing.blockedAt };
  const block = {
    reason: reason instanceof Error ? reason.message : String(reason || 'Previous mutation termination was not confirmed.'),
    blockedAt: new Date().toISOString(),
    token: Symbol('mutation-quarantine-owner')
  };
  mutationBlocks.set(workspaceIdentity(workspace), block);
  for (const alias of workspaceOperationAliases(workspace)) {
    for (const listener of mutationBlockListeners) {
      try { listener({ alias, mutationBlock: workspaceMutationBlockSummary(alias) }); } catch { /* Projection cannot change enforcement. */ }
    }
  }
  const controller = mutationBlockControllerFor(workspace);
  if (!controller.signal.aborted) controller.abort(workspaceMutationBlockedError(workspace, block));
  return { ...block, created: true };
}

function updateOwnedWorkspaceMutationBlock(workspaceAlias, token, reason) {
  const block = mutationBlocks.get(workspaceIdentity(workspaceAlias));
  if (!block || block.token !== token || block.reason === reason) return false;
  block.reason = String(reason);
  for (const alias of workspaceOperationAliases(workspaceAlias)) {
    for (const listener of mutationBlockListeners) {
      try { listener({ alias, mutationBlock: workspaceMutationBlockSummary(alias) }); } catch {}
    }
  }
  return true;
}

// A completed operation may release only the quarantine it created. Previously
// rejected queued mutations stay rejected; new requests receive a fresh signal.
function clearOwnedWorkspaceMutationBlock(workspaceAlias, token) {
  const identity = workspaceIdentity(workspaceAlias);
  const block = mutationBlocks.get(identity);
  if (!token || !block || block.token !== token) return false;
  for (const [key, candidate] of mutationBlocks) {
    if (candidate === block) mutationBlocks.delete(key);
  }
  mutationBlockControllers.delete(identity);
  for (const alias of workspaceOperationAliases(workspaceAlias)) {
    for (const listener of mutationBlockListeners) {
      try { listener({ alias, mutationBlock: workspaceMutationBlockSummary(alias) }); } catch {}
    }
  }
  return true;
}

// Never expose raw termination errors, command lines, or another task's owner.
// The queue remains the sole authority; reading this projection cannot clear it.
function workspaceMutationBlockSummary(workspaceAlias, workspacePath = '') {
  const alias = String(workspaceAlias || '').trim();
  const identity = workspacePath ? canonicalWorkspaceAuthority(workspacePath) : workspaceIdentity(alias);
  const block = mutationBlocks.get(identity)
    || (workspacePath && !workspaceIdentities.has(alias) ? mutationBlocks.get(alias) : null);
  return block ? {
    blocked: true,
    code: 'WORKSPACE_MUTATION_BLOCKED',
    blockedAt: block.blockedAt,
    terminationCertainty: 'unknown',
    message: 'A previous mutating process may still be running. Project changes are blocked until its termination is confirmed and safe recovery is completed.'
  } : null;
}

function onWorkspaceMutationBlockChange(listener) {
  if (typeof listener !== 'function') return () => {};
  mutationBlockListeners.add(listener);
  return () => mutationBlockListeners.delete(listener);
}

function throwIfAborted(signal) {
  if (signal?.aborted) throw workspaceOperationAbortError(signal);
}

/**
 * Run `operation` under hierarchical workspace/task locking.
 *
 * Task scope is the default when `taskId` is present. Calls in different tasks may
 * overlap, while calls in the same task retain reader/writer ordering. Workspace
 * scope is reserved for repository-global operations that must exclude every task.
 * Calls without a task identity retain the original workspace-level behavior.
 */
async function runWorkspaceOperation(workspaceAlias, operation, options = {}) {
  const workspace = String(workspaceAlias || '').trim();
  if (!workspace) {
    throwIfAborted(options.signal);
    return operation();
  }

  const queueTimeoutMs = Number.isFinite(Number(options.queueTimeoutMs)) && Number(options.queueTimeoutMs) > 0
    ? Math.floor(Number(options.queueTimeoutMs))
    : 0;
  const queueDeadline = queueTimeoutMs > 0 ? Date.now() + queueTimeoutMs : 0;
  const mode = options.mode === READ ? READ : WRITE;
  const taskId = String(options.taskId || '').trim();
  const requestedScope = String(options.scope || '');
  const scope = !taskId
    ? WORKSPACE_SCOPE
    : requestedScope === WORKSPACE_SCOPE
      ? WORKSPACE_SCOPE
      : requestedScope === MUTATION_SCOPE
        ? MUTATION_SCOPE
        : requestedScope === PATH_SCOPE
          ? Array.isArray(options.pathKeys) && options.pathKeys.length ? PATH_SCOPE : MUTATION_SCOPE
          : TASK_SCOPE;
  const outerKey = workspaceKey(workspace);

  if (scope === WORKSPACE_SCOPE) {
    if (mode === WRITE) throwIfWorkspaceMutationBlocked(workspace);
    const signal = mode === WRITE ? mutationQueueSignal(workspace, options.signal) : options.signal;
    return withLock(outerKey, mode, async (waitMs, state) => {
      if (mode === WRITE) throwIfWorkspaceMutationBlocked(workspace);
      notifyWait(options, waitMs, {
        workspace,
        taskId,
        scope,
        mode,
        queued: state.pending
      });
      return withOuterWorkspaceOwnership(workspace, operation);
    }, signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState);
  }

  if (scope === PATH_SCOPE) {
    throwIfWorkspaceMutationBlocked(workspace);
    const signal = mutationQueueSignal(workspace, options.signal);
    const paths = [...new Set(options.pathKeys.map(String))].sort();
    return withLock(outerKey, READ, (workspaceWaitMs, workspaceState) => withOuterWorkspaceOwnership(workspace, () =>
      withLock(taskKey(workspace, taskId), WRITE, (taskWaitMs, taskState) =>
        withLock(mutationKey(workspace), READ, (mutationWaitMs, mutationState) => {
          let totalWait = workspaceWaitMs + taskWaitMs + mutationWaitMs;
          const enterPath = index => index === paths.length
            ? (notifyWait(options, totalWait, { workspace, taskId, scope, mode: WRITE,
                queued: workspaceState.pending + taskState.pending + mutationState.pending }), operation())
            : withLock(
            pathMutationKey(workspace, paths[index]), WRITE,
            waitMs => { totalWait += waitMs; return enterPath(index + 1); },
            signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState);
          return enterPath(0);
        }, signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState),
        signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState)),
      signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState);
  }

  if (scope === MUTATION_SCOPE) {
    throwIfWorkspaceMutationBlocked(workspace);
    const signal = mutationQueueSignal(workspace, options.signal);
    return withLock(outerKey, READ, async (workspaceWaitMs, workspaceState) => withOuterWorkspaceOwnership(workspace, async () => {
      const enterMutationLane = (taskWaitMs = 0, taskState = null) => withLock(mutationKey(workspace), WRITE, async (mutationWaitMs, mutationState) => {
        throwIfWorkspaceMutationBlocked(workspace);
        const waitMs = workspaceWaitMs + taskWaitMs + mutationWaitMs;
        notifyWait(options, waitMs, {
          workspace,
          taskId,
          scope,
          mode,
          queued: workspaceState.pending + (taskState?.pending || 0) + mutationState.pending
        });
        return operation();
      }, signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState);

      if (options.bypassTaskLane === true) return enterMutationLane();
      const laneKey = taskKey(workspace, taskId);
      return withLock(laneKey, mode, (taskWaitMs, taskState) => enterMutationLane(taskWaitMs, taskState),
        signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState);
    }), signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState);
  }

  return withLock(outerKey, READ, async (workspaceWaitMs, workspaceState) => withOuterWorkspaceOwnership(workspace, async () => {
    const laneKey = taskKey(workspace, taskId);
    return withLock(laneKey, mode, async (taskWaitMs, taskState) => {
      const waitMs = workspaceWaitMs + taskWaitMs;
      notifyWait(options, waitMs, {
        workspace,
        taskId,
        scope,
        mode,
        queued: workspaceState.pending + taskState.pending
      });
      return operation();
    }, options.signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState);
  }), options.signal, queueDeadline, options.owner, queueTimeoutMs, options.onQueueState);
}

function runWorkspaceMutationBoundary(workspaceAlias, operation, options = {}) {
  const workspace = String(workspaceAlias || '').trim();
  if (!workspace) {
    throwIfAborted(options.signal);
    return operation();
  }
  // Standalone completion must own the outer workspace reader barrier too.
  // Nested validation already holds that barrier, so reacquiring it here can
  // deadlock behind a waiting repository-wide writer.
  const lease = outerWorkspaceOwnership.getStore()?.get(workspaceIdentity(workspace));
  if (!lease || lease.phase === 'closed') {
    return runWorkspaceOperation(workspace, operation, {
      ...options, mode: WRITE, scope: MUTATION_SCOPE,
      taskId: String(options.taskId || 'standalone-mutation-boundary'),
      bypassTaskLane: true
    });
  }
  // Do not enter or enqueue a new borrowed mutation behind the barrier
  // that this same outer turn is now draining.
  if (lease.phase === 'draining') return Promise.reject(workspaceOperationAbortError(lease.waiting.signal));
  const queueTimeoutMs = Number.isFinite(Number(options.queueTimeoutMs)) && Number(options.queueTimeoutMs) > 0
    ? Math.floor(Number(options.queueTimeoutMs))
    : 0;
  const queueDeadline = queueTimeoutMs > 0 ? Date.now() + queueTimeoutMs : 0;
  throwIfWorkspaceMutationBlocked(workspace);
  const signal = mutationQueueSignal(workspace, options.signal);
  // Validation may enter this narrower boundary from an already-owned task lane.
  const owner = options.owner || queueOwnerContext.getStore() || null;
  // This signal gates admission only. A started operation must settle under
  // the parent barrier rather than losing ownership on cancellation.
  const admissionSignal = AbortSignal.any([signal, lease.waiting.signal]);
  const turn = withLock(mutationKey(workspace), WRITE, async (waitMs, state) => {
    throwIfWorkspaceMutationBlocked(workspace);
    lease.entered.add(turn);
    notifyWait(options, waitMs, {
      workspace,
      taskId: String(options.taskId || '').trim(),
      scope: MUTATION_SCOPE,
      mode: WRITE,
      queued: state.pending
    });
    return operation();
  }, admissionSignal, queueDeadline, owner, queueTimeoutMs, options.onQueueState);
  const settled = () => { lease.entered.delete(turn); };
  void turn.then(settled, settled);
  return turn;
}

function pendingWorkspaceOperations() {
  return laneCallbacks.size;
}

export { canonicalWorkspaceAuthority, bindWorkspaceOperationIdentity, workspaceOperationAliases, blockWorkspaceMutations, updateOwnedWorkspaceMutationBlock, clearOwnedWorkspaceMutationBlock, workspaceMutationBlockSummary, onWorkspaceMutationBlockChange, runWorkspaceMutationBoundary, runWorkspaceOperation, pendingWorkspaceOperations };

// Unselected roles only. The Linux installed role replaces this entire
// module, including the detached helper path, with a refusal-only stub.
import { randomBytes } from 'node:crypto';
import { isTerminalProcessStatus, normalizeProcessLifecycleStatus } from '../runtimeLifecycle.js';

const PROCESS_PHASES = new Set(['starting', 'running', 'stopping', 'orphaned', 'exited', 'stopped', 'failed']);
const PROCESS_ACTIVE_PHASES = new Set(['starting', 'running', 'stopping', 'orphaned']);

// Bound the complete admitted snapshot, never take a host-side first page.
const NATIVE_PROCESS_LIST_MAX_ROWS = 512;
const NATIVE_PROCESS_LIST_OPTIONS = new Set(['workspace', 'status', 'limit', 'activeOnly']);

function nativeProcessListOptions(config, args, context) {
  // Work-derived workspaces, dashboard internals, terminal views and log
  // tails select through the in-process projector instead of crossing
  // the detached helper's deliberately narrower custody boundary.
  if (context.internal || context.workspaceOverride || context.taskId || args.work_id || args.taskId
    || typeof args.workspace !== 'string' || !Object.hasOwn(config.workspaces || {}, args.workspace)
    || !Object.keys(args).every(key => NATIVE_PROCESS_LIST_OPTIONS.has(key))
    || (args.activeOnly !== undefined && args.activeOnly !== true)) return null;
  const status = normalizeProcessLifecycleStatus(args.status);
  if (args.status !== undefined && (!status || status !== args.status || isTerminalProcessStatus(status))) return null;
  const limit = args.limit ?? 100;
  if (typeof limit !== 'number' || !Number.isSafeInteger(limit) || limit < 1 || limit > 500) return null;
  return { status: status || null, limit };
}

function nativeProcessTimestamp(value) {
  if (typeof value !== 'string' || value.length !== 24) return null;
  const ms = Date.parse(value);
  return Number.isSafeInteger(ms) && ms >= 0 && new Date(ms).toISOString() === value ? ms : null;
}

export async function legacyProcessList(config, args, context, manager, host) {
  const {admittedProcessListRecords, buildProcessList, processSnapshot} = manager;
  const records = admittedProcessListRecords(config, args, context);
  const options = nativeProcessListOptions(config, args, context);
  if (!options || records.length > NATIVE_PROCESS_LIST_MAX_ROWS || !host.available(config, context)) {
    return buildProcessList(records, args);
  }
  const observedMs = Date.now();
  const rows = [];
  for (const record of records) {
    const startedMs = nativeProcessTimestamp(record.startedAt);
    const endedMs = record.endedAt ? nativeProcessTimestamp(record.endedAt) : null;
    if (!record.status || normalizeProcessLifecycleStatus(record.status) !== record.status
      || startedMs === null || startedMs > observedMs || (record.endedAt && endedMs === null)
      || (endedMs !== null && (!isTerminalProcessStatus(record.status) || endedMs < startedMs || endedMs > observedMs))
      || !record.environmentKeys.every(key => typeof key === 'string')) {
      return buildProcessList(records, args);
    }
    rows.push({ phase: record.status, startedMs, endedMs });
  }
  // Capture every authorized DTO while the records are still synchronous.
  // No PID, path, process name, principal, log, or caller input is a row field.
  const snapshots = records.map(record => {
    const item = processSnapshot(record);
    item.environmentKeys = [...item.environmentKeys];
    Object.freeze(item.environmentKeys);
    return Object.freeze(item);
  });
  Object.freeze(snapshots);
  const positions = await projectNativeProcessList(rows, options, config, context, host);
  if (!Array.isArray(positions) || positions.length > options.limit || new Set(positions).size !== positions.length
    || !positions.every(index => Number.isSafeInteger(index) && index >= 0 && index < snapshots.length)) {
    throw new Error('Native process list unavailable.');
  }
  return manager.createManagedProcessList(positions.map(index => {
    const snapshot = snapshots[index];
    if (!snapshot) throw new Error('Native process list unavailable.');
    return snapshot;
  }));
}

// The process owner admits and captures the snapshot before calling this.
// Per-request scope keys correlate that snapshot; they are not credentials.
async function projectNativeProcessList(rows, { status, limit }, config, context, host) {
  const {MAX_MS, MAX_REPLAY_BYTES, VERSION, exactFields, assertLive, verifyPackagedHelper, runHelper} = host;
  const unavailable = () => Error('Native process list unavailable.');
  const observedMs = Date.now();
  const requestedDeadline = Number(context?.deadlineAtMs) || 0;
  const expiresMs = Math.min(observedMs + MAX_MS, requestedDeadline > 0 ? requestedDeadline : Infinity);
  const goodTime = value => Number.isSafeInteger(value) && value >= 0 && value <= observedMs;
  const phase = status || null;
  if (!host.available(config, context) || !host.capacity() || expiresMs <= observedMs
    || !Number.isSafeInteger(limit) || limit < 1 || limit > 500
    || (phase !== null && !PROCESS_ACTIVE_PHASES.has(phase))
    || !Array.isArray(rows) || rows.length > NATIVE_PROCESS_LIST_MAX_ROWS
    || rows.some(row => !exactFields(row, ['phase', 'startedMs', 'endedMs'])
      || !PROCESS_PHASES.has(row.phase) || !goodTime(row.startedMs)
      || (row.endedMs !== null && (!goodTime(row.endedMs) || row.endedMs < row.startedMs
        || PROCESS_ACTIVE_PHASES.has(row.phase))))) throw unavailable();
  const scope = { ownerKey: randomBytes(32).toString('hex'), workspaceKey: randomBytes(32).toString('hex') };
  let helper, response;
  host.enter();
  try {
    assertLive(context);
    helper = await verifyPackagedHelper(config);
    const nowMs = Date.now();
    if (nowMs < observedMs || nowMs >= expiresMs) throw unavailable();
    const body = Buffer.from(JSON.stringify({
      admittedScope: scope, nowMs,
      selection: { phase, includeTerminal:false, terminalOnly:false, limit },
      observation: { state:'observed', scope, observedMs, expiresMs, rows }
    }));
    if (body.length === 0 || body.length > MAX_REPLAY_BYTES) throw unavailable();
    response = await runHelper(helper, null, { version: VERSION, mode:'processList', bodyBytes:body.length },
      context.signal, expiresMs, body);
    assertLive(context);
    const finishedMs = Date.now();
    if (finishedMs < observedMs || finishedMs >= expiresMs) throw unavailable();
  } catch {
    throw unavailable();
  } finally {
    if (helper) await Promise.allSettled([helper.close()]);
    host.leave();
  }
  const receipt = response?.receipt;
  if (!exactFields(response, ['version', 'mode', 'receipt']) || response.version !== VERSION
    || response.mode !== 'processList' || !exactFields(receipt, ['state', 'observedMs', 'count', 'positions'])
    || receipt.state !== 'observed' || receipt.observedMs !== observedMs || !Array.isArray(receipt.positions)
    || receipt.count !== receipt.positions.length || receipt.count > limit
    || new Set(receipt.positions).size !== receipt.count
    || receipt.positions.some(position => !Number.isSafeInteger(position) || position < 0 || position >= rows.length)) throw unavailable();
  return receipt.positions;
}

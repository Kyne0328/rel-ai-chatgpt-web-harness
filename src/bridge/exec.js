// @ts-check

import * as fs from 'node:fs';
import * as path from 'node:path';
import { executeCommand, projectReceipt } from './execOwner.js';
import { readGitObservation } from '../repo/gitObservation.js';
import { executionOutcome } from '../executionOutcome.js';

import { getCurrentTaskAbortSignal } from '../toolActivity.js';
import { combineAbortSignals, isTimeoutAbort } from '../abortSignals.js';
import { isPersistentProcessInvocation, resolveOneShotTimeoutMs } from '../executionControl.js';
import { outputSpillOwner } from '../outputSpill.js';
import { runSpan } from '../telemetry.js';
import { isReusableDependencyPath } from '../reusableDependencies.js';
import { isPathInside, resolveSafePath } from '../safety.js';
import { normalizeCommandEnv, normalizeExecutionInvocation, resolveCommandCwd } from '../executionInvocation.js';
import { statusMapFromOutput, parseGitStatus } from '../repo/gitStatus.js';
import { redactCommandForAudit } from '../commandDisplay.js';
import { withTaskEphemeralEnvironment } from '../taskEphemeral.ts';
import { clampNumber } from './limits.js';
const MAX_CHANGED_FILES = 200;

function processExecutionError(code, message, retryable = false) {
  const error = /** @type {Error & { code: string, source: string, operation: string, retryable: boolean }} */ (new Error(message));
  error.code = code;
  error.source = 'rel-ai-mcp-process';
  error.operation = 'execute';
  error.retryable = retryable;
  return error;
}

function throwIfAborted(signal) {
  if (!signal?.aborted) return;
  if (signal.reason instanceof Error) throw signal.reason;
  const error = new Error(String(signal.reason || 'Operation cancelled.'));
  error.name = 'AbortError';
  throw error;
}

function executionDeadlineExpired(context = {}, signal) {
  if (signal?.aborted) return isTimeoutAbort(signal);
  const deadlineAtMs = Number(context?.deadlineAtMs);
  if (!Number.isFinite(deadlineAtMs) || deadlineAtMs <= 0) return false;
  return Date.now() >= deadlineAtMs || signal?.reason?.name === 'TimeoutError';
}

async function readGitStatusMap(workspace, config, signal) {
  // Mutation tracking only needs status records, not branch/ahead metadata. Preserve
  // Git's leading status column explicitly so branch output is no longer needed as a
  // whitespace sentinel for records such as " M file.js".
  throwIfAborted(signal);
  const result = await readGitObservation(workspace.path, config, { branch: false, timeoutMs: process.platform === 'win32' ? 2000 : 350, signal, optional: true });
  throwIfAborted(signal);
  const state = result.spawnError ? 'unavailable'
    : result.stdoutTruncated ? 'output-limit'
      : result.timedOut ? 'timed-out'
        : result.cancelled ? 'cancelled'
          : result.exitCode === 0 ? 'ok'
            : /not a git repository/i.test(String(result.stderr || '')) ? 'not-repository' : 'failed';
  return state === 'ok' ? mutationSnapshotResult(workspace, result.stdout) : { snapshot: null, state };
}

function mutationSnapshotResult(workspace, statusOutput) {
  const snapshot = statusMutationSnapshot(workspace, statusOutput);
  const complete = ![...snapshot.values()].some(value => /\0(?:unreadable:|outside)/.test(value));
  const opaqueDirectories = snapshot.opaqueDirectories;
  return { snapshot, state: !complete ? 'metadata-unreadable' : snapshot.allPaths.size > MAX_CHANGED_FILES ? 'partial-path-limit' : opaqueDirectories.length ? 'partial-untracked' : 'ok', opaqueDirectories };
}

function statusMutationSnapshot(workspace, statusOutput) {
  const root = path.resolve(workspace.path);
  const statuses = statusMapFromOutput(statusOutput);
  const opaqueDirectories = parseGitStatus(statusOutput).entries.filter(entry => entry.opaqueDirectory).map(entry => entry.path);
  // Metadata reads are bounded even when Git returns many flat untracked files.
  const selected = [...statuses.entries()].sort((left, right) => Number(left[1] === '??') - Number(right[1] === '??')).slice(0, MAX_CHANGED_FILES);
  return Object.assign(new Map(selected.map(([file, status]) => [file, `${status}\0${pathMetadataFingerprint(root, file)}`])), {
    allPaths: new Set(statuses.keys()), opaqueDirectories
  });
}

function pathMetadataFingerprint(root, relativePath) {
  const absolute = path.resolve(root, relativePath);
  if (!isPathInside(absolute, root)) return 'outside';
  try {
    const stat = fs.lstatSync(absolute, { bigint: true });
    return [stat.mode, stat.size, stat.mtimeNs, stat.ctimeNs, stat.ino].join(':');
  } catch (error) {
    const code = error && typeof error === 'object' && 'code' in error ? error.code : '';
    return `${code === 'ENOENT' || code === 'ENOTDIR' ? 'missing' : 'unreadable'}:${String(code || '')}`;
  }
}

function changedStatusFiles(before, after) {
  if (!before || !after) return { files: [], truncated: false };
  const all = new Set([...before.keys(), ...after.keys()]);
  const files = [...all]
    .filter(file => (before.has(file) || (!before.allPaths.has(file) && !before.opaqueDirectories.some(root => file.startsWith(root))))
      && (after.has(file) || (!after.allPaths.has(file) && !after.opaqueDirectories.some(root => file.startsWith(root)))))
    .filter(file => before.get(file) !== after.get(file))
    .sort((left, right) => left.localeCompare(right));
  return boundedChangedFiles(files);
}

function boundedChangedFiles(files) {
  const uniqueFiles = [...new Set(files.map(file => String(file || '').replaceAll('\\', '/')).filter(Boolean))]
    .filter(file => !isReusableDependencyPath(file))
    .sort((left, right) => left.localeCompare(right));
  return { files: uniqueFiles.slice(0, MAX_CHANGED_FILES), truncated: uniqueFiles.length > MAX_CHANGED_FILES };
}

function resolveRequestedEphemeralPaths(workspace, values, workSessionId) {
  if (!Array.isArray(values) || values.length === 0) return [];
  if (!workSessionId) {
    throw processExecutionError('EPHEMERAL_PATHS_REQUIRE_WORK_ID', 'ephemeralPaths requires a durable work_id so Rel.AI can own and clean the declared scratch files.');
  }
  const resolved = [];
  for (const value of values) {
    const safe = resolveSafePath(workspace.path, value, { operation: 'write', label: 'Ephemeral workspace path' });
    if (fs.existsSync(safe.absolutePath)) {
      throw processExecutionError('EPHEMERAL_PATH_ALREADY_EXISTS', `Ephemeral workspace path already exists: ${safe.relativePath}. Only new disposable files can be declared ephemeral.`);
    }
    resolved.push(safe.relativePath);
  }
  return [...new Set(resolved)].sort((left, right) => left.localeCompare(right));
}

async function relaiExec(workspace, config, args = {}, context = {}) {
  const invocation = normalizeExecutionInvocation(args, 'relai_exec');
  const {
    command,
    executable,
    input,
    displayCommand,
    processExecutable,
    processArgv,
    executionLabel
  } = invocation;
  if (!command && isPersistentProcessInvocation(processExecutable, processArgv)) {
    const error = processExecutionError(
      'PERSISTENT_PROCESS_REQUIRED',
      'This command is a persistent application, stream or interactive session. Start it with relai_process action "start" so it has a stable processId and can be stopped independently of the task.'
    );
    error.allowedAlternatives = ['Use relai_process action "start" for emulators, persistent log streams, tracking commands, or interactive sessions.'];
    throw error;
  }
  const cwd = resolveCommandCwd(workspace, args.cwd);
  const workSessionId = String(context.taskId || args.work_id || '').trim();
  const ephemeralPaths = resolveRequestedEphemeralPaths(workspace, args.ephemeralPaths, workSessionId);
  const requestedEnv = normalizeCommandEnv(args.env);
  const env = withTaskEphemeralEnvironment(config, workSessionId, workspace, requestedEnv);
  const timeoutMs = resolveOneShotTimeoutMs(args, context, { minMs: 1000, maxMs: 86400000, fallbackMs: 120000 });
  const maxOutputBytes = clampNumber(args.maxOutputBytes, 1000, 16 * 1024 * 1024, 2 * 1024 * 1024);
  const signal = combineAbortSignals(
    getCurrentTaskAbortSignal(),

    context.signal
  );
  const machineScope = workspace.generalMachine === true;
  const trackMutation = context.mutationTrackingRequired !== false && !machineScope;
  const commandSummary = redactCommandForAudit(displayCommand);
  let statusBefore = null;
  const mutationTrackingDetails = {};
  if (trackMutation) {
    try {
      const before = typeof context.preExecutionGitStatus === 'string'
        ? mutationSnapshotResult(workspace, context.preExecutionGitStatus)
        : await readGitStatusMap(workspace, config, signal);
      statusBefore = before.snapshot;
      mutationTrackingDetails.gitBefore = before.state;
      mutationTrackingDetails.opaqueDirectoriesBefore = before.opaqueDirectories || [];
    } catch (error) {
      if (!signal?.aborted) throw error;
      const timedOut = executionDeadlineExpired(context, signal);
      return {
        ok: true,
        executed: false,
        commandSucceeded: false,
        workspace: workspace.alias,
        command: commandSummary,
        commandSummary,
        cwd: cwd.relativePath,
        shell: executionLabel,
        exitCode: -1,
        durationMs: 0,
        queueWaitMs: 0,
        stdout: '',
        stderr: '',
        stdoutBytes: 0,
        stderrBytes: 0,
        stdoutTruncated: false,
        stderrTruncated: false,
        timedOut,
        cancelled: !timedOut,
        terminationConfirmed: true,
        error: timedOut
          ? `Timed out after ${Number(args.timeoutMs)}ms`
          : signal.reason instanceof Error ? signal.reason.message : String(signal.reason || 'Operation cancelled.'),
        changedFiles: [],
        changedFilesTruncated: false,
        mutationTracking: 'cancelled-before-execution',
        mutationUnknown: false
      };
    }
  }
  context.onOperationPhase?.({ phase: 'running', executed: false });
  const result = await runSpan(config, 'relai.process.exec', {
    'relai.workspace': workspace.alias,
    'relai.process.command': displayCommand,
    'relai.process.execution_mode': command ? 'shell' : 'direct',

  }, () => executeCommand({
    workspace, config, args, context, invocation, cwd,
    options: {
      signal, timeout: timeoutMs, maxOutputBytes,
      deadlineAtMs: context.deadlineAtMs,
      resourceOwner: workspace.alias,
      onPhase: event => context.onOperationPhase?.(event),
      onOutput: context.onOperationOutput,
      ...(context.isolatedExecution ? {
        resourceClass: context.onOperationOutput ? 'heavy' : undefined
      } : {
        env,
        preserveOutputWhitespace: true,
        resourceClass: context.resourceClass === 'light' ? undefined : 'heavy',
        outputSpillTaskId: outputSpillOwner({
          taskId: context.taskId || args.work_id,
          workspace: workspace.alias,
          principal: context.principal
        }),
        ...(input !== undefined ? { input } : {})
      })
    }
  }));
  if (result.spawnError) {
    const host = command ? executionLabel : executable;
    throw processExecutionError('PROCESS_SPAWN_FAILED', `Could not start ${host}: ${result.error || 'unknown spawn error'}`);
  }
  context.onOperationPhase?.({ phase: 'reconciling', executed: result.executed === true, terminationConfirmed: result.terminationConfirmed });
  let mutationTracking = 'unavailable';
  let mutationUnknown = false;
  let changed;
  if (result.executed === false) {
    changed = { files: [], truncated: false };
    mutationTracking = 'not-executed';
  } else if (!trackMutation) {
    changed = { files: [], truncated: false };
    mutationTracking = machineScope ? 'machine-scope-untracked' : context.isolatedExecution ? 'isolated-snapshot' : 'declared-read-only';
    mutationUnknown = machineScope;
  } else {
    try {
      const after = await readGitStatusMap(workspace, config, signal);
      const statusAfter = after.snapshot;
      mutationTrackingDetails.gitAfter = after.state;
      mutationTrackingDetails.opaqueDirectoriesAfter = after.opaqueDirectories || [];
      if (statusBefore && statusAfter) {
        changed = changedStatusFiles(statusBefore, statusAfter);
        mutationTracking = 'git';
        mutationUnknown = mutationTrackingDetails.gitBefore !== 'ok' || after.state !== 'ok';
      } else {
        changed = { files: [], truncated: false };
        mutationUnknown = true;
      }
    } catch {
      // The command already ran. A bookkeeping failure must preserve that
      // outcome rather than invite an unsafe retry of the physical command.
      mutationTrackingDetails.gitAfter = signal?.aborted ? 'cancelled' : 'failed';
      changed = { files: [], truncated: false };
      mutationUnknown = true;
    }
  }
  if (changed.truncated) mutationUnknown = true;
  // Optional accounting expiry must never change the physical command outcome.
  // General machine commands have no Git source root to observe. The normal
  // process exit receipt is authoritative; the read-only WASM projector is not.
  const receipt = projectReceipt(result, trackMutation || machineScope, context.isolatedExecution);
  const physicalFacts = executionOutcome(result);
  // No alternate success classifier after the eligible Rust handoff. Preserve
  // the independently observed host evidence without inferring a result or
  // relabeling this as a spawn failure that could encourage a second run.
  if (!receipt) delete physicalFacts.commandSucceeded;
  const changedSet = new Set(changed.files);
  const ephemeralChangedFiles = ephemeralPaths.filter(file => changedSet.has(file));
  return {
    ok: Boolean(receipt),
    ...physicalFacts,
    ...(receipt || {}),
    workspace: workspace.alias,
    command: commandSummary,
    commandSummary,
    cwd: cwd.relativePath,
    shell: executionLabel,
    stdout: result.stdout || '',
    stderr: result.stderr || '',
    ...(!receipt ? {
      errorCode: 'EXEC_RECEIPT_UNAVAILABLE',
      error: 'The read-only command outcome could not be classified. The observed execution, exit and output details are preserved. Do not rerun solely to obtain a receipt.',
      retryable: false
    } : receipt.timedOut
      ? { error: `Timed out after ${Number(args.timeoutMs)}ms` }
      : {}),
    ...(Object.keys(requestedEnv).length ? { environmentKeys: Object.keys(requestedEnv).sort((left, right) => left.localeCompare(right)) } : {}),
    changedFiles: changed.files,
    ...(ephemeralChangedFiles.length ? { ephemeralChangedFiles } : {}),
    changedFilesTruncated: changed.truncated,
    mutationTracking,
    ...(context.isolatedExecution ? { sourceSnapshotOnly: true, currentWorkspaceValidated: false } : {}),
    ...(trackMutation ? { mutationTrackingDetails } : {}),
    ...(mutationUnknown ? { mutationUnknown: true } : {})
  };
}

export { relaiExec, readGitStatusMap, changedStatusFiles };

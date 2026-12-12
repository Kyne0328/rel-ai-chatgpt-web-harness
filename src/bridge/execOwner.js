// Non-selected source & product roles. The Linux installed package replaces
// this module as a whole. The normal caller has no failure-based fallback.
import { runProcess } from '../process.js';
import { projectReadOnlyExecReceipt } from '../tools/workHistoryProjection.js';
import { runIsolatedCommand } from '../isolatedExecution.js';

export async function executeCommand({ workspace, config, args, context, invocation, cwd, options }) {
  if (context.isolatedExecution) {
    return runIsolatedCommand(workspace, config, args, context.isolatedExecution, {
      cwd: cwd.relativePath === '.' ? '' : cwd.relativePath,
      signal: options.signal, timeoutMs: options.timeout, maxOutputBytes: options.maxOutputBytes,
      onPhase: options.onPhase, onOutput: options.onOutput
    });
  }
  return runProcess(invocation.processExecutable, invocation.processArgv,
    { ...options, cwd: cwd.absolutePath }, config);
}

export function projectReceipt(result, trackMutation, isolated) {
  return !trackMutation && !isolated ? projectReadOnlyExecReceipt(result) : existingTrackedExecReceipt(result);
}

// Tracked and isolated process receipts are outside the read-only cut.
function existingTrackedExecReceipt(result) {
  const timedOut = result.timedOut === true;
  const cancelled = result.cancelled === true && !timedOut;
  return {
    executed: result.executed === true,
    timedOut,
    cancelled,
    queueTimedOut: result.queueTimedOut === true,
    commandSucceeded: result.exitCode === 0 && !timedOut && !cancelled
  };
}

// The host owns discovery, scheduling and process registration, not the
// installed action's selection, command effect or diagnostic interpretation.
// The runUnit callback is bound by the package's action module; it is never
// supplied by public MCP arguments or by a process option.
import * as path from 'node:path';
import { summarizeCommand } from '../process.js';
import { runValidationCommandWithMutationOwnership } from './mutationCheck.js';
import { detectVerifyChecks } from './checkDetection.js';
import { runSpan } from '../telemetry.js';

import { combineAbortSignals } from '../abortSignals.js';
import { resolveOneShotTimeoutMs } from '../executionControl.js';
import { getCurrentTaskAbortSignal, updateCurrentToolActivity } from '../toolActivity.js';
import { sanitizeDisplayText } from '../taskObservability.js';
import { parallel, runPlan, sequence, step } from '../executionPlan.js';
import { recordExecutionPlanMetrics } from '../executionObservability.js';
import { buildCheckExecutionStages } from '../workflow/checkExecution.js';
import { buildCheckCatalog } from '../workflow/checkCatalog.js';
import { discoverRepositoryTopology } from '../workflow/topology.js';

export function diagnosticInputs(workspace, args) {
  const explicit = [];
  if (typeof args.command === 'string' && args.command.trim()) explicit.push(args.command.trim());
  if (Array.isArray(args.commands)) explicit.push(...args.commands.map(String).map(item => item.trim()).filter(Boolean));
  return explicit.length ? { explicit:true, candidates:explicit }
    : { explicit:false, candidates:detectVerifyChecks(workspace.path, String(args.level || 'quick')) };
}

export async function runDiagnosticPlan(workspace, config, args, context, commands, stopOnFailure, runUnit) {
  const timeout = resolveOneShotTimeoutMs(args, context, { minMs: 1000, maxMs: 24 * 60 * 60 * 1000, fallbackMs: 180000 });
  const indexedResults = new Array(commands.length);
  const signal = combineAbortSignals(
    getCurrentTaskAbortSignal(),
    context.signal
  );
  const catalog = buildCheckCatalog(discoverRepositoryTopology(workspace.path));
  const units = commands.map(command => catalog.find(item => item.command === command) || { command, scopeKey: 'repository' });
  const executionStages = buildCheckExecutionStages(units);
  const visibleResults = () => indexedResults.filter(Boolean);
  const activeDiagnostics = new Map();
  const activeDiagnosticNames = () => [...activeDiagnostics.values()];

  publishDiagnosticsProgress(commands, [], '', 0, 'pending', false, []);
  const planStages = executionStages.map(stage => {
    const nodes = stage.items.map(({ unit, index, policy }) => step(
      `diagnostic ${index + 1}`,
      async () => {
        const command = unit.command;
        const displayCommand = sanitizeDisplayText(command, 120) || `Diagnostic ${index + 1}`;
        activeDiagnostics.set(index, displayCommand);
        publishDiagnosticsProgress(commands, visibleResults(), command, index + 1, 'running', false, activeDiagnosticNames());
        let result;
        try {
          result = await runSpan(config, 'relai.validation.diagnostics', {
            'relai.workspace': workspace.alias,
            'relai.diagnostics.command': command,
            'relai.diagnostics.parallel_safe': policy.parallelSafe === true,
            'relai.diagnostics.kind': policy.kind
          }, () => runValidationCommandWithMutationOwnership(workspace, config, command, () => runUnit(command, {
            cwd: path.resolve(workspace.path, unit.cwd || '.'),
            timeout,
            maxOutputBytes: Math.min(Number(args._transportMaxOutputBytes) || 8 * 1024 * 1024, 8 * 1024 * 1024),
            signal,
            resourceClass: 'heavy',
            resourceOwner: workspace.alias
          }), { exclusive: true, signal }));
        } finally {
          activeDiagnostics.delete(index);
        }
        const summary = summarizeCommand(result);
        const item = { command, ...summary };
        indexedResults[index] = item;
        publishDiagnosticsProgress(commands, visibleResults(), command, index + 1, result.cancelled ? 'cancelled' : result.ok ? 'passed' : (result.timedOut || result.queueTimedOut) ? 'timed_out' : 'failed', false, activeDiagnosticNames());
        return item;
      },
      {
        isSuccess: value => value?.ok === true,
        metadata: {
          index,
          kind: policy.kind,
          parallelSafe: policy.parallelSafe,
          resourceKey: policy.resourceKey,
          displayName: sanitizeDisplayText(unit.command, 120)
        }
      }
    ));
    return stage.parallel
      ? parallel(nodes, { maxConcurrency: nodes.length, stopOnFailure })
      : sequence(nodes, { stopOnFailure });
  });
  const execution = await runPlan(sequence(planStages, { stopOnFailure }), { signal });
  recordExecutionPlanMetrics('diagnostics', execution.metrics);
  const results = visibleResults();
  return { results, signal, execution:execution.metrics };
}

export function finishDiagnosticProgress(commands, results, { cancelled, timedOut, ok }) {
  publishDiagnosticsProgress(commands, results, results.at(-1)?.command || '', Math.min(results.length, commands.length), cancelled ? 'cancelled' : timedOut ? 'timed_out' : ok ? 'passed' : 'failed', true, []);
}

function publishDiagnosticsProgress(commands, results, currentCommand, currentIndex, resultStatus, final = false, activeCommands = []) {
  const total = commands.length;
  const completed = results.filter(item => item.cancelled !== true).length;
  const current = sanitizeDisplayText(currentCommand, 300);
  const failed = results.filter(item => !item.ok && !item.cancelled).length;
  const running = [...new Set(activeCommands.map(value => sanitizeDisplayText(value, 120)).filter(Boolean))].slice(0, 3);
  const active = running.length;
  const pending = Math.max(0, total - completed - active);
  const stage = resultStatus === 'cancelled'
    ? 'Diagnostics cancelled'
    : resultStatus === 'failed' || resultStatus === 'timed_out'
      ? 'Diagnostics failed'
      : final && resultStatus === 'passed'
        ? 'Diagnostics completed'
        : active > 1
          ? `${active} diagnostics running in parallel`
          : active === 1
            ? 'Running diagnostic'
            : currentIndex > 0
              ? `Running diagnostic ${currentIndex} of ${total}`
              : 'Preparing diagnostics';
  const activity = active > 1
    ? `${active} diagnostics running: ${running.join(', ')}`
    : active === 1
      ? `Running ${running[0]}`
      : current || `${completed} of ${total} diagnostics completed`;
  updateCurrentToolActivity({
    status: 'validating',
    operation: currentIndex > 0 ? `Running diagnostic ${currentIndex}/${total}: ${current || 'check'}` : `Preparing ${total} diagnostic commands`,
    currentStage: stage,
    currentActivity: activity,
    progress: {
      mode: 'determinate',
      completedUnits: completed,
      totalUnits: total,
      percentage: final && resultStatus !== 'passed' && completed === total ? 99 : Math.round((completed / total) * 100),
      source: 'diagnostics',
      label: `${completed} of ${total} diagnostics`
    },
    activity: {
      category: 'validation',
      status: 'running',
      title: 'Run normalized diagnostics',
      summary: activity,
      metadata: {
        checkCount: total,
        passedCount: results.filter(item => item.ok).length,
        failedCount: failed,
        currentCheck: current,
        currentIndex,
        resultStatus,
        cancelled: resultStatus === 'cancelled',
        parallelActiveCount: active,
        completedCount: completed,
        pendingCount: pending,
        running
      }
    }
  });
}

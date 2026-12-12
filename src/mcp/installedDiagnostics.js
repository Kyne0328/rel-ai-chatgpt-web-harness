// Selected Linux packages replace the whole diagnosticsRunner action with
// this adapter. The existing authenticated Work turn, check scheduler and
// process journal remain the only host capabilities. Only Rust may choose a
// plan, parse a command's output, select rows or decide the public outcome.
import fs from 'node:fs';
import { isTimeoutAbort, combineAbortSignals } from '../abortSignals.js';
import { diagnosticInputs, finishDiagnosticProgress, runDiagnosticPlan } from '../bridge/diagnosticsPlan.js';
import { installedActionTransport } from './installedActionProtocol.ts';
import { executeDiagnosticUnit } from './installedExec.js';

function requireTurn(valid) {
  if (!valid) throw Object.assign(new Error('The admitted Diagnostics operation is unavailable.'), {
    code:'NATIVE_DIAGNOSTICS_UNAVAILABLE', retryable:false
  });
}

export async function relaiDiagnosticsRun(workspace, config, args = {}, context = {}) {
  // This must be the actual registered package handler, never a private
  // source invocation. Selection cannot be changed by a request or env.
  const registration = await import('../bridge/diagnosticsRunner.js');
  const role = installedActionTransport(context.principal);
  const workId = String(context.taskId || '').trim() || null;
  requireTurn(registration.relaiDiagnosticsRun === relaiDiagnosticsRun && role
    && context.authorizedWorkspaces?.includes(workspace.alias) && !context.isolatedExecution
    && (!args.work_id || String(args.work_id).trim() === workId));
  const { observeTaskHistoryClearRevision } = await import('../taskHistoryStorage.ts');
  const epoch = () => workId ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireTurn(!workId || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const stat = fs.statSync(workspace.path, {bigint:true});
  const rootIdentity = [String(stat.dev), String(stat.ino)];
  const check = () => {
    const now = fs.statSync(workspace.path, {bigint:true});
    requireTurn(now.isDirectory() && now.dev === stat.dev && now.ino === stat.ino
      && installedActionTransport(context.principal) === role && clearRevision === epoch());
  };
  const request = Object.freeze({ action:'diagnostics', workspace:workspace.alias, work_id:workId,
    rootIdentity, clearRevision, stopOnFailure:args.stopOnFailure !== false, maxResults:args.maxResults ?? 500 });
  let input, commands, execution, results, pending;
  let counts = 0, observed = 0;
  const diagnostics = [];
  const host = {
    inputs() {
      check();
      requireTurn(!input);
      input = diagnosticInputs(workspace, args);
      return input;
    },
    async plan(value, signal) {
      check();
      const { positions, stopOnFailure } = value;
      requireTurn(input && !commands && Object.keys(value).length === 2
        && stopOnFailure === request.stopOnFailure && Array.isArray(positions) && positions.length
        && positions.every((p,i) => Number.isSafeInteger(p) && p >= 0 && p < input.candidates.length
          && (!i || positions[i-1] < p)));
      commands = positions.map(index => input.candidates[index]);
      const admitted = new Set(commands);
      requireTurn(admitted.size === commands.length);
      const runUnit = async (command, options) => {
        check();
        requireTurn(admitted.delete(command));
        return executeDiagnosticUnit({ workspace, config, context, command, options, clearRevision, rootIdentity });
      };
      pending = runDiagnosticPlan(workspace, config, args, {
        ...context, signal:combineAbortSignals(signal, context.signal)
      }, commands, stopOnFailure, runUnit);
      const outcome = await pending;
      check();
      ({ execution, results } = outcome);
      return (function* observations() {
        const timedOut = isTimeoutAbort(outcome.signal);
        yield { count:results.length, timedOut, cancelled:Boolean(outcome.signal?.aborted && !timedOut) };
        for (const row of results) {
          yield { index:commands.indexOf(row.command), ok:row.ok === true, cancelled:row.cancelled === true,
            timedOut:row.timedOut === true, stdout:row.stdout || '', stderr:row.stderr || '' };
        }
      })();
    },
    rows(value) {
      const { ordinal, index, count, rows } = value;
      requireTurn(results && Object.keys(value).length === 4 && ordinal === observed
        && Number.isSafeInteger(index) && index >= 0 && index < commands.length
        && results[ordinal]?.command === commands[index] && Number.isSafeInteger(count) && count >= 0
        && Array.isArray(rows) && rows.length <= count && diagnostics.length + rows.length <= request.maxResults);
      for (const row of rows) {
        // A 2,000-unit JS message may end on the first half of a pair.
        if (Object.hasOwn(row, 'messageTail')) {
          requireTurn(row.message?.length === 1999 && Number.isInteger(row.messageTail)
            && row.messageTail >= 0xd800 && row.messageTail <= 0xdbff);
          row.message += String.fromCharCode(row.messageTail);
          delete row.messageTail;
        }
        diagnostics.push(row);
      }
      results[ordinal].diagnostics = count;
      counts += count;
      observed++;
    },
    finish(body) {
      check();
      requireTurn(input && body.workspace === workspace.alias);
      if (!commands) {
        requireTurn(input.candidates.length === 0 && body.ok === false
          && Array.isArray(body.commands) && !body.commands.length && Array.isArray(body.diagnostics)
          && !body.diagnostics.length && typeof body.message === 'string');
        return body;
      }
      requireTurn(results && observed === results.length && counts === body.diagnosticCount
        && body.totalUnits === commands.length && body.truncated === (diagnostics.length < counts));
      finishDiagnosticProgress(commands, results, body);
      return { ...body, commands, results, diagnostics, execution };
    },
    async drain() {
      // Even a lost coordinator cannot release the Work turn ahead of a
      // registered guest. runDiagnosticPlan settles only after host cleanup.
      await pending;
    }
  };
  const { invokeInstalledDiagnostics } = await import('./installedRustActions.ts');
  return invokeInstalledDiagnostics(config, request, context, host);
}

// Selected Linux packages replace validation.js with this registration.
// Work and Edit keep their original execution turn and their only writer.
// Host observations bind to the already-admitted workspace and command list;
// the Rust owner never sends us new shell text, a cwd, or a Work grant.
import fs from 'node:fs';
import { installedActionTransport } from './installedActionProtocol.ts';
import { executeCheckUnit } from './installedExec.js';
import { validationWord } from '../bridge/diagnosticProjection.js';
import { verificationInputs, noVerificationUnits, runVerificationPlan, finishVerification } from '../bridge/validationHost.js';

function requireTurn(valid) {
  if (!valid) throw Object.assign(new Error('The admitted Checks operation is unavailable.'), {
    code:'NATIVE_CHECKS_UNAVAILABLE',retryable:false
  });
}

function bindPlan(request, discovery, value) {
  const { positions, stopOnFailure, fullOutput, tailChars } = value;
  const { candidates } = discovery;
  requireTurn(Object.keys(value).length === 6 && stopOnFailure === request.stopOnFailure
    && fullOutput === request.fullOutput && tailChars === (fullOutput ? 40000 : 4000)
    && Array.isArray(positions) && positions.length && positions.every((p,i) =>
      Number.isSafeInteger(p) && p >= 0 && p < candidates.length && (!i || positions[i-1] < p)));
  const checkUnits = [], skippedChecks = [], admitted = new Set();
  for (const [position,{unit}] of candidates.entries()) {
    const {command,cwd} = unit;
    const identity = JSON.stringify([command,cwd]);
    if (position === positions[checkUnits.length]) {
      requireTurn(command && !admitted.has(identity));
      admitted.add(identity);
      checkUnits.push(unit);
    } else {
      // An omitted nonempty command must reference an earlier selected
      // observation. Missing checks cannot silently make completion pass.
      requireTurn(!command || admitted.has(identity));
      skippedChecks.push(command ? {command,cwd,reason:'duplicate'} : {command:'',reason:'empty'});
    }
  }
  return {checks:checkUnits.map(unit => unit.command),checkUnits,skippedChecks,stopOnFailure,fullOutput,tailChars};
}

export async function relaiVerify(workspace, config, args = {}, context = {}) {
  const registration = await import('../bridge/validation.js');
  const role = installedActionTransport(context.principal);
  const workId = String(context.taskId || '').trim() || null;
  requireTurn(registration.relaiVerify === relaiVerify && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(workspace.alias)
    && (!args.work_id || String(args.work_id).trim() === workId));
  if (args.complete === true && !workId) {
    throw new Error('relai_validate complete:true requires work_id because it closes a durable work session.');
  }
  const { observeTaskHistoryClearRevision } = await import('../taskHistoryStorage.ts');
  const epoch = () => workId ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireTurn(!workId || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const stat = fs.statSync(workspace.path,{bigint:true});
  const rootIdentity = [String(stat.dev),String(stat.ino)];
  const request = Object.freeze({action:'checks', workspace:workspace.alias, work_id:workId, clearRevision,
    rootIdentity,stopOnFailure:args.stopOnFailure !== false,fullOutput:args.fullOutput === true,
    complete:args.complete === true});
  const check = () => {
    const current = fs.statSync(workspace.path,{bigint:true});
    requireTurn(current.isDirectory() && stat.dev === current.dev && stat.ino === current.ino
      && request.workspace === workspace.alias && context.authorizedWorkspaces?.includes(workspace.alias)
      && clearRevision === epoch() && installedActionTransport(context.principal) === role
      && (String(context.taskId || '').trim() || null) === workId);
  };

  let state, plan, outcome, pending;
  let attempt = -1;
  async function exchange(value, signal, coordinator) {
    check();
    if (value.phase === 'inputs') {
      requireTurn(Object.keys(value).length === 2 && value.attempt === attempt + 1
        && (attempt < 0 || (attempt === 0 && request.complete && outcome?.contextFacts.scopeChanged
          && !outcome.contextFacts.interrupted && !outcome.results.some(row => row.cancelled
            || row.terminationConfirmed === false || row.terminationConfirmed === null))));
      attempt = value.attempt;
      plan = outcome = undefined;
      state = await verificationInputs(workspace,config,args,{...context,signal});
      check();
      requireTurn((state.currentTaskId || null) === workId);
      return {attempt,candidates:state.discovery.candidates.map(({unit,text}) =>
        ({command:unit.command,cwd:unit.cwd,text}))};
    }
    requireTurn(value.phase === 'plan' && value.attempt === attempt && state && !plan);
    plan = bindPlan(request,state.discovery,value);
    const available = new Set(value.positions);
    const { candidates } = state.discovery;
    const launch = (unit,index,options) => {
      check();
      const position = value.positions[index];
      const candidate = candidates[position];
      requireTurn(candidate?.unit === unit && available.delete(position));
      return executeCheckUnit({workspace,config,context,command:unit.command,options,clearRevision,rootIdentity,
        coordinator,position,candidateCount:candidates.length,text:candidate.text});
    };
    outcome = await runVerificationPlan(state,plan,launch);
    check();
    const { executed,reused,interrupted,deadlineExpired,scopeChanged } = outcome.contextFacts;
    return {attempt,words:outcome.results.map(validationWord),executed,reused,interrupted,deadlineExpired,scopeChanged};
  }

  const host = {
    exchange(value,signal,id) {
      pending = exchange(value,signal,id);
      return pending;
    },
    async drain() {
      // Owner loss cannot release a Work mutation registration while its
      // guest is still running. The channel propagates the original error.
      await pending;
    },
    async finish(body) {
      check();
      requireTurn(state && body.workspace === workspace.alias && body.attempt === attempt);
      if (!plan) {
        requireTurn(body.ok === false && body.totalUnits === 0 && !body.finalize
          && body.validationStatus === 'not_run' && state.discovery.candidates.every(({unit}) => !unit.command));
        return noVerificationUnits(state,state.discovery.candidates.map(() => ({command:'',reason:'empty'})));
      }
      const { results } = outcome;
      const index = n => Number.isSafeInteger(n) && n >= 0 && n <= results.length;
      requireTurn(body.totalUnits === plan.checks.length && index(body.completedUnits)
        && index(body.failed) && index(body.blocked)
        && ['ok','cancelled','timedOut','queueTimedOut','validated','shouldRecord','finalize','cancelledCheck']
          .every(field => typeof body[field] === 'boolean')
        && ['passed','failed','stale','cancelled'].includes(body.validationStatus)
        && body.finalize === (request.complete && body.ok)
        && (!body.shouldRecord || (workId && !outcome.contextFacts.scopeChanged && !outcome.contextFacts.interrupted
          && !body.cancelled && !body.timedOut))
        && (!body.ok || (results.length === plan.checks.length && !body.failed && !body.blocked
          && body.validationStatus === 'passed' && !outcome.contextFacts.scopeChanged
          && !outcome.contextFacts.interrupted && !body.cancelled && !body.timedOut)));
      const observations = {completedUnits:body.completedUnits,cancelledCheck:body.cancelledCheck,
        failedCheck:results[body.failed-1],admissionFailure:results[body.blocked-1]};
      return finishVerification(state,plan,outcome,observations,body);
    }
  };
  const { invokeInstalledChecks } = await import('./installedRustActions.ts');
  return invokeInstalledChecks(config,request,context,host);
}

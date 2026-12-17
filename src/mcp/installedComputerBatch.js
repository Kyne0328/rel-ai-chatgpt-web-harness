// Only the original authenticated Computer queue may provide this slot.
// Rust decides each step's membership, defaults and order. Data and native
// capabilities never leave the host, including raw text, images and errors.
import { assertComputerControlEnabled } from '../computer/computerPolicy.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

const fields = ['app','windowTitle','windowId','observationId','profile','semanticObservationId','perception'];
const present = args => fields.reduce((mask,key,i) => args[key] ? mask | (1 << i) : mask,0);
const restricted = action => ['batch','status','stop','approve_app','revoke_app'].includes(action);
function ensure(ok) {
  if (!ok) throw Object.assign(new Error('The admitted Computer batch is unavailable.'),
    {code:'NATIVE_COMPUTER_BATCH_UNAVAILABLE',retryable:false});
}

export async function computerBatch(workspace,config,args,context,slot) {
  const registration = await import('../computer/batchOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  ensure(registration.computerBatch === computerBatch && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && slot.normalize(args.action) === 'batch');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  ensure(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'batch',workspace:alias,work_id:work,clearRevision,enabled:true});
  const parent = Object.freeze({...args,app:slot.app});
  const steps = slot.steps.map(step => Object.freeze({...step}));
  const plan = {parent:present(parent),steps:steps.map(step => ({action:slot.normalize(step.action),fields:present(step)}))};
  const results = [];
  let begun = false, pending, lockError, failed;
  function verifyScope() {
    assertComputerControlEnabled(config);
    ensure(context.principal === principal && installedActionTransport(principal) === role
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision);
  }
  function verify() {
    slot.signal.throwIfAborted();
    verifyScope();
    if (begun) slot.recheck();
  }
  verify();
  const host = {
    async exchange(message,signal) {
      signal.throwIfAborted();
      verify();
      if (message.phase === 'plan') {
        ensure(!begun && Object.keys(message).length === 1);
        try { slot.begin(); } catch (error) { lockError = error; throw error; }
        begun = true;
        verify();
        return plan;
      }
      const ordinal = results.length;
      const fact = plan.steps[ordinal];
      const input = fact && !['displays','observe','screenshot','wait_for_change','wait_for_stable'].includes(fact.action);
      ensure(message.phase === 'step' && Object.keys(message).length === (input ? 5 : 4)
        && begun && !failed && !pending && message.ordinal === ordinal && fact
        && message.action === fact.action && !restricted(fact.action)
        && message.inherit === (plan.parent & ~fact.fields));
      // An admitted input must already have an exact Rust-supplied
      // uncertainty receipt. Its slots grant no additional calls.
      const receipt = message.onUnknown;
      if (input) ensure(receipt && Object.keys(receipt).length === 8
        && receipt.ok === false && receipt.action === 'batch' && receipt.platform === 'linux'
        && receipt.failed === true && receipt.mutationUnknown === true
        && receipt.error === 'Native input may already have taken effect. Inspect the app before retrying. Any remaining batch steps were skipped.'
        && receipt.count === steps.length && Array.isArray(receipt.results)
        && receipt.results.length === steps.length && receipt.results.every((row,i) =>
          row === (i < ordinal ? i : i === ordinal ? 'unknown' : 'skipped')));
      const next = {...steps[ordinal]};
      fields.forEach((key,i) => { if (message.inherit & (1 << i)) next[key] = parent[key]; });
      // Keep the active queue turn until an in-progress native call settles,
      // even if the coordinator is interrupted. Never replay an uncertain step.
      pending = slot.run(fact.action,next);
      try {
        results.push(await pending);
      } catch (error) {
        failed = {
          ordinal,receipt,kind:error?.outcomeUnknown === true ? 'unknown' : 'failed',
          message:error instanceof Error ? error.message : String(error || 'batch step failed'),
          terminated:typeof error?.terminationConfirmed === 'boolean' ? error.terminationConfirmed : undefined
        };
      } finally { pending = undefined; }
      signal.throwIfAborted();
      verify();
      if (!failed) return {kind:'completed',ordinal};
      return {kind:failed.kind,ordinal,...(failed.kind === 'unknown' && {terminated:failed.terminated})};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      const unknown = failed?.kind === 'unknown';
      ensure(begun && !pending && body.ok === !unknown && body.workspace === alias
        && body.action === 'batch' && body.platform === 'linux'
        && body.count === steps.length && Array.isArray(body.results) && body.results.length === body.count
        && body.failed === (results.length !== body.count)
        && (unknown ? body.mutationUnknown === true && body.executed === undefined && typeof body.error === 'string'
          : body.executed === !body.failed && !Object.hasOwn(body,'mutationUnknown')));
      const expanded = body.results.map((row,i) => {
        if (i < results.length) {
          ensure(row.slot === i && Object.keys(row).length === 1);
          return results[i];
        }
        const {ordinal,...error} = row;
        ensure(ordinal === i && error.ok === false && error.platform === 'linux' && error.workspace === alias);
        if (i > results.length) {
          ensure(error.skipped === true && error.executed === false);
        } else if (failed) {
          ensure(failed.ordinal === i && !error.skipped && !Object.hasOwn(error,'error') && (unknown
            ? error.mutationUnknown === true && error.terminationConfirmed === failed.terminated && error.executed === undefined
            : error.executed === false));
          error.error = failed.message;
        } else {
          ensure(restricted(plan.steps[i].action) && typeof error.error === 'string' && error.executed === false);
        }
        return {...error,action:String(steps[i].action || 'unknown')};
      });
      slot.touch();
      return {...body,results:expanded,app:slot.app,tier:slot.tier};
    }
  };
  const {invokeInstalledComputerStatus} = await import('./installedRustActions.ts');
  try { return await invokeInstalledComputerStatus(config,request,context,host); }
  catch (error) {
    if (lockError) throw lockError;
    // The canceled channel has drained the native call. An adapter that
    // reported an unacknowledged effect is not proof of non-execution.
    // Materialize only the preissued failure slots, never retry or dispatch.
    if (failed?.kind === 'unknown' && failed.receipt && !pending) {
      const {results:rows,count,...uncertain} = failed.receipt;
      try {
        verifyScope();
        slot.recheckReceipt();
      } catch {
        // No prior payloads, app names or native messages after scope loss.
        return uncertain;
      }
      const expanded = rows.map((row,i) => {
        if (typeof row === 'number') return results[row];
        const base = {ok:false,workspace:alias,platform:'linux',action:String(steps[i].action || 'unknown')};
        return row === 'skipped' ? {...base,executed:false,skipped:true}
          : {...base,mutationUnknown:true,error:failed.message,
            ...(failed.terminated !== undefined && {terminationConfirmed:failed.terminated})};
      });
      return {...uncertain,workspace:alias,results:expanded,count,app:slot.app,tier:slot.tier};
    }
    slot.signal.throwIfAborted();
    throw error;
  }
}

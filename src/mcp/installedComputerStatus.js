// This turn runs inside the original authenticated Computer queue entry.
// It has no verb, app, display or input selector: only the manager's private
// one-shot metadata observation, after the canonical owner grants the turn.
import { installedActionTransport } from './installedActionProtocol.ts';

function requireTurn(ok) {
  if (!ok) throw Object.assign(new Error('The admitted Computer status observation is unavailable.'),
    {code:'NATIVE_COMPUTER_STATUS_UNAVAILABLE',retryable:false});
}

export async function computerStatus(workspace,config,args,context,observe) {
  const registration = await import('../computer/statusOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  requireTurn(registration.computerStatus === computerStatus && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === 'status' && typeof observe === 'function');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch(), enabled = config.computerControl?.enabled === true;
  requireTurn(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'status',workspace:alias,work_id:work,clearRevision,enabled});
  function verify() {
    context.signal?.throwIfAborted();
    requireTurn(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && (config.computerControl?.enabled === true) === enabled
      && (String(context.taskId || '').trim() || null) === work);
  }

  // App names can include arbitrary JS strings. Keep this already-filtered
  // session slot here rather than serializing it to a second process.
  let pending, approvedApps;
  const host = {
    async exchange(message,signal) {
      requireTurn(!pending && Object.keys(message).length === 1 && message.ordinal === 0);
      signal.throwIfAborted();
      verify();
      pending = observe();
      const facts = await pending;
      signal.throwIfAborted();
      verify();
      requireTurn(facts.enabled === enabled && Array.isArray(facts.approvedApps));
      approvedApps = facts.approvedApps;
      const env = facts.environment;
      return {ordinal:0,engine:facts.engine ?? null,lock:facts.lock,approvedCount:approvedApps.length,
        environment:facts.failure !== undefined ? {kind:'failed',reason:facts.failure} : {
          kind:'reported',available:env?.available === true,platform:env?.platform ?? null,
          displays:env?.displays ?? null,error:env?.error ?? null
        }};
    },
    async drain() { await pending; },
    async finish(body) {
      verify();
      requireTurn(approvedApps && body.ok === true && body.action === 'status' && body.workspace === alias
        && body.enabled === enabled && body.approvedApps === approvedApps.length
        && typeof body.available === 'boolean' && typeof body.controlling === 'boolean'
        && typeof body.platform === 'string' && typeof body.engine === 'string'
        && (body.displays === undefined || (Number.isSafeInteger(body.displays) && body.displays >= 0))
        && (body.message === undefined || typeof body.message === 'string')
        && (body.controlling
          ? ['lockedBy','lockSince','banner'].every(key => typeof body[key] === 'string')
          : ['lockedBy','lockSince','banner'].every(key => !Object.hasOwn(body,key)))
        && Object.keys(body).every(key => ['ok','action','workspace','enabled','available','platform','engine',
          'approvedApps','displays','message','controlling','lockedBy','lockSince','banner'].includes(key)));
      return {...body,approvedApps};
    }
  };
  const {invokeInstalledComputerStatus} = await import('./installedRustActions.ts');
  return invokeInstalledComputerStatus(config,request,context,host);
}

// This turn runs inside the original authenticated Computer queue entry.
// Only the manager's fixed one-shot metadata or logical Stop slot is
// available after the canonical owner grants the corresponding turn.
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

// The caller has already admitted this Work and checked the disabled policy.
// No action selector, session key, device handle or input crosses the channel.
export async function computerStop(workspace,config,args,context,observe) {
  const requireStop = ok => {
    if (!ok) throw Object.assign(new Error('Computer session Stop unavailable.'),
      {code:'NATIVE_COMPUTER_STOP_UNAVAILABLE',retryable:false});
  };
  const registration = await import('../computer/statusOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  requireStop(registration.computerStop === computerStop && role && !context.isolatedExecution
    && args.action === 'stop' && typeof observe === 'function'
    && (!args.work_id || String(args.work_id).trim() === work));
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireStop(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  function verify() {
    context.signal?.throwIfAborted();
    requireStop(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && config.computerControl?.enabled === true
      && (String(context.taskId || '').trim() || null) === work);
  }
  verify();
  let slot;
  const host = {
    async exchange(message,signal) {
      signal.throwIfAborted();
      verify();
      requireStop(!slot && Object.keys(message).length === 1 && message.ordinal === 0);
      slot = observe();
      return {ordinal:0,lock:slot.lock,active:slot.active};
    },
    async drain() {},
    async finish(body) {
      verify();
      requireStop(slot);
      if (slot.lock === 'foreign') {
        requireStop(body.ok === false && body.errorCode === 'COMPUTER_SESSION_LOCKED'
          && Object.keys(body).length === 2);
        return slot.deny();
      }
      const {cancel,clear,...result} = body;
      requireStop(clear === true && cancel === slot.active && result.ok === true && result.executed === true
        && result.workspace === alias && result.action === 'stop' && result.platform === 'linux'
        && result.controlling === false && result.released === (slot.lock === 'owned')
        && (cancel ? typeof result.message === 'string' : !Object.hasOwn(result,'message'))
        && Object.keys(result).length === (cancel ? 8 : 7));
      slot.retire(result.released,cancel);
      return result;
    }
  };
  const {invokeInstalledComputerStatus} = await import('./installedRustActions.ts');
  const request = Object.freeze({action:'stop',workspace:alias,work_id:work,clearRevision,enabled:true});
  return invokeInstalledComputerStatus(config,request,context,host);
}

// A request names exactly one authenticated host slot. A Rust verdict can
// only change this session's membership of that app. No device call, name,
// credential, target or mutable session handle is sent to the worker.
export async function computerApp(workspace,config,args,context,observe) {
  const requireApp = ok => {
    if (!ok) throw Object.assign(new Error('Computer session application decision unavailable.'),
      {code:'NATIVE_COMPUTER_APP_UNAVAILABLE',retryable:false});
  };
  const registration = await import('../computer/statusOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const action = args.action, approve = action === 'approve_app';
  requireApp(registration.computerApp === computerApp && role && !context.isolatedExecution
    && (approve || action === 'revoke_app') && typeof observe === 'function'
    && (!args.work_id || String(args.work_id).trim() === work));
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireApp(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  function verify() {
    context.signal?.throwIfAborted();
    requireApp(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && config.computerControl?.enabled === true
      && (String(context.taskId || '').trim() || null) === work && args.action === action);
  }
  verify();
  let slot, finished = false;
  const host = {
    async exchange(message,signal) {
      signal.throwIfAborted();
      verify();
      requireApp(!slot && Object.keys(message).length === 1 && message.ordinal === 0);
      slot = observe();
      return {ordinal:0,named:Boolean(slot.app),member:slot.member,configured:slot.configured,
        count:slot.count,tier:slot.tier,warning:Boolean(slot.warning)};
    },
    async drain() {},
    async finish(body) {
      verify();
      requireApp(slot && !finished);
      finished = true;
      if (approve && !slot.app) {
        requireApp(body.ok === false && body.error === 'approve_app requires a non-empty app name.'
          && Object.keys(body).length === 2);
        throw new Error(body.error);
      }
      const {change,evict,approvedCount,warningSlot,...result} = body;
      requireApp(result.ok === true && result.action === action && result.workspace === alias
        && result.platform === 'linux' && result.approved === approve && evict === !approve
        && Object.keys(result).length === (approve ? 6 : 5)
        && (approve ? result.tier === slot.tier && warningSlot === Boolean(slot.warning)
          : !Object.hasOwn(body,'warningSlot'))
        && (change === 'keep' ? slot.member === approve
          : change === 'add' ? approve && !slot.member : change === 'delete' && !approve && slot.member));
      const delta = slot.configured || change === 'keep' ? 0 : approve ? 1 : -1;
      requireApp(approvedCount === slot.count + delta);
      const approvedApps = slot.apply(change,evict);
      return {...result,app:slot.app,approvedApps,...(warningSlot ? {warning:slot.warning} : {})};
    }
  };
  const {invokeInstalledComputerStatus} = await import('./installedRustActions.ts');
  const request = Object.freeze({action,workspace:alias,work_id:work,clearRevision,enabled:true});
  return invokeInstalledComputerStatus(config,request,context,host);
}

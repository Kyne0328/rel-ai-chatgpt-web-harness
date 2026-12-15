// The authenticated registry retains the opaque session, Playwright handle
// and browser errors. Rust orders each operation and owns its result.
import { installedActionTransport } from './installedActionProtocol.ts';

async function admittedUi(action,workspace,config,args,context,lease) {
  const registration = await import('../computer/uiStopOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = lease?.sessionId;
  const viewport = action === 'viewport';
  function guard(ok) {
    if (!ok) throw Object.assign(new Error('UI ' + action + ' unavailable.'),
      {code:viewport ? 'NATIVE_UI_VIEWPORT_UNAVAILABLE' : 'NATIVE_UI_STOP_UNAVAILABLE',retryable:false});
  }
  guard(role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === action && typeof session === 'string' && session === String(args.sessionId || '').trim()
    && (viewport ? registration.uiViewport === uiViewport && typeof lease.check === 'function' && typeof lease.resize === 'function'
      : registration.uiStop === uiStop && typeof lease.joining === 'function' && typeof lease.close === 'function'));
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action,workspace:alias,work_id:work,clearRevision,
    ...(viewport ? {width:args.width,height:args.height} : {})});
  function verify() {
    context.signal?.throwIfAborted();
    guard(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && (String(context.taskId || '').trim() || null) === work
      && args.action === action && String(args.sessionId || '').trim() === session);
    if (viewport) {
      guard(request.width === args.width && request.height === args.height);
      lease.check();
    }
  }
  verify();
  return {request,verify,guard,alias,session};
}

// A single bounded Playwright primitive. Rust selects the dimensions and
// confirms the measured result. No page URL, session id or handle crosses.
export async function uiViewport(workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session} = await admittedUi('viewport',workspace,config,args,context,lease);
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  let pending, measured, atRisk = false, failure;
  const host = {
    async exchange(message,signal) {
      const {width,height} = message;
      guard(!pending && message.ordinal === 0 && Object.keys(message).length === 3
        && Number.isInteger(width) && width >= 320 && width <= 3840 && width === Math.floor(request.width)
        && Number.isInteger(height) && height >= 240 && height <= 2160 && height === Math.floor(request.height));
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        try { measured = await lease.resize({width,height}); }
        catch (error) { failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(measured?.viewport?.width === width && measured?.viewport?.height === height
        && typeof measured?.url === 'string');
      return {ordinal:0,width:measured.viewport.width,height:measured.viewport.height};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(atRisk && measured && body.ok === true && body.workspace === alias && body.action === 'viewport'
        && Object.keys(body).length === 4 && body.viewport?.width === measured.viewport.width
        && body.viewport?.height === measured.viewport.height && Object.keys(body.viewport).length === 2);
      return {...body,sessionId:session,url:measured.url};
    }
  };
  try {
    return await invokeInstalledUi(config,request,context,host);
  } catch (error) {
    await host.drain();
    if (failure) throw failure;
    if (!atRisk) throw error;
    throw Object.assign(new Error('Unable to confirm UI viewport.'),
      {code:'UI_VIEWPORT_OUTCOME_UNKNOWN',retryable:false});
  }
}

export async function uiStop(workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session} = await admittedUi('stop',workspace,config,args,context,lease);
  let phase = 0, joining, pending, failure, atRisk = false;
  const host = {
    async exchange(message,signal) {
      guard(Object.keys(message).length === 2 && message.ordinal === phase);
      signal.throwIfAborted();
      verify();
      if (phase === 0) {
        guard(message.kind === 'observe');
        joining = lease.joining();
        phase = 1;
        return {ordinal:0,kind:joining ? 'closing' : 'open'};
      }
      guard(phase === 1 && message.kind === (joining ? 'join' : 'close'));
      phase = 2;
      pending = Promise.resolve().then(() => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        return lease.close();
      }).then(() => 'closed', error => {
        if (!atRisk) throw error;
        failure = error instanceof Error ? error.message : String(error || 'unknown error');
        return 'failed';
      });
      const kind = await pending;
      signal.throwIfAborted();
      verify();
      phase = 3;
      return {ordinal:1,kind};
    },
    async drain() { await pending; },
    async finish(body) {
      verify();
      guard(phase === 3 && Object.keys(body).length === 4 && body.workspace === alias && body.action === 'stop');
      if (failure !== undefined) {
        guard(body.ok === false && body.closeFailed === true);
        const {ok,workspace,action} = body;
        return {ok,workspace,action,sessionId:session,error:failure};
      }
      guard(body.ok === true && body.status === 'stopped');
      return {...body,sessionId:session};
    }
  };
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  try {
    return await invokeInstalledUi(config,request,context,host);
  } catch (error) {
    if (!atRisk) throw error;
    await host.drain();
    throw Object.assign(new Error('Unable to confirm UI session teardown.'),
      {code:'UI_STOP_OUTCOME_UNKNOWN',retryable:false});
  }
}

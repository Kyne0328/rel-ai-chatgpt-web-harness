// Existing Browser registry keeps exact tab and handoff custody. Locator
// and frame values, key and input, URL and title never go to the Rust child.
import { isDeepStrictEqual } from 'node:util';
import { publicTarget } from '../browser/playwrightPrimitives.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

const verbs = new Set(['click','fill','press','select','hover','wait']);
const kinds = new Set(['role','text','label','placeholder','testid','css']);
const states = new Set(['visible','hidden','attached','detached']);
const targets = new Set(['by','value','name','index','exact','frame']);
const frames = new Set(['by','value','index','exact']);

function guard(ok) {
  if (!ok) throw Object.assign(new Error('Browser interaction unavailable.'),
    {code:'NATIVE_BROWSER_INTERACT_UNAVAILABLE',retryable:false});
}

export async function browserInteract(workspace,config,args,context,lease) {
  const registration = await import('../browser/interactOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = lease.session, tabId = lease.tabId;
  const {tabId:tabInput, interaction, input, key, selectValue, state, timeoutMs:timeoutInput} = args;
  const target = Object.freeze({...args.target, ...(args.target?.frame
    ? {frame:Object.freeze({...args.target.frame})} : {})});
  const frame = target.frame?.by ?? null;
  const waitState = interaction === 'wait' ? state ?? 'visible' : null;
  const operandPresent = interaction === 'press' ? Boolean(String(key || '').trim())
    : interaction === 'select' ? selectValue != null : null;
  function verifyScope() {
    context.signal?.throwIfAborted();
    lease.check();
    guard(registration.browserInteract === browserInteract && role && !context.isolatedExecution
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && (String(context.taskId || '').trim() || null) === work
      && (!args.work_id || String(args.work_id).trim() === work)
      && args.action === 'interact' && typeof session === 'string' && String(args.sessionId || '').trim() === session
      && typeof tabId === 'string' && args.tabId === tabInput && args.interaction === interaction
      && args.input === input && args.key === key && args.selectValue === selectValue
      && args.state === state && args.timeoutMs === timeoutInput && isDeepStrictEqual(args.target,target));
  }
  verifyScope();
  // Public input already uses these exact closed schema enums. Reject any
  // internal or changed shape rather than forwarding it to a generic driver.
  guard(verbs.has(interaction) && kinds.has(target.by) && typeof target.value === 'string' && target.value.length > 0
    && Object.keys(target).every(k => targets.has(k))
    && (waitState === null || states.has(waitState))
    && (!target.frame || ((frame === 'url' || frame === 'name') && typeof target.frame.value === 'string'
      && Object.keys(target.frame).every(k => frames.has(k)))));
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch(), rawTimeout = Number(timeoutInput);
  function verify() {
    verifyScope();
    guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0 && clearRevision === epoch()));
  }
  verify();
  const request = Object.freeze({action:'interact',workspace:alias,work_id:work,clearRevision,
    interaction,by:target.by,frame,state:interaction === 'wait' ? state ?? null : null,operandPresent,
    timeoutMs:Number.isFinite(rawTimeout) ? rawTimeout : null});
  const expected = Object.freeze({ordinal:0,interaction,by:target.by,frame,state:waitState,
    operandPresent,timeoutMs:lease.timeout()});
  const {invokeInstalledBrowserInteract} = await import('./installedRustActions.ts');
  let pending, response, failure, atRisk = false;
  const host = {
    checkBrowserInteract:verify,
    async exchange(order,signal) {
      guard(!pending && isDeepStrictEqual(order,expected));
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        try {
          response = await lease.perform({interaction,target,input,key,selectValue,state:waitState},order.timeoutMs,signal);
        } catch (error) {
          if (!signal.aborted) failure = error;
          throw error;
        }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(operandPresent !== false && response?.interaction === interaction
        && isDeepStrictEqual(response.target,publicTarget(target))
        && typeof response.url === 'string' && typeof response.title === 'string'
        && (!Object.hasOwn(response,'frames') || Array.isArray(response.frames)));
      return expected;
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(response && Object.keys(body).length === 4 && body.ok === true && body.workspace === alias
        && body.action === 'interact' && body.interaction === interaction);
      const slot = lease.metadata();
      guard(slot.sessionId === session && slot.tabId === tabId);
      return {...body,...slot,url:response.url,title:response.title,target:response.target,
        ...(Object.hasOwn(response,'frames') ? {frames:response.frames} : {})};
    }
  };
  try { return await invokeInstalledBrowserInteract(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (!atRisk) throw error;
    if (failure) {
      // Preserve the stock driver error only when the original operation
      // still owns the page. A changed scope cannot confirm no effect.
      try { verify(); } catch { failure = undefined; }
      if (failure) throw failure;
    }
    throw Object.assign(new Error('Browser interaction could not be confirmed. Inspect the existing tab before retrying.'),
      {code:'BROWSER_INTERACT_OUTCOME_UNKNOWN',retryable:false});
  }
}

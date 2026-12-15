// Private host slots for installed Compose. Neither guest code, arguments,
// credentials nor result bytes travel through the decision channel. Rust
// may consume the current slot, never supply a different effect or identity.
import { Worker } from 'node:worker_threads';
import { randomUUID } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { combineAbortSignals } from '../abortSignals.js';
import { getToolSchemas } from '../tools/schema.js';
import { resolveToolOperation } from '../tools/actionCatalog.js';
import { serializeToolError } from '../tools/errors.js';
import { resolveWorkspace } from '../config.js';
import { installedActionTransport } from './installedActionProtocol.ts';
import { outputSpillOwner, retainOutputStreams } from '../outputSpill.js';
import { COMPOSITION_LIMITS as limits, WORK_ACTIONS, RECEIPT_FIELDS, imageKey, visitImages, principalFingerprint } from '../tools/compositionSlots.js';

const leases = new Map();
function requireTurn(value) {
  if (!value) throw Object.assign(new Error('The installed Compose turn is unavailable.'),
    {code:'NATIVE_COMPOSE_UNAVAILABLE',retryable:false});
}
function exact(value, keys) {
  requireTurn(value && typeof value === 'object' && !Array.isArray(value)
    && Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value,key)));
}

function callSlot(message,config,alias,work) {
  const {id,name:tool,json} = message;
  const request = {id,tool,bytes:Buffer.byteLength(json),action:null,validObject:false,
    complete:false,workConflict:false,workspaceConflict:false,resolutionFailed:false};
  const slot = {request};
  if (request.bytes > limits.argumentBytes) return slot;
  try {
    const args = JSON.parse(json);
    if (!args || typeof args !== 'object' || Array.isArray(args)) return slot;
    request.validObject = true;
    slot.args = args;
    const resolved = resolveToolOperation(tool,args);
    if (!resolved) return slot;
    request.action = resolved.action;
    request.complete = args.complete === true;
    request.workConflict = (args.work_id != null && args.work_id !== (work || '')) || Boolean(work && args.independent === true);
    request.workspaceConflict = Boolean(alias && args.workspace && resolveWorkspace(config,args.workspace).alias !== alias);
  } catch (error) {
    slot.error = error;
    request.resolutionFailed = true;
  }
  return slot;
}

function emitted(message,authorized) {
  const {kind:output,json} = message;
  const event = {kind:'emit',output,bytes:Buffer.byteLength(json),authorized:false};
  if (output === 'text') return {event,value:{type:'text',text:json}};
  try {
    const value = JSON.parse(json), candidate = value?.image || value;
    if (output === 'image' && authorized.has(imageKey(candidate))) {
      event.authorized = true;
      return {event,value:{type:'image',image:{data:candidate.data,mimeType:candidate.mimeType}}};
    }
  } catch { /* Never expose an unrecognized image to an emit permit. */ }
  return {event};
}

function complete(slot,value) {
  const fields = {};
  if (typeof value?.errorCode === 'string') fields.errorCode = value.errorCode;
  for (const key of RECEIPT_FIELDS) {
    if (['string','number','boolean'].includes(typeof value?.[key]) || value?.[key] === null) fields[key] = value[key];
  }
  slot.fields = fields;
  slot.result = {bytes:0,dispatched:slot.dispatched === true,toolOk:value?.ok !== false,
    commandFailed:value?.commandSucceeded === false,validationFailed:value?.validationStatus === 'failed',serializationFailed:false};
  try {
    const json = JSON.stringify(value);
    slot.result.bytes = Buffer.byteLength(json);
    if (slot.result.bytes <= limits.resultBytes) return {json,value};
  } catch { slot.result.serializationFailed = true; }
  return {};
}

export async function composeTools(config,args = {},context = {}) {
  const registration = await import('../tools/composition.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = args.workspace || '', work = String(context.taskId || '').trim() || null;
  requireTurn(registration.composeTools === composeTools && role && !context.isolatedExecution
    && typeof context.invokeTool === 'function' && (!alias || context.authorizedWorkspaces?.includes(alias))
    && (!args.work_id || String(args.work_id).trim() === work));
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireTurn(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const key = principalFingerprint(principal);
  const activeRuns = [...leases.values()].reduce((a,b) => a+b,0), principalRuns = leases.get(key) || 0;
  const request = Object.freeze({workspace:alias,work_id:work,clearRevision,
    sourceBytes:typeof args.code === 'string' && args.code.trim() ? Buffer.byteLength(args.code) : 0,
    timeoutMs:Number(args.timeoutMs) || 60_000, activeRuns,principalRuns});
  const checked = () => {
    requireTurn(context.principal === principal && installedActionTransport(principal) === role
      && (!alias || context.authorizedWorkspaces?.includes(alias)) && (String(context.taskId || '').trim() || null) === work
      && clearRevision === epoch());
  };
  // Atomically reserve in the one server process, before awaiting a child.
  const reserved = activeRuns < limits.activeRuns && principalRuns < limits.principalRuns;
  if (reserved) leases.set(key,principalRuns+1);
  function release() {
    if (!reserved) return;
    const left = leases.get(key)-1;
    if (left) leases.set(key,left); else leases.delete(key);
  }
  const controller = new AbortController();
  const started = Date.now(), compositionId = 'compose_' + randomUUID();
  const deadlineAtMs = Math.min(started + request.timeoutMs,context.deadlineAtMs || Infinity);
  const slots = [], outputs = [], events = [], pending = new Set(), authorized = new Set();
  let worker, timer, turnSignal, notify, drain, current, errorText, sealed, compositionOutputRef;
  let sequence = 0, terminal = false, queuedOutputBytes = 0, queuedArgBytes = 0;
  function post(event) {
    if (terminal || drain) return;
    events.push(event);
    notify?.();
  }
  function terminalEvent(code,error) {
    if (terminal || drain) return;
    post({type:'done',code,error});
    terminal = true;
  }
  function wakeAbort() {
    terminalEvent('COMPOSITION_CANCELLED','Composition was cancelled or reached its deadline. Inspect child receipts before retrying.');
    notify?.();
  }
  function launch() {
    const tools = getToolSchemas().filter(tool => tool.name !== 'relai_compose')
      .map(({name,description,inputSchema,annotations}) => ({name,description,inputSchema,annotations}));
    worker = new Worker(new URL('../tools/compositionWorker.js',import.meta.url),{
      workerData:{code:args.code,tools,limits},execArgv:[],
      resourceLimits:{maxOldGenerationSizeMb:128,maxYoungGenerationSizeMb:16,stackSizeMb:4}
    });
    worker.on('error',() => terminalEvent('COMPOSITION_RUNTIME_ERROR','The isolated JavaScript worker failed.'));
    worker.on('exit',() => terminalEvent('COMPOSITION_RUNTIME_ERROR','The JavaScript worker exited before returning a result.'));
    worker.on('message',message => {
      if (terminal || drain) return;
      if (message.type === 'done') return terminalEvent(message.errorCode,message.error);
      // Bound queued slots even when the guest sends many messages before
      // the next permit. The first overflowing slot still goes to Rust.
      if (message.type === 'emit') queuedOutputBytes += Buffer.byteLength(message.json);
      if (message.type === 'call') queuedArgBytes += Buffer.byteLength(message.json);
      post(message);
      if (queuedOutputBytes > limits.outputBytes || queuedArgBytes > limits.calls * limits.argumentBytes
        || events.length > limits.calls * 2 + limits.outputItems) {
        terminal = true;
        void worker.terminate();
      }
    });
    timer = setTimeout(() => terminalEvent('COMPOSITION_TIME_LIMIT','Composition wall-clock deadline exceeded.'),
      Math.max(1,deadlineAtMs-Date.now()));
  }
  async function observe() {
    if (!events.length) await new Promise(resolve => { notify = resolve; });
    notify = undefined;
    turnSignal.throwIfAborted();
    if (Date.now() >= deadlineAtMs) {
      errorText = 'Composition wall-clock deadline exceeded.';
      return {kind:'done',code:'COMPOSITION_TIME_LIMIT'};
    }
    const event = events.shift();
    requireTurn(event);
    if (event.type === 'call') {
      current = callSlot(event,config,alias,work);
      return {kind:'call',request:current.request};
    }
    if (event.type === 'emit') {
      current = emitted(event,authorized);
      return current.event;
    }
    if (event.type === 'result') {
      current = event;
      return {kind:'result',id:event.id,result:slots[event.id-1].result};
    }
    requireTurn(event.type === 'done');
    errorText = event.error || event.code;
    return {kind:'done',code:event.code};
  }
  function runSlot(slot,deny) {
    const {id,tool,action} = slot.request;
    const signal = combineAbortSignals(turnSignal,controller.signal);
    async function execute() {
      try {
        if (deny !== null) throw deny === 'resolution' ? slot.error : new Error(deny);
        // Defend the capability boundary independently of the response plan.
        // Never accept replacement arguments or switch an existing Work.
        requireTurn(slot.args && !slot.error && action !== null && tool !== 'relai_compose'
          && !(tool === 'relai_work' && !WORK_ACTIONS.includes(action))
          && !(tool === 'relai_validate' && slot.args.complete === true)
          && !slot.request.workConflict && !slot.request.workspaceConflict);
        const child = {...(alias ? {workspace:alias} : {}),...slot.args,
          ...(work ? {work_id:work} : args.independent === true ? {independent:true} : {})};
        checked();
        signal.throwIfAborted();
        requireTurn(Date.now() < deadlineAtMs && !drain);
        slot.dispatched = true;
        return await context.invokeTool(tool,child,{signal,deadlineAtMs,requestId:compositionId + ':' + id});
      } catch (error) { return serializeToolError(tool,error); }
    }
    const operation = execute().then(value => {
      const selected = complete(slot,value);
      post({type:'result',id,...selected});
    }).catch(() => terminalEvent('COMPOSITION_BRIDGE_ERROR','A child result could not be serialized. Inspect its existing receipt.'));
    pending.add(operation);
    void operation.finally(() => pending.delete(operation));
  }
  function stop() {
    if (!drain) drain = (async () => {
      clearTimeout(timer);
      terminal = true;
      turnSignal?.removeEventListener('abort',wakeAbort);
      controller.abort();
      notify?.();
      await worker?.terminate();
      if (pending.size) {
        let settle;
        await Promise.race([Promise.allSettled([...pending]),new Promise(resolve => { settle = setTimeout(resolve,limits.settlementMs); })]);
        clearTimeout(settle);
      }
      return slots.map(slot => slot.result || null);
    })();
    return drain;
  }
  function outcome(value) {
    if (value.ok === true) return {ok:true};
    requireTurn(value.ok === false && typeof value.errorCode === 'string' && typeof value.error === 'string' && value.retryable === false);
    return {ok:false,errorCode:value.errorCode,error:value.error || errorText || value.errorCode,retryable:false};
  }
  function receipts(calls) {
    requireTurn(calls.length === slots.length);
    return calls.map((row,index) => {
      const slot = slots[index];
      requireTurn(row.id === index+1 && row.tool === slot.request.tool && row.dispatched === slot.dispatched
        && row.action === (slot.request.action ?? undefined) && ['completed','failed','pending'].includes(row.status));
      return {...row,...(row.status === 'pending' ? {} : slot.fields)};
    });
  }
  const host = {
    async exchange(message,signal) {
      exact(message,['ordinal','command']);
      const {ordinal,command} = message;
      requireTurn(ordinal === sequence++ && !sealed && (!turnSignal || turnSignal === signal));
      turnSignal = signal;
      turnSignal.throwIfAborted();
      checked();
      const slot = current;
      current = undefined;
      if (command.op === 'start') {
        exact(command,['op','timeoutMs']);
        requireTurn(ordinal === 0 && reserved && request.sourceBytes > 0 && request.sourceBytes <= limits.sourceBytes
          && command.timeoutMs === request.timeoutMs && command.timeoutMs <= limits.wallMs);
        turnSignal.addEventListener('abort',wakeAbort,{once:true});
        launch();
      } else if (command.op === 'stop') {
        exact(command,['op']);
        requireTurn(worker && !drain);
        return {ordinal,event:{kind:'settled',results:await stop()}};
      } else if (command.op === 'retain') {
        exact(command,['op','outcome','calls','outputs','retain']);
        const owner = outputSpillOwner({taskId:work,workspace:alias,principal});
        requireTurn(drain && command.outputs === outputs.length && command.retain === Boolean(owner && (outputs.length || slots.length)));
        const calls = receipts(command.calls);
        sealed = {command,calls};
        let complete = true;
        if (command.retain) {
          const retained = {stdout:JSON.stringify({version:1,compositionId,...outcome(command.outcome),outputs,calls})};
          await retainOutputStreams(config,owner,retained);
          compositionOutputRef = retained.stdoutOutputRef;
          complete = Boolean(compositionOutputRef && !retained.stdoutSpillTruncated && !retained.outputFinalizationTimedOut);
        }
        sealed.complete = complete;
        return {ordinal,event:{kind:'retained',complete}};
      } else {
        requireTurn(worker && slot && !drain);
        if (command.op === 'call') {
          exact(command,['op','id','deny']);
          requireTurn(slot.request && command.id === slots.length+1 && command.id === slot.request.id
            && slots.length < limits.calls && pending.size < limits.concurrentCalls
            && (command.deny === null || typeof command.deny === 'string'));
          slots.push(slot);
          runSlot(slot,command.deny);
        } else if (command.op === 'emit') {
          exact(command,['op','slot']);
          requireTurn(slot.value && slot.event?.kind === 'emit' && command.slot === outputs.length+1);
          outputs.push(slot.value);
        } else {
          exact(command,['op','id']);
          requireTurn(command.op === 'deliver' && slot.type === 'result' && slot.id === command.id && typeof slot.json === 'string');
          visitImages(slot.value,key => authorized.add(key));
          worker.postMessage({type:'result',id:command.id,json:slot.json});
        }
      }
      return {ordinal,event:await observe()};
    },
    drain:stop,
    async finish(body) {
      checked();
      if (!worker) {
        requireTurn(body.ok === false && ['COMPOSITION_SOURCE_LIMIT','COMPOSITION_BUSY'].includes(body.errorCode));
        return outcome(body);
      }
      requireTurn(sealed && body.ok === body.outcome.ok && isDeepStrictEqual(body.calls,sealed.command.calls)
        && body.outputs === outputs.length && (sealed.complete ? isDeepStrictEqual(body.outcome,sealed.command.outcome)
          : body.outcome.errorCode === 'COMPOSITION_OUTPUT_RETENTION_FAILED'));
      return {...outcome(body.outcome),compositionId,...(alias ? {workspace:alias} : {}),
        ...(compositionOutputRef ? {compositionOutputRef} : {}),outputs,calls:sealed.calls,durationMs:Date.now()-started,
        summary:body.summary,unsettledCalls:body.unsettledCalls,...(body.ok ? {} : {nextAction:body.nextAction})};
    }
  };
  try {
    const {invokeInstalledCompose} = await import('./installedRustActions.ts');
    return await invokeInstalledCompose(config,request,context,host);
  } catch (error) {
    await stop();
    if (!slots.some(slot => slot.dispatched)) throw error;
    // Lost owner after a child ran: no replay, no alternate coordinator and
    // no positive result. Preserve the original effects' receipts only.
    checked();
    return {ok:false,errorCode:'NATIVE_COMPOSE_OUTCOME_UNKNOWN',retryable:false,
      error:'The Compose owner was lost after dispatch. Inspect the original child receipts before retrying.',
      compositionId,...(alias ? {workspace:alias} : {}),outputs:[],calls:slots.map(({request,dispatched,fields}) => ({
        id:request.id,tool:request.tool,...(dispatched ? {dispatched:true} : {}),status:'pending',...fields
      })),unsettledCalls:slots.length,durationMs:Date.now()-started,
      nextAction:'Already-dispatched actions are not rolled back. Inspect child receipts and current state before retrying.'};
  } finally {
    await stop();
    if (pending.size) void Promise.allSettled([...pending]).then(release); else release();
  }
}

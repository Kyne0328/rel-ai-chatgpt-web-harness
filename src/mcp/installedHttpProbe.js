// The authenticated Work queue already admitted this read-only operation.
// The service retains its only configured origin and the caller's route.
// The native owner may ask for an ordinal, never an arbitrary URL, header,
// credential or body. Redirect authority never leaves this one call.
import fs from 'node:fs';
import { localConnectionTarget } from '../bridge/httpEndpoint.js';
import { installedActionTransport } from './installedActionProtocol.ts';

const WINDOW = 16 * 1024;
const EMPTY = Buffer.alloc(0);
function requireTurn(valid) {
  if (!valid) throw Object.assign(new Error('The admitted HTTP probe is unavailable.'),{
    code:'NATIVE_HTTP_PROBE_UNAVAILABLE',retryable:false
  });
}

export async function relaiHttpProbe(workspace,config,args = {},context = {}) {
  const registration = await import('../bridge/httpProbe.js');
  const role = installedActionTransport(context.principal);
  const work = String(context.taskId || '').trim() || null;
  const alias = workspace.alias;
  requireTurn(registration.relaiHttpProbe === relaiHttpProbe && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work));
  const { observeTaskHistoryClearRevision } = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireTurn(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const stat = fs.statSync(workspace.path,{bigint:true});
  const route = String(args.route || '').trim();
  const prefix = Array.from({length:Math.min(route.length,2)},(_,i) => route.charCodeAt(i));
  const timeoutMs = Number.isFinite(args.timeoutMs) ? args.timeoutMs : null;
  const request = Object.freeze({action:'http',workspace:alias,work_id:work,clearRevision,
    rootIdentity:[String(stat.dev),String(stat.ino)],prefix,timeoutMs});
  function verify() {
    const now = fs.statSync(workspace.path,{bigint:true});
    requireTurn(now.isDirectory() && now.dev === stat.dev && now.ino === stat.ino
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && installedActionTransport(context.principal) === role && clearRevision === epoch()
      && (String(context.taskId || '').trim() || null) === work);
  }

  const controller = new AbortController();
  let timer,network,origin,current,response,reader,pending,error;
  let next = 0, hop = -1, windows = 0, total = 0, rest = EMPTY, state = 'initial';
  async function bodyWindow() {
    reader ??= response.body?.getReader();
    const bytes = Buffer.alloc(WINDOW);
    let length = 0;
    while (reader && length < WINDOW) {
      network.throwIfAborted();
      if (!rest.length) {
        const {value,done} = await reader.read();
        if (done) break;
        rest = value;
      }
      const count = Math.min(rest.length,WINDOW-length);
      bytes.set(rest.subarray(0,count),length);
      length += count;
      rest = rest.subarray(count);
    }
    windows++;
    total += length;
    const done = length < WINDOW;
    state = done ? 'complete' : 'sampling';
    return {kind:'sample',data:bytes.subarray(0,length).toString('base64'),done};
  }

  async function remainingCount() {
    let bytes = rest.length;
    rest = EMPTY;
    while (true) {
      network.throwIfAborted();
      const {value,done} = await reader.read();
      if (done) break;
      bytes += value.byteLength;
      requireTurn(Number.isSafeInteger(bytes + total));
    }
    state = 'complete';
    total += bytes;
    return {kind:'tail',bytes};
  }

  async function observe(message,signal) {
    const {phase,ordinal} = message;
    requireTurn(Object.keys(message).length === 4 && ordinal === next++ && ordinal <= 16
      && message.timeoutMs === Math.trunc(Math.min(600000,Math.max(1000,timeoutMs ?? 30000)))
      && message.hop === (phase === 'target' || phase === 'redirect' ? hop+1 : hop));
    signal.throwIfAborted();
    if (phase === 'target' || phase === 'redirect') {
      if (phase === 'target') {
        requireTurn(state === 'initial' && route.startsWith('/') && !route.startsWith('//'));
        const base = new URL(localConnectionTarget().baseUrl);
        origin = base.origin;
        current = new URL(route,base);
        network = AbortSignal.any([signal,controller.signal]);
        timer = setTimeout(() => controller.abort(),message.timeoutMs);
        timer.unref();
      } else {
        requireTurn(state === 'headers' && hop < 5 && response.status >= 300 && response.status < 400
          && response.headers.get('location'));
        current = new URL(response.headers.get('location'),current);
        await response.body?.cancel().catch(() => {});
        response = undefined;
      }
      hop++;
      const same = current.origin === origin;
      state = same ? 'resolved' : 'refused';
      return {kind:'target',same};
    }
    if (phase === 'get') {
      requireTurn(state === 'resolved' && current.origin === origin && hop >= 0 && hop <= 5);
      state = 'fetching';
      network.throwIfAborted();
      // No transport headers or credentials are inherited. WHATWG fetch
      // rejects credentialed URLs; never echo URL userinfo in its error.
      if (current.username || current.password) throw new Error('fetch failed');
      response = await fetch(current.href,{signal:network,redirect:'manual',credentials:'omit'});
      state = 'headers';
      return {kind:'headers',status:response.status,location:Boolean(response.headers.get('location')),
        media:(response.headers.get('content-type') || '').slice(0,32)};
    }
    if (phase === 'sample') {
      requireTurn((state === 'headers' || state === 'sampling') && windows < 4);
      return bodyWindow();
    }
    requireTurn(phase === 'tail' && state === 'sampling' && windows === 4);
    return remainingCount();
  }

  const host = {
    exchange(message,signal) {
      pending = (async () => {
        verify();
        try {
          const observation = await observe(message,signal);
          signal.throwIfAborted();
          return {ordinal:message.ordinal,observation};
        } catch (cause) {
          signal.throwIfAborted();
          if (cause?.code === 'NATIVE_HTTP_PROBE_UNAVAILABLE') throw cause;
          // Keep the original local exception at the transport; do not
          // disclose URL, header values or network errors on the private wire.
          error = cause;
          state = 'failed';
          return {ordinal:message.ordinal,observation:{kind:'failed'}};
        }
      })();
      return pending;
    },
    async drain() {
      clearTimeout(timer);
      controller.abort();
      await pending;
      if (reader) await reader.cancel().catch(() => {});
      else await response?.body?.cancel().catch(() => {});
    },
    async finish(body) {
      verify();
      requireTurn(body.workspace === alias && typeof body.ok === 'boolean');
      if (typeof body.invalid === 'string') {
        requireTurn(!body.ok && (state === 'initial' || state === 'refused'));
        throw new Error(body.invalid);
      }
      if (body.reachable === false) {
        requireTurn(!body.ok && typeof body.error === 'string');
        if (body.error === 'transport') {
          requireTurn(state === 'failed' && error);
          if (hop < 0) throw error;
          return {ok:false,workspace:alias,route,reachable:false,error:error.message};
        }
        requireTurn(body.hop === hop && (state === 'refused' || state === 'headers'));
        return {ok:false,workspace:alias,route,reachable:false,error:body.error};
      }
      requireTurn((state === 'complete' || state === 'headers') && body.hop === hop && body.reachable === true
        && body.ok === response.ok && body.statusCode === response.status && body.responseBytes === total
        && typeof body.title === 'string' && body.title.length <= 65536 && current.origin === origin);
      return {ok:body.ok,workspace:alias,route,reachable:body.reachable,statusCode:body.statusCode,
        finalUrl:response.url || current.href,responseBytes:body.responseBytes,title:body.title};
    }
  };
  const { invokeInstalledHttpProbe } = await import('./installedRustActions.ts');
  return invokeInstalledHttpProbe(config,request,context,host);
}

// The same authenticated host retains the worker, provider session, and
// display slots. Neither a filesystem path nor a provider command can be
// selected by a private Inspect message.
import { repositoryIntelligence } from '../repository/intelligence/service.js';
import { inspectScope, requireTurn } from './installedInspectReadiness.js';
import { symbolObservationTurn } from './installedInspectSymbol.js';

export function inspectLocationTurn({args,request,alias,verify,observe,symbolTurn,project,finish}) {
  const cancel = new AbortController();
  let pending, provider, failed, asked = false;
  async function exchange(message, signal) {
    signal.throwIfAborted();
    verify();
    requireTurn(!asked && !failed);
    const {ordinal,anchor,slot} = message;
    if (!Object.hasOwn(message,'anchor')) {
      requireTurn(symbolTurn);
      return symbolTurn.exchange(message,signal);
    }
    requireTurn(Object.keys(message).length === 3 && Object.hasOwn(message,'slot')
      && ordinal === (symbolTurn ? request.secondaryIdentities.length + 2 : 0));
    let position;
    if (request.location) {
      requireTurn(anchor === 'explicit' && slot === null && (!symbolTurn || symbolTurn.sealed()));
      position = {path:String(args.path),line:Number(args.line),column:Number(args.column)};
    } else {
      requireTurn(symbolTurn && anchor === 'definition');
      const row = symbolTurn.firstDefinition(slot);
      position = {path:row.path,line:Number(row.line || 1),column:Number(row.column || 0) + 1};
    }
    asked = true;
    try {
      provider = await observe(position,AbortSignal.any([signal,cancel.signal]));
    } catch (error) {
      signal.throwIfAborted();
      failed = error;
      return {ordinal,observation:{kind:'failed'}};
    }
    signal.throwIfAborted();
    verify();
    requireTurn(typeof provider?.available === 'boolean');
    const observation = {kind:'provider',available:provider.available,
      provider:provider.provider ?? null,status:Boolean(provider.status),detail:Boolean(provider.error || provider.reason)};
    return {ordinal,observation:project ? project(observation,provider) : observation};
  }
  return {
    async exchange(message,signal) {
      pending = exchange(message,signal);
      return pending;
    },
    async drain() {
      cancel.abort();
      await Promise.all([pending,symbolTurn?.drain()]);
    },
    async finish(body) {
      verify();
      requireTurn(body.workspace === alias);
      if (failed) {
        requireTurn(body.ok === false && body.providerFailed === true);
        throw failed;
      }
      return finish(body, provider);
    }
  };
}

export function providerEvidence(evidence, provider) {
  const detail = provider?.error || provider?.reason;
  requireTurn(evidence && typeof evidence.fallbackUsed === 'boolean' && Array.isArray(evidence.supporting)
    && Object.keys(evidence).every(key => ['mode','primary','authority','supporting','fallbackUsed','providerStatus','fallbackReason'].includes(key))
    && (provider?.status ? evidence.providerStatus === true : !Object.hasOwn(evidence,'providerStatus'))
    && (evidence.fallbackReason !== 'provider-detail' || detail));
  return {...evidence,
    ...(evidence.providerStatus ? {providerStatus:provider.status} : {}),
    ...(evidence.fallbackReason === 'provider-detail' ? {fallbackReason:detail} : {})};
}

export async function inspectHover(workspace,config,args,context,{observe,options}) {
  const registration = await import('../repository/intelligence/publicHover.js');
  requireTurn(registration.inspectHover === inspectHover && args.action === 'hover' && typeof observe === 'function'
    && (!args.symbol || (typeof args.symbol === 'string' && args.symbol.length <= 512)));
  const {request,verify,alias} = await inspectScope(workspace,config,args,context);
  const symbolTurn = args.symbol ? symbolObservationTurn(args,request,verify,alias,
    (query,signal) => repositoryIntelligence.symbolFacts(workspace,config,query,{...options,signal})) : null;
  const host = inspectLocationTurn({args,request,verify,alias,symbolTurn,observe,
    async finish(body,provider) {
      const native = symbolTurn ? await symbolTurn.finish(body.indexResult) : null;
      requireTurn(body.ok === true && Boolean(native) === Boolean(body.indexResult));
      const {result} = body;
      const intelligence = providerEvidence(result?.intelligence,provider);
      if (result.ok === false) {
        requireTurn(!native && provider?.available === false && intelligence.primary === 'none'
          && intelligence.fallbackUsed && typeof result.error === 'string');
        return {ok:false,error:result.error === 'provider-detail' ? provider.error || provider.reason : result.error,intelligence};
      }
      requireTurn(result.ok === true && result.action === 'hover' && result.workspace === alias);
      if (result.fallbackResultKind === 'symbol') {
        requireTurn(native && intelligence.primary === 'relai-native' && intelligence.fallbackUsed && !provider?.available
          && (provider || (!request.location && native.definitions.length === 0)));
        return {...native,action:result.action,fallbackResultKind:result.fallbackResultKind,intelligence};
      }
      const definitions = native?.definitions || [];
      requireTurn(result.hover === true && provider?.available && result.definitions === definitions.length
        && intelligence.primary === provider.provider && intelligence.authority === 'language-server' && !intelligence.fallbackUsed);
      return {ok:true,workspace:alias,action:result.action,symbol:args.symbol || native?.symbol,
        hover:provider.result,definitions,intelligence};
    }
  });
  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,request,context,host);
}

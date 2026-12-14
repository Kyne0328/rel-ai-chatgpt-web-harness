// The public symbol owner is the installed Rust action. Only a single
// generation-checked index lookup is admitted, after the existing Work lease.
// The index worker never receives the principal or the private action pipe.
import { simpleSymbol } from '../repository/intelligence/languages.js';
import { mergedItemKey } from '../repository/intelligence/service.js';
import { inspectScope, requireTurn } from './installedInspectReadiness.js';

export async function inspectSymbol(workspace,config,args,context,observe) {
  const registration = await import('../repository/intelligence/publicSymbol.js');
  requireTurn(registration.inspectSymbol === inspectSymbol && args.action === 'symbol'
    && typeof args.symbol === 'string' && args.symbol.length <= 512 && typeof observe === 'function');
  const {request,verify,alias} = await inspectScope(workspace,config,args,context);
  const host = symbolObservationTurn(args,request,verify,alias,observe);
  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,request,context,host);
}

// Hover uses the exact same typed pages and hydration, without dispatching
// a second public call or admitting a separate index read.
export function symbolObservationTurn(args,request,verify,alias,observe) {
  const references = args.action === 'references';
  const sourceCount = request.secondaryIdentities.length + 1;
  const limit = Math.floor(request.maxResults ?? 200);
  const symbol = args.symbol.trim();
  const cancel = new AbortController();
  let pages, failed, pending, sealed = false, next = 0;

  // Intern the same opaque row identities used by the other multi-source
  // queries. No host row is selected, ranked or dropped here. At most two
  // arrays of 1000 unsigned decimal IDs fit in one 24 KiB observation.
  const keys = new Map();
  function key(item) {
    const name = mergedItemKey(item);
    if (!keys.has(name)) keys.set(name,keys.size);
    return keys.get(name);
  }

  async function exchange(query,signal) {
    const {ordinal} = query;
    requireTurn(!sealed && !failed && Object.keys(query).length === 4 && ordinal === next++
      && query.limit === limit && query.symbol === symbol && query.simple === simpleSymbol(symbol));
    signal.throwIfAborted();
    if (!ordinal) {
      verify();
      try {
        pages = await observe({symbol:query.symbol,simple:query.simple,limit:query.limit,
          maxFiles:args.maxFiles,refresh:args.refresh},AbortSignal.any([signal,cancel.signal]));
      } catch (error) {
        signal.throwIfAborted();
        failed = error;
        return {kind:'failed'};
      }
      verify();
      requireTurn(Array.isArray(pages) && pages.length === sourceCount);
    }
    if (ordinal === sourceCount) {
      sealed = true;
      return {kind:'sealed'};
    }
    const page = pages[ordinal];
    requireTurn(page?.ok === true && page.workspace === alias && page.action === 'symbol'
      && Array.isArray(page.definitions) && page.definitions.length <= limit
      && Array.isArray(page.references) && page.references.length <= limit);
    return {kind:'source',generation:page.index.generation,definitions:page.definitions.map(key),
      references:page.references.map(key),definitionCount:page.definitionCount,
      referenceCount:page.referenceCount,callCount:page.callCount};
  }

  function display(slots,field) {
    requireTurn(Array.isArray(slots) && slots.length <= limit);
    let previous = -1;
    return slots.map(slot => {
      requireTurn(Array.isArray(slot) && slot.length === 2 && slot.every(Number.isSafeInteger));
      const [source,row] = slot;
      const position = source * limit + row;
      requireTurn(source >= 0 && source < sourceCount && row >= 0 && row < pages[source][field].length
        && position > previous);
      previous = position;
      return pages[source][field][row];
    });
  }

  const host = {
    sealed:() => sealed,
    firstDefinition(slot) {
      requireTurn(sealed && Array.isArray(slot) && slot.length === 2 && slot[1] === 0
        && slot[0] === pages.findIndex(page => page.definitions.length > 0));
      return display([slot],'definitions')[0];
    },
    async exchange(message,signal) {
      pending = exchange(message,signal);
      return {ordinal:message.ordinal,observation:await pending};
    },
    async drain() {
      cancel.abort();
      await pending;
    },
    async finish(body) {
      verify();
      requireTurn(body.workspace === alias);
      if (failed) {
        requireTurn(body.ok === false && body.failed === true);
        throw failed;
      }
      if (!next && body.ok === false && (body.invalid === 'empty' || body.invalid === 'identifier')) {
        throw new Error(body.invalid === 'empty' ? 'relai_inspect action "' + (references ? 'references' : 'symbol') + '" requires symbol.'
          : 'symbol must be a simple code identifier or qualified identifier.');
      }
      requireTurn(sealed && body.ok === true && body.action === (references ? 'references' : 'symbol')
        && body.symbol === (sourceCount > 1 ? args.symbol : symbol)
        && Array.isArray(body.index) && body.index.length === sourceCount
        && pages.every((page,i) => body.index[i] === page.index.generation)
        && [references ? body.matchCount : body.definitionCount,body.referenceCount,body.callCount].every(n => Number.isSafeInteger(n) && n >= 0)
        && body.callCount <= body.referenceCount && typeof body.truncated === 'boolean'
        && (references && sourceCount === 1 ? !Object.hasOwn(body,'next') : typeof body.next === 'string')
        && body.intelligence?.mode === 'native' && body.intelligence.primary === 'relai-native'
        && body.intelligence.authority === 'repository-structural' && body.intelligence.fallbackUsed === false
        && Array.isArray(body.intelligence.supporting) && body.intelligence.supporting.length === 0
        && Object.keys(body.intelligence).length === 5);
      const index = sourceCount === 1 ? pages[0].index
        : {sources:pages.map((page,i) => ({source:i+1,metadata:page.index}))};
      if (references) {
        requireTurn(body.matchCount === body.referenceCount && !Object.hasOwn(body,'definitionCount')
          && !Object.hasOwn(body,'references'));
        return {ok:true,workspace:alias,action:body.action,index,symbol:body.symbol,
          definitions:display(body.definitions,'definitions'),items:display(body.items,'references'),
          matchCount:body.matchCount,referenceCount:body.referenceCount,callCount:body.callCount,
          truncated:body.truncated,...(sourceCount > 1 ? {next:body.next} : {}),intelligence:body.intelligence};
      }
      return {ok:true,workspace:alias,action:body.action,index,symbol:body.symbol,
        definitions:display(body.definitions,'definitions'),definitionCount:body.definitionCount,
        references:display(body.references,'references'),referenceCount:body.referenceCount,
        callCount:body.callCount,truncated:body.truncated,next:body.next,intelligence:body.intelligence};
    }
  };
  return host;
}

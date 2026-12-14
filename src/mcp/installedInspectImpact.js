// The shared repository owner keeps its SQL generation, checks each safe
// path and traverses the importer graph. Only equality IDs and indexed
// reference roles cross the Inspect channel. No path from the child can
// become an input to this worker, including for path-only requests.
import { mergedItemKey } from '../repository/intelligence/service.js';
import { inspectScope, requireTurn } from './installedInspectReadiness.js';

const FIELDS = ['definitions','references','seeds','impactedPaths','affectedTests','importEdges'];
const BLOCK = 512;

export async function inspectImpact(workspace,config,args,context,observe) {
  const registration = await import('../repository/intelligence/publicImpact.js');
  requireTurn(registration.inspectImpact === inspectImpact && args.action === 'impact'
    && (args.symbol === undefined || (typeof args.symbol === 'string' && args.symbol.length <= 512))
    && (args.paths === undefined || (Array.isArray(args.paths) && args.paths.length <= 100
      && args.paths.every(value => typeof value === 'string'))) && typeof observe === 'function');
  const {request,verify,alias} = await inspectScope(workspace,config,args,context);
  const sources = request.secondaryIdentities.length + 1;
  const limit = Math.floor(request.maxResults ?? 200), depth = Math.floor(request.maxDepth ?? 3);
  const symbol = String(args.symbol || '').trim(), paths = args.paths?.slice();
  const cancel = new AbortController();
  let pages, stream, pending, failed, sealed = false, next = 0;

  function* observations() {
    const keys = new Map();
    const id = item => {
      const key = mergedItemKey(item);
      if (!keys.has(key)) keys.set(key,keys.size);
      return keys.get(key);
    };
    for (const {source,result} of pages) {
      requireTurn(result.ok === true && result.action === 'impact' && result.workspace === alias
        && result.maxDepth === depth && FIELDS.every(field => Array.isArray(result[field])));
      yield {kind:'source',source,generation:result.index.generation,
        counts:FIELDS.map(field => result[field].length),referenceCount:result.referenceCount,
        impactedPathCount:result.impactedPathCount,learnedCount:result.validationCommands?.learned?.length ?? 0};
      for (const field of FIELDS) {
        const rows = result[field];
        for (let start=0; start<rows.length; start+=BLOCK) {
          const part = rows.slice(start,start+BLOCK);
          yield {kind:'rows',ids:part.map(id),roles:field === 'references' ? part.map(row => row.classification) : []};
        }
      }
    }
  }

  async function exchange(query,signal) {
    requireTurn(!sealed && !failed && query.ordinal === next++);
    signal.throwIfAborted();
    if (!query.ordinal) {
      requireTurn(Object.keys(query).length === 5 && query.limit === limit && query.depth === depth
        && query.pathCount === request.pathCount && query.symbol === symbol);
      verify();
      try {
        pages = await observe({symbol:query.symbol,paths,maxDepth:query.depth,maxResults:query.limit,
          maxFiles:args.maxFiles,refresh:args.refresh},AbortSignal.any([signal,cancel.signal]));
      } catch (error) {
        signal.throwIfAborted();
        failed = error;
        return {kind:'failed'};
      }
      verify();
      requireTurn(Array.isArray(pages) && pages.length && pages.length <= sources);
      stream = observations();
    } else requireTurn(Object.keys(query).length === 1 && stream);
    const step = stream.next();
    if (!step.done) return step.value;
    sealed = true;
    return {kind:'sealed'};
  }

  function hydrate(slots,field) {
    requireTurn(Array.isArray(slots) && slots.length <= (field === 'seeds' && sources === 1 ? limit+request.pathCount : limit));
    let previous = -1;
    return slots.map(slot => {
      requireTurn(Array.isArray(slot) && slot.length === 2 && slot.every(Number.isSafeInteger));
      const [source,row] = slot;
      const position = source * (limit+request.pathCount) + row;
      requireTurn(source >= 0 && source < pages.length && row >= 0 && row < pages[source].result[field].length
        && position > previous);
      previous = position;
      return pages[source].result[field][row];
    });
  }

  const host = {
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
        throw new Error(body.invalid === 'empty' ? 'relai_inspect action "impact" requires symbol or paths.'
          : 'symbol must be a simple code identifier or qualified identifier.');
      }
      const multi = sources > 1;
      const expectedSymbol = multi ? args.symbol : symbol;
      requireTurn(sealed && body.ok === true && body.action === 'impact'
        && body.symbol === (expectedSymbol || undefined) && body.maxDepth === depth && typeof body.truncated === 'boolean'
        && Array.isArray(body.index) && body.index.length === pages.length && pages.every(({source,result},i) =>
          body.index[i]?.[0] === source && body.index[i]?.[1] === result.index.generation)
        && [body.referenceCount,body.impactedPathCount].every(n => Number.isSafeInteger(n) && n >= 0)
        && body.learnedCount === (multi ? 0 : (pages[0].result.validationCommands?.learned?.length ?? 0))
        && typeof body.next === 'string' && body.intelligence?.mode === 'native'
        && body.intelligence.primary === 'relai-native' && body.intelligence.fallbackUsed === false
        && body.intelligence.authority === 'repository-structural' && Array.isArray(body.intelligence.supporting)
        && !body.intelligence.supporting.length && Object.keys(body.intelligence).length === 5);
      const index = multi ? {sources:pages.map(({source,result}) => ({source,metadata:result.index}))} : pages[0].result.index;
      return {ok:true,workspace:alias,action:body.action,index,...(body.symbol ? {symbol:body.symbol} : {}),
        definitions:hydrate(body.definitions,'definitions'),references:hydrate(body.references,'references'),
        referenceCount:body.referenceCount,calls:hydrate(body.calls,'references'),seeds:hydrate(body.seeds,'seeds'),
        maxDepth:body.maxDepth,impactedPaths:hydrate(body.impactedPaths,'impactedPaths'),
        impactedPathCount:body.impactedPathCount,affectedTests:hydrate(body.affectedTests,'affectedTests'),
        importEdges:hydrate(body.importEdges,'importEdges'),truncated:body.truncated,next:body.next,
        ...(body.learnedCount ? {validationCommands:pages[0].result.validationCommands} : {}),intelligence:body.intelligence};
    }
  };
  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,request,context,host);
}

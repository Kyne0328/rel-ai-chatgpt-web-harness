// The installed owner gets one generation-checked Trace observation. The
// existing graph worker keeps the transaction and the actual display rows;
// only row identities, classification labels and matching paths cross here.
import { simpleSymbol } from '../repository/intelligence/languages.js';
import { mergedItemKey } from '../repository/intelligence/service.js';
import { inspectScope, requireTurn } from './installedInspectReadiness.js';

const columns = ['definitions','references','impactedPaths','affectedTests','importEdges','relatedSymbols'];
const rowFields = {definitions:0,references:1,directCallers:1,importers:1,indirectImpact:2,
  uiSurfaces:2,registrationSurfaces:2,affectedTests:3,importEdges:4,relatedSymbols:5};

export async function inspectTrace(workspace,config,args,context,observe) {
  const registration = await import('../repository/intelligence/publicTrace.js');
  requireTurn(registration.inspectTrace === inspectTrace && args.action === 'trace'
    && typeof args.symbol === 'string' && args.symbol.length <= 512 && typeof observe === 'function');
  const {request,verify,alias} = await inspectScope(workspace,config,args,context);
  const sourceCount = request.secondaryIdentities.length + 1;
  const limit = Math.floor(request.maxResults ?? 200);
  const depth = Math.floor(request.maxDepth ?? 3);
  const symbol = args.symbol.trim();
  const cancel = new AbortController();
  const keys = new Map(), paths = new Map();
  let pages, observations, pending, failed, next = 0, sealed = false;

  function key(item) {
    const name = mergedItemKey(item);
    if (!keys.has(name)) keys.set(name,keys.size + 1);
    return keys.get(name);
  }

  function* facts() {
    let last = 0;
    for (const {source,result} of pages) {
      requireTurn(Number.isSafeInteger(source) && source > last && source <= sourceCount
        && result?.ok === true && result.workspace === alias && result.action === 'trace'
        && columns.every(name => Array.isArray(result[name]) && result[name].length <= limit));
      last = source;
      yield {kind:'source',source,generation:result.index.generation,counts:columns.map(name => result[name].length),
        impacted:result.impactedPathCount,truncated:result.truncated,learned:result.validationCommands?.learned.length ?? 0};
      for (const [column,name] of columns.entries()) {
        const rows = result[name];
        for (let offset = 0; offset < rows.length;) {
          // At most 64 triples and 8k UTF-16 units per 24 KiB frame.
          const cells = [];
          let size = 0;
          for (let i = offset; i < rows.length && cells.length < 64; i++) {
            const row = rows[i];
            const label = column === 1 ? row.classification : column === 2 ? row.path : '';
            requireTurn(typeof label === 'string' && label.length <= 8192);
            if (size + label.length > 8192) break;
            size += label.length;
            let path = 0;
            if (column < 4) {
              const value = column === 3 ? row : row.path;
              requireTurn(typeof value === 'string' && value.length > 0);
              path = key(value);
              paths.set(path,value);
            }
            cells.push([key(row),path,Buffer.from(label,'utf16le').toString('base64')]);
          }
          yield {kind:'rows',column,offset,cells};
          offset += cells.length;
        }
      }
    }
  }

  async function exchange(message,signal) {
    requireTurn(!sealed && !failed && message.ordinal === next++
      && Object.keys(message).length === (message.ordinal === 0 ? 5 : 1));
    signal.throwIfAborted();
    if (message.ordinal === 0) {
      requireTurn(message.symbol === symbol && message.simple === simpleSymbol(symbol)
        && message.limit === limit && message.depth === depth);
      verify();
      try {
        pages = await observe({symbol:message.symbol,simple:message.simple,limit:message.limit,depth:message.depth,
          maxFiles:args.maxFiles,refresh:args.refresh},AbortSignal.any([signal,cancel.signal]));
      } catch (error) {
        signal.throwIfAborted();
        failed = error;
        return {kind:'failed'};
      }
      verify();
      requireTurn(Array.isArray(pages) && pages.length > 0 && pages.length <= sourceCount);
      observations = facts();
    }
    const part = observations.next();
    if (!part.done) return part.value;
    sealed = true;
    return {kind:'sealed'};
  }

  function display(slots,column) {
    requireTurn(Array.isArray(slots) && slots.length <= limit);
    let previous = -1;
    return slots.map(slot => {
      requireTurn(Array.isArray(slot) && slot.length === 2 && slot.every(Number.isSafeInteger));
      const [page,row] = slot;
      const position = page * limit + row;
      requireTurn(page >= 0 && page < pages.length && row >= 0
        && row < pages[page].result[columns[column]].length && position > previous);
      previous = position;
      return pages[page].result[columns[column]][row];
    });
  }

  function names(selected) {
    requireTurn(Array.isArray(selected) && selected.length <= limit && new Set(selected).size === selected.length);
    return selected.map(id => {
      requireTurn(paths.has(id));
      return paths.get(id);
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
        throw new Error(body.invalid === 'empty' ? 'relai_inspect action "trace" requires symbol.'
          : 'symbol must be a simple code identifier or qualified identifier.');
      }
      requireTurn(sealed && body.ok === true && body.action === 'trace'
        && body.symbol === (sourceCount > 1 ? args.symbol : symbol)
        && Array.isArray(body.index) && body.index.length === pages.length
        && pages.every(({source,result},i) => body.index[i]?.length === 2
          && body.index[i][0] === source && body.index[i][1] === result.index.generation)
        && typeof body.next === 'string' && typeof body.truncated === 'boolean'
        && body.learned === (sourceCount === 1 ? pages[0].result.validationCommands?.learned.length ?? 0 : 0)
        && body.intelligence?.mode === 'native' && body.intelligence.primary === 'relai-native'
        && body.intelligence.authority === 'repository-structural' && body.intelligence.fallbackUsed === false
        && Array.isArray(body.intelligence.supporting) && !body.intelligence.supporting.length
        && Object.keys(body.intelligence).length === 5
        && ['definitions','directCalls','imports','impactedPaths','affectedTests'].every(k =>
          Number.isSafeInteger(body.summary?.[k]) && body.summary[k] >= 0)
        && Object.keys(body.summary).length === 5);
      const index = sourceCount === 1 ? pages[0].result.index
        : {sources:pages.map(({source,result}) => ({source,metadata:result.index}))};
      const rows = Object.fromEntries(Object.entries(rowFields).map(([field,column]) =>
        [field,display(body[field],column)]));
      return {ok:true,workspace:alias,action:body.action,index,symbol:body.symbol,...rows,
        definitionPaths:names(body.definitionPaths),recommendedReadOrder:names(body.recommendedReadOrder),
        summary:body.summary,truncated:body.truncated,next:body.next,
        ...(body.learned ? {validationCommands:pages[0].result.validationCommands} : {}),
        intelligence:body.intelligence};
    }
  };
  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,request,context,host);
}

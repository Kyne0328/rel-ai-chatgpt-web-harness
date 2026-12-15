// Installed Related owns no browser, provider, path or data-store capability.
// The authorized service keeps the worker generation and display strings;
// the action receives rank facts and can request only original row ordinals.
import { mergedItemKey } from '../repository/intelligence/service.js';
import { inspectScope, requireTurn } from './installedInspectReadiness.js';

const WINDOW = 96;

// localeCompare depends on the service's ICU tables. Report only collation
// classes, including ties, not ranks, scores or a selected result ordering.
export function collation(values) {
  const classes = new Map();
  let previous, code = 0;
  for (const value of [...new Set(values)].sort((a,b) => a.localeCompare(b))) {
    if (previous !== undefined && previous.localeCompare(value)) ++code;
    classes.set(value,code);
    previous = value;
  }
  return classes;
}

export function observations(sources,alias,limit,action='related') {
  const candidateLimit = Math.min(1000,Math.max(100,limit*20));
  const external = Math.min(1000,limit*(action === 'semantic' ? 20 : 10));
  const keys = new Map(), paths = [];
  const pages = sources.map(({page,verify,display,snippets}) => {
    requireTurn(page?.ok === true && page.workspace === alias && page.action === action
      && Number.isSafeInteger(page.index?.generation) && page.index.generation > 0
      && Array.isArray(page.lists) && page.lists.length === 4);
    const items = [];
    for (const [list,rows] of page.lists.entries()) {
      requireTurn(Array.isArray(rows) && rows.length <= (list === 0 ? 2*external : candidateLimit));
      for (const row of rows) {
        requireTurn(typeof row.path === 'string' && row.path && Array.isArray(row.reasons));
        const path = display(row.path);
        const key = mergedItemKey({path});
        if (!keys.has(key)) keys.set(key,keys.size);
        paths.push(path);
        items.push({list,row,path,id:keys.get(key)});
      }
    }
    return {page,verify,snippets,items,local:collation(items.map(({row}) => row.path)),
      selected:new Set(),files:new Map()};
  });
  const global = collation(paths);
  for (const source of pages) source.global = global;
  return pages;
}

export function windowFacts({page,items,local,global},offset) {
  const {zoekt,fallback} = page;
  return {kind:'rows',generation:page.index.generation,total:items.length,terms:page.hasTerms,
    available:zoekt.available,current:zoekt.current,used:!fallback.skipped,backup:fallback.available,
    rows:items.slice(offset,offset+WINDOW).map(({list,row,path,id}) => ({
      list,id,local:local.get(row.path),global:global.get(path),provider:row.provider,
      // Decimal transport preserves the exact IEEE-754 FTS boost across JSON.
      structural:String(row.structuralScore ?? 0),flow:row.workflow,
      exact:row.reasons.some(reason => reason.startsWith('exact-symbol:'))
    }))};
}

export function expandFile({source,slot,score,contributors},pages) {
  const entry = pages[source];
  requireTurn(entry?.files.has(slot) && Number.isFinite(score) && score >= 0
    && Array.isArray(contributors) && contributors[0] === slot);
  const {path,row,id} = entry.items[slot];
  const parts = contributors.map(i => {
    requireTurn(Number.isSafeInteger(i) && entry.items[i]?.id === id);
    return entry.items[i].row;
  });
  return {path,language:row.language,test:row.test,score,
    providers:[...new Set(parts.map(part => part.provider))],
    reasons:[...new Set(parts.flatMap(part => part.reasons))],snippets:entry.files.get(slot)};
}

export async function inspectRelated(workspace,config,args,context,observe) {
  const registration = await import('../repository/intelligence/publicRelated.js');
  requireTurn(registration.inspectRelated === inspectRelated && args.action === 'related' && typeof observe === 'function');
  const raw = args.query || args.symbol || '';
  requireTurn(typeof raw === 'string' && raw.length <= 2000);
  const query = raw.trim();
  const {request,verify,alias} = await inspectScope(workspace,config,args,context);
  const count = request.secondaryIdentities.length + 1;
  const limit = Math.floor(request.maxResults ?? 200);
  const cancel = new AbortController();
  let pages, failed, pending, sealed = false, next = 0, source = 0, offset = 0, selecting = false;

  async function exchange(message,signal) {
    const {ordinal,kind} = message;
    requireTurn(!sealed && !failed && ordinal === next++);
    signal.throwIfAborted();
    verify();
    if (source === count) {
      requireTurn(kind === 'seal' && Object.keys(message).length === 2);
      for (const entry of pages) entry.verify();
      sealed = true;
      return {kind:'sealed'};
    }
    requireTurn(message.source === source);
    if (!selecting) {
      requireTurn(kind === 'rows' && Object.keys(message).length === 5
        && message.offset === offset && message.limit === limit && query);
      if (!ordinal) {
        const observed = await observe({query,maxResults:limit,maxFiles:args.maxFiles,
          refresh:args.refresh,_workflowContext:args._workflowContext},AbortSignal.any([signal,cancel.signal]));
        signal.throwIfAborted();
        verify();
        requireTurn(Array.isArray(observed) && observed.length === count);
        pages = observations(observed,alias,limit);
      }
      const facts = windowFacts(pages[source],offset);
      offset += facts.rows.length;
      selecting = offset === facts.total;
      return facts;
    }
    const entry = pages[source];
    const {slots,last} = message;
    requireTurn(kind === 'select' && Object.keys(message).length === 5 && typeof last === 'boolean'
      && Array.isArray(slots) && slots.length <= WINDOW && (last || slots.length === WINDOW));
    for (const i of slots) {
      requireTurn(Number.isSafeInteger(i) && i >= 0 && i < entry.items.length && !entry.selected.has(i)
        && entry.selected.size < limit);
      entry.selected.add(i);
    }
    if (!last) return {kind:'continue'};
    const wanted = [...entry.selected];
    const result = wanted.length ? await entry.snippets(wanted) : [];
    signal.throwIfAborted();
    verify();
    requireTurn(Array.isArray(result) && result.length === wanted.length);
    for (const [i,lines] of result.entries()) {
      if (lines === null) continue;
      requireTurn(Array.isArray(lines) && lines.length <= 3);
      entry.files.set(wanted[i],lines);
    }
    ++source;
    offset = 0;
    selecting = false;
    return {kind:'available',readable:result.map(Array.isArray)};
  }

  const host = {
    async exchange(message,signal) {
      pending = exchange(message,signal).catch(error => {
        signal.throwIfAborted();
        failed = error;
        return {kind:'failed'};
      });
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
      if (!next && !query && body.ok === false && body.invalid === 'empty')
        throw new Error('relai_inspect action "related" requires query or symbol.');
      requireTurn(sealed && body.ok === true && body.action === 'related'
        && Array.isArray(body.index) && body.index.length === count
        && pages.every(({page},i) => page.index.generation === body.index[i])
        && typeof body.strategy === 'string' && body.semanticEmbeddings === false
        && typeof body.next === 'string' && typeof body.truncated === 'boolean'
        && Array.isArray(body.files) && body.files.length <= limit
        && Number.isSafeInteger(body.matchCount) && body.matchCount >= body.files.length
        && body.intelligence?.primary === 'relai-native' && body.intelligence?.fallbackUsed === false);
      for (const entry of pages) entry.verify();
      const first = pages[0].page;
      const multi = count > 1;
      const index = multi ? {sources:pages.map(({page},i) => ({source:i+1,metadata:page.index}))} : first.index;
      let retrieval;
      if (!multi) {
        const labels = field => field.reason ? {reason:String(field.reason)} : {};
        requireTurn(body.retrieval?.zoekt && body.retrieval.fallback?.provider === 'git-grep');
        retrieval = {degraded:body.retrieval.degraded,
          zoekt:{...body.retrieval.zoekt,...labels(first.zoekt)},
          fallback:{...body.retrieval.fallback,...labels(first.fallback)}};
      }
      return {ok:true,workspace:alias,action:'related',index,
        ...(multi ? {...(args.symbol ? {symbol:args.symbol} : {}),...(args.query ? {query:args.query} : {})} : {query,retrieval}),
        strategy:body.strategy,semanticEmbeddings:body.semanticEmbeddings,
        files:body.files.map(file => expandFile(file,pages)),matchCount:body.matchCount,
        truncated:body.truncated,next:body.next,intelligence:body.intelligence};
    }
  };
  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,request,context,host);
}

// The existing worker owns the authenticated, generation-checked queries,
// snippets, display strings and shared graph provider. The canonical action
// sees only ordered rank facts and may select only those held positions.
import { compactBatchResult, runQueryBatch } from '../bridge/queryBatch.js';
import { repositoryIntelligence, combinedFingerprint } from '../repository/intelligence/service.js';
import { inspectScope, requireTurn } from './installedInspectReadiness.js';
import { observations, windowFacts, expandFile, collation } from './installedInspectRelated.js';

function units(value) {
  requireTurn(typeof value === 'string' && value.length > 0 && value.length <= 2000);
  return Array.from({length:value.length},(_,i) => value.charCodeAt(i));
}

function lexicalRows(entry,offset) {
  const facts = windowFacts(entry,offset);
  const coverage = entry.items.slice(offset,offset+facts.rows.length).map(({row}) => {
    const value = row.reasons.find(reason => /^query-coverage:\d+\.\d\d$/.test(reason));
    return value ? Math.round(Number(value.split(':')[1])*100) : 0;
  });
  return {...facts,coverage,indexCut:entry.page.index.truncated === true};
}

async function hydrate(entry,signal) {
  const slots = [...entry.selected];
  const snippets = slots.length ? await entry.snippets(slots) : [];
  signal.throwIfAborted();
  entry.verify();
  requireTurn(Array.isArray(snippets) && snippets.length === slots.length);
  entry.baseline = [];
  for (const [i,lines] of snippets.entries()) {
    if (lines === null) continue;
    requireTurn(Array.isArray(lines) && lines.length <= 3);
    const slot = slots[i], item = entry.items[slot];
    entry.files.set(slot,lines);
    const contributors = entry.parts.get(item.id);
    requireTurn(contributors[0] === slot);
    const selected = {slot,score:entry.scores[i],source:0,contributors};
    entry.baseline.push({...expandFile(selected,[entry]),path:item.row.path});
  }
  return {kind:'readable',slots:snippets.map(Array.isArray)};
}

async function graphFacts(entry,message,signal,limit) {
  const {expand,maxSeeds,maxEdges} = message;
  requireTurn(typeof expand === 'boolean' && maxSeeds === Math.min(20,Math.max(8,limit))
    && maxEdges === Math.min(4000,Math.max(500,limit*200)));
  const graph = expand ? await entry.held.graph({seeds:entry.baseline,maxSeeds,maxEdges})
    : {truncated:false,rows:[]};
  signal.throwIfAborted();
  entry.verify();
  requireTurn(Array.isArray(graph.rows) && graph.rows.length <= limit && typeof graph.truncated === 'boolean');
  const byPath = new Map(entry.baseline.map(file => [file.path,file]));
  entry.graph = graph.rows.map(({row,eligible,snippets}) => {
    requireTurn(typeof eligible === 'boolean' && typeof row.path === 'string' && Number.isFinite(row.score));
    if (!eligible) return null;
    const baseline = byPath.get(row.path);
    return baseline ? {...baseline,score:row.score} : {
      path:row.path,language:row.language,test:row.test,score:row.score,providers:['graph-diffusion'],
      reasons:row.reasons,snippets
    };
  });
  return {kind:'graph',truncated:graph.truncated,eligible:graph.rows.map(item => item.eligible)};
}

function displayClasses(pages) {
  const paths = [];
  for (const entry of pages) {
    for (const row of [...entry.baseline,...entry.graph]) {
      if (row) paths.push(entry.held.display(row.path));
    }
  }
  return collation(paths);
}

function measure(entry,baseline,classes,ids) {
  const facts = [];
  entry.display = (baseline ? entry.baseline : entry.graph).map(row => {
    if (!row) {
      facts.push([0,0,0,0,'0']);
      return null;
    }
    const path = entry.held.display(row.path);
    if (!ids.has(path)) ids.set(path,ids.size);
    const output = {...row,path};
    facts.push([Buffer.byteLength(JSON.stringify(row)),Buffer.byteLength(JSON.stringify(output)),
      classes.get(path),ids.get(path),String(row.score)]);
    return output;
  });
  return facts;
}

function restore(body,pages,term,multi) {
  const {positions,generations,retrieval,...result} = body;
  requireTurn(body.ok === true && typeof body.truncated === 'boolean' && body.neuralEmbeddings === false
    && Number.isSafeInteger(body.resultCount) && typeof body.strategy === 'string' && typeof body.privacy === 'string'
    && Array.isArray(generations) && generations.length === pages.length
    && Array.isArray(retrieval) && retrieval.length === pages.length && Array.isArray(positions)
    && positions.length <= 100 && positions.length <= body.resultCount);
  const statuses = pages.map(({page,held},i) => {
    const status = retrieval[i];
    requireTurn(generations[i] === page.index.generation && status?.zoekt && status?.fallback?.provider === 'git-grep');
    const reason = meta => meta.reason ? {reason:String(meta.reason)} : {};
    return {...(multi ? {source:held.source} : {}),degraded:status.degraded,
      zoekt:{...status.zoekt,...reason(page.zoekt)},fallback:{...status.fallback,...reason(page.fallback)}};
  });
  const seen = new Set();
  const results = positions.map(([source,slot]) => {
    const item = pages[source]?.display?.[slot];
    requireTurn(Number.isSafeInteger(source) && Number.isSafeInteger(slot) && item && !seen.has(item));
    seen.add(item);
    return item;
  });
  const index = pages[0].page.index;
  return {...result,query:multi ? term : term.trim(),results,...(multi ? {
    retrieval:{degraded:statuses.some(status => status.degraded),sources:statuses},
    fingerprint:combinedFingerprint(pages.map(entry => String(entry.page.index.fingerprint || '')).filter(Boolean)),
    cacheHit:pages.every(entry => entry.page.index.cacheHit === true)
  } : {index,retrieval:statuses[0],fingerprint:index.fingerprint,cacheHit:index.cacheHit})};
}

export async function runSemanticSearch(workspace,config,args,context) {
  const registration = await import('../repository/intelligence/publicSemantic.js');
  requireTurn(registration.runSemanticSearch === runSemanticSearch);
  const batched = Array.isArray(args.queries);
  const raw = batched ? args.queries : [args.query];
  requireTurn(raw.length >= 1 && raw.length <= 4 && !(batched && args.query != null));
  const {request,alias,verify} = await inspectScope(workspace,config,{...args,action:'semantic'},context);
  const semantic = {terms:raw.map(units),batched,maxBytes:args.maxBytes ?? null};
  const multi = request.secondaryIdentities.length > 0;
  const cancel = new AbortController();
  const ids = new Map();
  let held, terms, ordinals, metrics, limit, failed, pending, classes;
  let next = 0, phase = 'start', term = 0, source = 0, offset = 0;
  async function start(message,signal) {
    ordinals = message.terms;
    limit = message.limit;
    requireTurn(Array.isArray(ordinals) && ordinals.length >= 1 && ordinals.length <= raw.length
      && ordinals.every((i,n) => Number.isSafeInteger(i) && i >= 0 && i < raw.length && (!n || i > ordinals[n-1]))
      && Number.isSafeInteger(limit) && limit >= 1 && limit <= 100
      && Number.isSafeInteger(message.bytes) && message.bytes >= 0 && message.bytes <= 393216);
    terms = ordinals.map(i => raw[i]);
    const observe = query => repositoryIntelligence.semanticFacts(workspace,config,{
      query,maxResults:limit,maxFiles:args.maxFiles,pathPrefix:args.pathPrefix,
      language:args.language,_workflowContext:args._workflowContext
    },{signal,watch:context.watch});
    const batch = batched ? await runQueryBatch(terms,observe,{signal,kind:'search-semantic',maxConcurrency:4})
      : {results:[await observe(terms[0])]};
    signal.throwIfAborted();
    verify();
    metrics = batch.metrics;
    const first = batch.results[0]?.[0]?.source, count = batch.results[0]?.length;
    requireTurn(count >= 1 && batch.results.length === terms.length);
    held = batch.results.map(sources => {
      requireTurn(sources.length === count && sources.every((s,i) => s.source === first+i));
      const entries = observations(sources,alias,limit,'semantic');
      return entries.map((entry,i) => {
        const parts = new Map();
        for (const [slot,item] of entry.items.entries()) {
          if (!parts.has(item.id)) parts.set(item.id,[]);
          parts.get(item.id).push(slot);
        }
        return {...entry,held:sources[i],parts,scores:[]};
      });
    });
    phase = 'rows';
    return {kind:'ready',first,count};
  }
  async function exchange(message,signal) {
    signal.throwIfAborted();
    verify();
    requireTurn(!failed && message.ordinal === next++ && message.kind === phase);
    const exact = n => requireTurn(Object.keys(message).length === n);
    if (phase === 'start') {
      exact(5);
      return start(message,AbortSignal.any([signal,cancel.signal]));
    }
    if (phase === 'seal') {
      exact(2);
      for (const pages of held) for (const entry of pages) entry.verify();
      phase = 'done';
      return {kind:'sealed'};
    }
    requireTurn(message.term === term && message.source === source && phase !== 'done');
    const pages = held[term], entry = pages[source];
    entry.verify();
    if (phase === 'rows') {
      exact(5);
      requireTurn(message.offset === offset);
      const facts = lexicalRows(entry,offset);
      offset += facts.rows.length;
      if (offset === facts.total) phase = 'select';
      return facts;
    }
    if (phase === 'select') {
      exact(6);
      const {winners,last} = message;
      requireTurn(typeof last === 'boolean' && Array.isArray(winners) && winners.length <= 24
        && (last || winners.length === 24));
      for (const [slot,score] of winners) {
        requireTurn(Number.isSafeInteger(slot) && entry.items[slot] && !entry.selected.has(slot)
          && entry.selected.size < limit && Number.isFinite(score) && score >= 0);
        entry.selected.add(slot);
        entry.scores.push(score);
      }
      if (!last) return {kind:'continue'};
      phase = 'graph';
      return hydrate(entry,signal);
    }
    if (phase === 'graph') {
      exact(7);
      const facts = await graphFacts(entry,message,signal,limit);
      offset = 0;
      if (++source === pages.length) {
        source = 0;
        classes = displayClasses(pages);
        phase = 'measure';
      } else phase = 'rows';
      return facts;
    }
    exact(5);
    requireTurn(phase === 'measure' && typeof message.baseline === 'boolean');
    if (++source === pages.length) {
      source = 0;
      phase = ++term === held.length ? 'seal' : 'rows';
    }
    return {kind:'measures',generation:entry.page.index.generation,rows:measure(entry,message.baseline,classes,ids)};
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
      if (!next && body.ok === false && body.invalid === 'empty')
        throw new Error(batched ? 'semantic search queries must not contain empty values.' :
          'relai_search action "semantic" requires query.');
      requireTurn(phase === 'done' && body.ok === true);
      for (const pages of held) for (const entry of pages) entry.verify();
      if (!batched) return restore(body,held[0],terms[0],multi);
      const {terms:chosen,results,...summary} = body;
      requireTurn(JSON.stringify(chosen) === JSON.stringify(ordinals) && body.queryCount === terms.length
        && Array.isArray(results) && results.length === terms.length && body.strategy === 'batched-hybrid-read-pool');
      return {...summary,queries:terms,execution:metrics,
        results:results.map((part,i) => compactBatchResult(restore(part,held[i],terms[i],multi)))};
    }
  };
  const {invokeInstalledSemanticSearch} = await import('./installedRustActions.ts');
  return invokeInstalledSemanticSearch(config,{...request,semantic},context,host);
}

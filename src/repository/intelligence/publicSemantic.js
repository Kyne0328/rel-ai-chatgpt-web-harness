// Unselected roles only. Both installed Linux roles replace this whole module.
import { repositoryIntelligence } from './service.js';
import { queryTerms } from './languages.js';
import { rankWithGraphDiffusion } from './graphDiffusion.js';

const MAX_QUERY_CANDIDATES = 1000;

export async function runSemanticSearch(workspace, config, args = {}, context = {}, batchTools) {
  const {compactBatchResult, enforceBatchBudgets, resolveBatchLimit, resolveQueryTerms,
    runQueryBatch, splitBatchLimit, summarizeBatchResults} = batchTools;
  const { batched, terms } = resolveQueryTerms(args, {
    singleField: 'query',
    label: 'semantic search',
    maxLength: 2000,
    maxItems: 4
  });
  if (!batched) {
    return repositoryIntelligence.semanticSearch(workspace, config, args, { signal: context.signal, watch: context.watch });
  }

  const totalMaxResults = resolveBatchLimit(args.maxResults, { min: 1, max: 100, fallback: 40 });
  const totalMaxBytes = resolveBatchLimit(args.maxBytes, { min: 1000, max: 393216, fallback: 393216 });
  const maxResults = splitBatchLimit(totalMaxResults, {
    min: 1,
    max: 100,
    fallback: 40,
    count: terms.length
  });
  const maxBytes = splitBatchLimit(totalMaxBytes, {
    min: 1000,
    max: 393216,
    fallback: 393216,
    count: terms.length
  });
  const batch = await runQueryBatch(terms, query => repositoryIntelligence.semanticSearch(
    workspace,
    config,
    { ...args, query, queries: undefined, maxResults, maxBytes },
    { signal: context.signal, watch: context.watch }
  ), {
    signal: context.signal,
    kind: 'search-semantic',
    // Repository Intelligence owns a bounded four-worker global query budget. Match
    // that physical capacity so execution metrics describe real concurrent work.
    maxConcurrency: 4
  });
  const results = enforceBatchBudgets(batch.results, { maxResults: totalMaxResults, maxBytes: totalMaxBytes });
  return {
    ok: true,
    workspace: workspace.alias,
    queries: terms,
    queryCount: terms.length,
    maxBytes: totalMaxBytes,
    execution: batch.metrics,
    results: results.map(compactBatchResult),
    ...summarizeBatchResults(results),
    strategy: 'batched-hybrid-read-pool',
    next: 'Batched semantic search completed in one call. Inspect only the strongest returned candidates before widening the search.'
  };
}

const DEFAULT_RRF_K = 60;

function reciprocalRankFusion(resultLists, { k = DEFAULT_RRF_K, limit = 200 } = {}) {
  const fused = new Map();
  for (const list of resultLists.filter(Array.isArray)) {
    for (let index = 0; index < list.length; index += 1) {
      const item = list[index];
      const key = candidateKey(item);
      if (!key) continue;
      const current = fused.get(key) || { ...item, providers: [], reasons: [], rrfScore: 0 };
      current.rrfScore += 1 / (k + index + 1);
      current.providers = unique([...current.providers, ...(item.providers || []), item.provider].filter(Boolean));
      current.reasons = unique([...current.reasons, ...(item.reasons || [])]);
      if (item.structuralScore != null) current.structuralScore = Math.max(Number(current.structuralScore || 0), Number(item.structuralScore || 0));
      fused.set(key, current);
    }
  }
  return [...fused.values()]
    .map(item => ({ ...item, score: item.rrfScore + Number(item.structuralScore || 0) }))
    .sort((left, right) => right.score - left.score || String(left.path || '').localeCompare(String(right.path || '')))
    .slice(0, limit);
}

function candidateKey(item) {
  if (!item) return '';
  return [item.path || '', item.symbol || '', item.line || 0].join(':');
}

function unique(values) {
  return [...new Set(values)];
}

export function relatedFiles({lexicalLists,workflowSource,readSourceLines,bestSnippets}, workspace, db, query, maxResults, workflowContext = {}, filters = {}, externalCandidates = [], sourceCache = new Map()) {
  const terms = queryTerms(query, 20);
  if (!terms.length) return { strategy: 'fts5-tree-sitter-graph', semanticEmbeddings: false, files: [], matchCount: 0, truncated: false, next: 'Use a more specific query.' };
  const candidateLimit = Math.min(MAX_QUERY_CANDIDATES, Math.max(100, maxResults * 20));
  const lists = lexicalLists(db, terms, candidateLimit, filters, externalCandidates);
  const filteredExternal = lists[0];
  const fused = reciprocalRankFusion(lists, { limit: candidateLimit });
  const ranked = fused.map(item => {
    const structuralScore = [0, 0.04, 0.08, 0.12][workflowSource(item.path, workflowContext)]
      + (item.reasons?.some(reason => reason.startsWith('exact-symbol:')) ? 0.08 : 0)
      + (item.reasons?.some(reason => reason.startsWith('path:')) ? 0.04 : 0);
    return { ...item, score: item.score + structuralScore };
  }).sort((a, b) => b.score - a.score || a.path.localeCompare(b.path));

  const results = [];
  for (const candidate of ranked.slice(0, maxResults)) {
    const lines = readSourceLines(workspace, candidate.path, sourceCache);
    if (!lines) continue;
    results.push({
      path: candidate.path,
      language: candidate.language,
      test: candidate.test,
      score: Number(candidate.score.toFixed(6)),
      providers: candidate.providers,
      reasons: candidate.reasons,
      snippets: bestSnippets(lines, terms, 3, 500)
    });
  }
  return {
    strategy: externalStrategy(filteredExternal),
    semanticEmbeddings: false,
    files: results,
    matchCount: ranked.length,
    truncated: ranked.length > maxResults,
    next: 'Results combine persistent lexical retrieval, symbol structure, and workflow context. Use symbol, references, trace, or impact for graph-native questions.'
  };
}


function externalStrategy(candidates) {
  if (candidates.some(item => item.provider === 'zoekt')) return 'zoekt-fts5-tree-sitter-graph';
  if (candidates.some(item => item.provider === 'git-grep')) return 'git-grep-fts5-tree-sitter-graph';
  return 'fts5-tree-sitter-graph';
}

export function projectSemantic(primitives, workspace, db, query, maxResults, maxBytes, args,
    filters, zoekt, fallback, sourceCache, index, options) {
  const {filterRow,structuralSnippets,retrievalStatus} = primitives;
    const related = relatedFiles(primitives, workspace, db, query, maxResults, args._workflowContext, filters, [...zoekt.results, ...fallback.results], sourceCache);
    const diffusionEnabled = options.graphDiffusion !== false && shouldDiffuseSemanticResults(related, query, maxResults);
    const diffused = diffusionEnabled
      ? diffuseRelatedFiles(filterRow, structuralSnippets, workspace, db, query, related, filters, maxResults, sourceCache)
      : { files: related.files, expandedCount: 0, truncated: false };
    const bounded = boundSemanticResults(diffused.files, maxBytes);
    return {
      ok: true,
      workspace: workspace.alias,
      query,
      strategy: 'local-hybrid-' + related.strategy + (diffusionEnabled ? '-graph-diffusion' : ''),
      neuralEmbeddings: false,
      privacy: 'All parsing, graph indexing, and ranking run locally. No source text is sent to an external service.',
      fingerprint: index.fingerprint,
      cacheHit: index.cacheHit,
      index,
      retrieval: retrievalStatus(zoekt, fallback),
      results: bounded.results,
      resultCount: Math.max(related.matchCount, diffused.files.length),
      truncated: index.truncated === true || related.truncated || diffused.truncated || bounded.truncated
    };
}

function shouldDiffuseSemanticResults(related, _query, maxResults) {
  const files = related?.files || [];
  if (!files.length) return false;
  if (files.length >= Math.min(maxResults, 8)) return true;
  const top = files.slice(0, 3);
  const coverages = top.flatMap(item => (item.reasons || []).map(reason => {
    const match = String(reason).match(/^query-coverage:(\d+(?:\.\d+)?)$/);
    return match ? Number(match[1]) : null;
  }).filter(Number.isFinite));
  const bestCoverage = coverages.length ? Math.max(...coverages) : 0;
  const scoreGap = files.length > 1 ? Number(files[0].score || 0) - Number(files[1].score || 0) : Number(files[0].score || 0);
  const hasExactSymbol = top.some(item => (item.reasons || []).some(reason => reason.startsWith('exact-symbol:')));
  if (hasExactSymbol && bestCoverage >= 0.75) return false;
  const hasPathEvidence = top.some(item => (item.reasons || []).some(reason => reason.startsWith('path:')));
  if (hasPathEvidence && bestCoverage >= 0.9 && scoreGap >= 0.03) return false;
  return files.length < 3 || bestCoverage < 0.9 || scoreGap < 0.03;
}

function boundSemanticResults(results, maxBytes) {
  if (!maxBytes) return { results, truncated: false };
  const bounded = [];
  let bytes = 2;
  for (const result of results) {
    const resultBytes = Buffer.byteLength(JSON.stringify(result), 'utf8') + (bounded.length ? 1 : 0);
    if (bytes + resultBytes > maxBytes) return { results: bounded, truncated: true };
    bounded.push(result);
    bytes += resultBytes;
  }
  return { results: bounded, truncated: false };
}

function diffuseRelatedFiles(filterRow, structuralSnippets, workspace, db, query, related, filters, maxResults, sourceCache) {
  const ranked = rankWithGraphDiffusion(db, related.files, {
    query,
    maxResults,
    maxSeeds: Math.min(20, Math.max(8, maxResults)),
    maxEdges: Math.min(4000, Math.max(500, maxResults * 200))
  });
  if (!ranked.results.length) return { files: related.files, expandedCount: 0, truncated: ranked.truncated };

  const baselineByPath = new Map(related.files.map(item => [item.path, item]));
  const files = [];
  let expandedCount = 0;
  for (const item of ranked.results) {
    if (!filterRow(item, filters)) continue;
    const baseline = baselineByPath.get(item.path);
    if (baseline) {
      files.push({ ...baseline, score: item.score });
      continue;
    }
    expandedCount += 1;
    files.push({
      path: item.path,
      language: item.language,
      test: item.test,
      score: item.score,
      providers: ['graph-diffusion'],
      reasons: item.reasons,
      snippets: structuralSnippets(workspace, db, item.path, 3, sourceCache)
    });
    if (files.length >= maxResults) break;
  }
  return { files, expandedCount, truncated: ranked.truncated };
}

export async function multiSourceSemanticSearch({selectSourcesForPrefix,mapWithConcurrency,sourceWorkspace,
    qualifyResultPaths,combinedFingerprint},singleIndexedQuery, workspace, config, args, options, sources) {
  const selected = selectSourcesForPrefix(workspace, sources, args.pathPrefix);
  const results = await mapWithConcurrency(selected.sources, 4, async source => {
    const scopedArgs = { ...args };
    if (selected.explicitSource) scopedArgs.pathPrefix = selected.relativePath;
    const result = await singleIndexedQuery('semanticSearch', sourceWorkspace(workspace, source), config, scopedArgs, options);
    return { source, result: qualifyResultPaths(result, source) };
  });

  const maxResults = Math.max(1, Math.min(100, Number(args.maxResults || 20)));
  const maxBytes = args.maxBytes == null ? 393216 : Math.max(1000, Math.min(393216, Number(args.maxBytes) || 393216));
  const ranked = results.flatMap(item => item.result.results || [])
    .sort((left, right) => Number(right.score || 0) - Number(left.score || 0) || String(left.path || '').localeCompare(String(right.path || '')));
  const bounded = [];
  let returnedBytes = 0;
  for (const item of ranked) {
    if (bounded.length >= maxResults) break;
    const bytes = Buffer.byteLength(JSON.stringify(item), 'utf8');
    if (returnedBytes + bytes > maxBytes) break;
    bounded.push(item);
    returnedBytes += bytes;
  }
  const resultCount = results.reduce((sum, item) => sum + Number(item.result.resultCount || 0), 0);
  const fingerprints = results.map(item => String(item.result.fingerprint || '')).filter(Boolean);
  return {
    ok: true,
    workspace: workspace.alias,
    query: String(args.query || ''),
    strategy: 'multi-source-local-hybrid',
    retrieval: {
      degraded: results.some(item => item.result.retrieval?.degraded === true),
      sources: results.map(item => ({ source: item.source.number, ...(item.result.retrieval || {}) }))
    },
    neuralEmbeddings: false,
    privacy: 'All parsing, graph indexing, and ranking run locally. No source text is sent to an external service.',
    fingerprint: combinedFingerprint(fingerprints),
    cacheHit: results.length > 0 && results.every(item => item.result.cacheHit === true),
    results: bounded,
    resultCount,
    returnedBytes,
    truncated: results.some(item => item.result.truncated === true) || ranked.length > bounded.length
  };
}

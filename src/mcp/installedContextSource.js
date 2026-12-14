// The queue has already verified and settled this exact Work, including
// any first bind. This is a one-shot read-only view of its
// live producers, not another lifecycle, history writer or Snapshot caller.
import { resolveWorkspace } from '../config.js';
import { principalFingerprint } from './principal.ts';
import { observeTaskHistoryClearRevision } from '../taskHistoryStorage.ts';
import { getCurrentTaskAbortSignal, getCurrentToolActivityContext, getToolActivity } from '../toolActivity.js';
import { isTerminalTaskStatus } from '../taskState.js';
import { combineAbortSignals } from '../abortSignals.js';
import { observeContextEpisodes } from '../context/taskContinuity.js';
import { compactActiveRelatedWork } from '../context/activeRelatedWork.js';
import { compactSessionSummary } from '../context/session-compactor.js';
import { contextDiagnostics } from '../context/context-builder.js';
import { STATIC_CONTEXT } from '../context/static-context.js';
import { matchingRelevanceTerms, relevanceTerms } from '../context/relevance.js';
import { classifyTaskIntent } from '../workflow/intent.js';
import { knowledgeSettings } from '../knowledgeStore.js';
import { repositoryIntelligence } from '../repository/intelligence/service.js';

function stale() {
  return Object.assign(new Error('The admitted Work context changed.'), {code:'TASK_HISTORY_UNAVAILABLE',retryable:false});
}

// Preserve UTF-16 display cuts and exact JS JSON byte counts without copying
// producer data across the wire. Only Rust chooses and budgets output rows.
function metrics(rows, terms) {
  return rows.map(row => {
    const encoded = JSON.stringify(row);
    const confidence = Number(row.confidence);
    return {bytes:Buffer.byteLength(encoded), matches:matchingRelevanceTerms(terms,encoded).length,
      confidence:Number.isFinite(confidence) ? confidence : 0, strong:row.matchStrength === 'strong'};
  });
}

export function installedContextTurn(config, args, context) {
  const admission = context.requestTaskContext, session = admission?.session;
  const owner = principalFingerprint(context.principal);
  const workId = context.taskId, workspace = String(args.workspace || session?.workspace || '').trim();
  const bootstrap = String(args.bootstrap || session?.bootstrap || 'compact').toLowerCase();
  const instructionPath = args.instructionPath ?? session?.instructionPath;
  const epoch = observeTaskHistoryClearRevision(config);
  const aliases = [...(context.authorizedWorkspaces || [])];
  const activity = getCurrentToolActivityContext();
  const slots = new Map(), groups = new Map();
  let pending, finished = false;
  function active() {
    context.signal?.throwIfAborted();
    const state = getToolActivity();
    const current = state.tasks.find(task => (task.id || task.taskId) === workId);
    if (!workId || admission?.taskId !== workId || activity?.taskId !== workId
      || (session?.id || session?.taskId) !== workId || session.principalFingerprint !== owner
      || (session.workspace && session.workspace !== workspace)
      || (workspace && !aliases.includes(workspace)) || principalFingerprint(context.principal) !== owner
      || !current || current.principalFingerprint !== owner || (current.workspace || '') !== workspace
      || current.cancellationRequestedAt || isTerminalTaskStatus(current.status)
      || observeTaskHistoryClearRevision(config) !== epoch) throw stale();
    return {state,current};
  }
  active();

  async function observe(signal) {
    const {state,current} = active();
    const title = String(session.title || activity.title || '').trim();
    const objective = String(session.objective || activity.objective || '').trim();
    const peers = compactActiveRelatedWork(state,current);
    if (title) slots.set('title',title);
    if (objective) slots.set('objective',objective);
    if (peers.length) slots.set('activeRelatedWork',peers);
    const facts = {workspace,owner,workId,epoch,intent:classifyTaskIntent(objective),
      title:Boolean(title),objective:Boolean(objective),activeRelatedWork:peers.length > 0};
    if (!workspace || bootstrap === 'none') return facts;
    const summary = String(session.contextSummary || '').trim().slice(0,3000);
    const query = [objective,title,summary].filter(Boolean).join(' ');
    const terms = relevanceTerms(query);
    slots.set('recoveredTask',compactSessionSummary(session));
    if (summary) slots.set('hostContextSummary',summary);
    const rows = observeContextEpisodes(config,workspace,query,workId,{principal:context.principal,
      authorizedWorkspaces:aliases,conversationId:context.conversationId});
    const related = rows.relatedTasks.filter(Boolean);
    const conversation = (rows.conversationContinuity || []).filter(Boolean);
    const cross = (rows.crossWorkspaceTasks || []).filter(Boolean);
    groups.set('relatedTasks',related);
    groups.set('conversationContinuity',conversation);
    groups.set('crossWorkspaceTasks',cross);
    const project = resolveWorkspace(config,workspace);
    const abort = combineAbortSignals(signal, getCurrentTaskAbortSignal());
    const options = {signal:abort,optional:true,cachedLookupBudgetMs:250};
    try {
      const cached = bootstrap === 'full'
        ? await repositoryIntelligence.cachedContext(project,config,{...options,maxResults:10})
        : await repositoryIntelligence.cachedSummary(project,config,options);
      if (cached) slots.set('repositoryIntelligence',cached);
    } catch (error) {
      if (abort?.aborted) throw abort.reason || error;
      if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] cached intelligence fallback:',error);
    }
    active();
    return {...facts,supplemental:{terms,budget:knowledgeSettings(config).maxBootstrapBytes,
      summary:Boolean(summary),cached:slots.has('repositoryIntelligence'),
      related:metrics(related,terms),conversation:metrics(conversation,terms),cross:metrics(cross,terms)}};
  }

  return Object.freeze({
    input: {action:'context',workspace,work_id:workId,owner,epoch,bootstrap,
      ...(instructionPath !== undefined && {instructionPath})},
    async exchange(request,signal) {
      if (pending || finished || Object.keys(request).length !== 3 || request.workId !== workId
        || request.workspace !== workspace || request.bootstrap !== bootstrap) throw stale();
      signal.throwIfAborted();
      pending = observe(signal);
      return pending;
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      if (finished || !pending || body.ok !== true || body.work_id !== workId
        || (body.workspace || '') !== workspace || body.identity !== 'work_session'
        || body.status !== 'planning' || (!workspace && body.bootstrap !== undefined)) throw stale();
      finished = true;
      active();
      for (const [key,value] of slots) {
        const part = ['title','objective','activeRelatedWork'].includes(key) ? body : body.bootstrap;
        if (!part || part[key] !== null) throw stale();
        part[key] = value;
      }
      if (workspace && bootstrap !== 'none') {
        const base = body.bootstrap;
        if (base?.mode !== bootstrap || Object.hasOwn(base,'root')) throw stale();
        for (const [key,rows] of groups) {
          if (!Object.hasOwn(base,key)) continue;
          const ordinals = base[key];
          if (!Array.isArray(ordinals) || new Set(ordinals).size !== ordinals.length
            || ordinals.some(i => !Number.isSafeInteger(i) || i < 0 || i >= rows.length)) throw stale();
          base[key] = ordinals.map(i => rows[i]);
        }
        if (/^(1|true|yes)$/i.test(String(process.env.REL_AI_MCP_DEBUG || '').trim())) {
          const repository = {...base};
          for (const key of [...groups.keys(),...slots.keys(),'suggestedSkills']) delete repository[key];
          base.contextDiagnostics = contextDiagnostics({staticContext:STATIC_CONTEXT,repository});
        }
      }
      return body;
    }
  });
}

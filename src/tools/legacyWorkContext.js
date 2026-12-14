import { clampNumber } from '../skillDiscovery.js';
import { matchingRelevanceTerms, relevanceTerms } from '../context/relevance.js';
import { repoSnapshot } from '../localRepoBridge.js';
import { getToolActivity, getCurrentTaskAbortSignal } from '../toolActivity.js';
import { startTask } from './task.js';
import { STATIC_CONTEXT } from '../context/static-context.js';
import { contextDiagnostics } from '../context/context-builder.js';
import { compactProjectInstructions, repositoryStrings as strings, pruneRepository as prune } from '../context/repository-context.js';
import { repositoryIntelligence } from '../repository/intelligence/service.js';
import { observeContextEpisodes, rankBootstrapGroups } from '../context/taskContinuity.js';
import { knowledgeSettings } from '../knowledgeStore.js';
import { compactSessionSummary } from '../context/session-compactor.js';
import { compactActiveRelatedWork } from '../context/activeRelatedWork.js';
import { combineAbortSignals } from '../abortSignals.js';
import { resolveOptionalWorkspace, taskProjectInstructions, scheduleIntelligenceWarmup } from './handlers.js';

export async function taskContextHandler(config, inputArgs = {}, context = {}) {
  const args = { ...context?.requestTaskContext?.session, ...inputArgs };
  const workspace = resolveOptionalWorkspace(config, args);
  const task = startTask(workspace, args);
  const taskActivity = getToolActivity();
  const currentTask = taskActivity.tasks.find(item => String(item.id || item.taskId || '') === task.work_id) || null;
  const activeRelatedWork = compactActiveRelatedWork(taskActivity, currentTask || {});
  const taskResult = activeRelatedWork.length ? { ...task, activeRelatedWork } : task;
  const bootstrapMode = String(args.bootstrap || 'compact').toLowerCase();
  if (!workspace) return taskResult;
  if (bootstrapMode === 'none') {
    scheduleIntelligenceWarmup(workspace, config);
    const projectInstructions = taskProjectInstructions(workspace, args);
    return projectInstructions ? { ...taskResult, bootstrap: { projectInstructions } } : taskResult;
  }
  const snapshot = await repoSnapshot(workspace, config, {
      maxEntries: bootstrapMode === 'full' ? undefined : 64,
      includeFiles: bootstrapMode === 'full',
      instructionPath: args.instructionPath
  }, context);
  const hostContextSummary = String(args.contextSummary || '').trim().slice(0, 3000);
  const taskQuery = [task.objective, task.title, hostContextSummary].filter(Boolean).join(' ');
  const recoveredSession = context?.requestTaskContext?.session;
  const recoveredTask = recoveredSession && String(recoveredSession.id || recoveredSession.taskId || '') === task.work_id
    ? compactSessionSummary(recoveredSession)
    : null;
  const suggestedSkills = selectRelevantSkills(snapshot.skills, taskQuery, { limit: 3 });
  const { relatedTasks, ...rows } = observeContextEpisodes(config,workspace.alias,taskQuery,task.work_id,context);
  const continuity = rankBootstrapGroups(taskQuery,rows,knowledgeSettings(config).maxBootstrapBytes);
  const supplemental = rankBootstrapGroups(taskQuery, {
    suggestedSkills,
    relatedTasks,
    ...continuity
  }, knowledgeSettings(config).maxBootstrapBytes);
  const baseBootstrap = buildTaskBootstrap(snapshot, bootstrapMode);
  let cachedIntelligence = null;
  const callerSignal = combineAbortSignals(context.signal, getCurrentTaskAbortSignal());
  const cachedOptions = { signal: callerSignal, optional: true, cachedLookupBudgetMs: 250 };
  try {
    cachedIntelligence = bootstrapMode === 'full'
      ? await repositoryIntelligence.cachedContext(workspace, config, { ...cachedOptions, maxResults: 10 })
      : await repositoryIntelligence.cachedSummary(workspace, config, cachedOptions);
  } catch (error) {
    if (callerSignal?.aborted) throw callerSignal.reason || error;
    if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] cached intelligence fallback:', error);
  }
  const bootstrap = {
    ...baseBootstrap,
    ...supplemental,
    ...(recoveredTask ? { recoveredTask } : {}),
    ...(hostContextSummary ? { hostContextSummary } : {}),
    ...(cachedIntelligence ? { repositoryIntelligence: cachedIntelligence } : {})
  };
  const result = { ...taskResult, bootstrap };
  scheduleIntelligenceWarmup(workspace, config);
  return result;
}

const GENERIC_SKILL_TERMS = new Set(['agent', 'capability', 'discover', 'discovery', 'exist', 'functionality', 'general', 'guidance', 'helper', 'optimize', 'plan', 'skill', 'tool', 'user']);

export function selectRelevantSkills(skills, taskText, options = {}) {
  const queryTerms = relevanceTerms(taskText);
  if (!queryTerms.length || !Array.isArray(skills)) return [];
  const limit = clampNumber(options.limit, 1, 10, 3);
  return skills
    .map((skill, index) => {
      const name = String(skill?.name || '').trim();
      if (!name) return null;
      const nameMatches = matchingRelevanceTerms(queryTerms, name);
      const descriptionMatches = matchingRelevanceTerms(queryTerms, skill?.description);
      const specificNameMatches = nameMatches.filter(term => !GENERIC_SKILL_TERMS.has(term));
      const specificDescriptionMatches = descriptionMatches.filter(term => !GENERIC_SKILL_TERMS.has(term));
      const matches = [...new Set([...specificNameMatches, ...specificDescriptionMatches])];
      const directNameIntent = nameMatches.length >= 2;
      if (!specificNameMatches.length && specificDescriptionMatches.length < 2 && !directNameIntent) return null;
      const reasonTerms = matches.length ? matches : [...new Set(nameMatches)];
      return {
        index,
        score: (specificNameMatches.length * 4) + (specificDescriptionMatches.length * 1.5) + (directNameIntent ? 2 : 0) + (skill?.source === 'project' ? 0.25 : 0),
        value: {
          name,
          source: String(skill?.source || '').trim() || undefined,
          path: String(skill?.path || '').trim() || undefined,
          reason: `Matches task terms: ${reasonTerms.slice(0, 3).join(', ')}`
        }
      };
    })
    .filter(Boolean)
    .sort((left, right) => right.score - left.score || left.index - right.index)
    .slice(0, limit)
    .map(item => item.value);
}

export function buildTaskBootstrap(snapshot = {}, mode = 'compact') {
  const bootstrap = mode === 'full' ? fullBootstrap(snapshot) : compactRepositoryContext(snapshot);
  if (!debugContextDiagnosticsEnabled()) return bootstrap;
  return {
    ...bootstrap,
    contextDiagnostics: contextDiagnostics({ staticContext: STATIC_CONTEXT, repository: bootstrap })
  };
}

function fullBootstrap(snapshot) {
  return {
    mode: 'full',
    manifests: snapshot.manifests,
    discoveredCommands: snapshot.discoveredCommands,
    projectInstructions: snapshot.projectInstructions,
    skills: snapshot.skills,
    ...(snapshot.skillDiscovery ? { skillDiscovery: snapshot.skillDiscovery } : {}),
    truncated: snapshot.truncated,
    hints: snapshot.hints,
    git: snapshot.git,
    recommendedFlow: snapshot.recommendedFlow,
    fileCount: snapshot.fileCount,
    files: snapshot.files,
    manifestContents: snapshot.manifestContents,
    skipped: snapshot.skipped,
    writeGuidance: snapshot.writeGuidance,
    operationJournal: snapshot.operationJournal
  };
}

function debugContextDiagnosticsEnabled() {
  return /^(1|true|yes)$/i.test(String(process.env.REL_AI_MCP_DEBUG || '').trim());
}

function compactRepositoryContext(snapshot = {}) {
  const manifests = strings(snapshot.manifests);
  const hints = strings(snapshot.hints);
  const projectInstructions = compactProjectInstructions(snapshot.projectInstructions);
  const git = compactGit(snapshot.git);
  return prune({
    mode: 'compact',
    manifests: manifests.length ? manifests : undefined,
    fileCount: snapshot.truncated === true ? undefined : finiteNumber(snapshot.fileCount),
    truncated: snapshot.truncated === true ? true : undefined,
    hints: hints.length ? hints : undefined,
    git,
    ...(snapshot.skillDiscovery?.truncated ? { skillDiscovery: snapshot.skillDiscovery } : {}),
    projectInstructions
  });
}

function compactGit(value) {
  if (!value || typeof value !== 'object') return undefined;
  const changedFiles = strings(value.changedFiles).slice(0, 20);
  return prune({
    branch: String(value.branch || '').trim() || undefined,
    aheadBehind: value.aheadBehind && typeof value.aheadBehind === 'object' ? value.aheadBehind : undefined,
    unborn: value.unborn === true ? true : undefined,
    dirtyFiles: finiteNumber(value.dirtyFiles),
    changedFiles: changedFiles.length ? changedFiles : undefined
  });
}

function finiteNumber(value) {
  const number = Number(value);
  return Number.isFinite(number) ? number : undefined;
}

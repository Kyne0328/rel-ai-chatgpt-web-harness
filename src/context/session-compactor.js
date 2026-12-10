import { recoveryProjector } from '../tools/workHistoryProjection.js';

function compactSessionSummary(session = {}, options = {}) {
  const changedFiles = unique(session.changedFiles);
  const summary = String(session.resultSummary || session.summary || '').trim();
  const current = compactCurrentState(session);
  const recentEvidence = compactRecentEvidence(session.events, session.workflowEvidence);
  return prune({
    goal: String(session.objective || session.title || '').trim() || undefined,
    summary: summary || undefined,
    changes: changedFiles.length ? changedFiles : undefined,
    plan: compactPlan(session.plan),
    validation: compactValidation(session),
    hostContextSummary: String(session.contextSummary || '').trim() || undefined,
    current,
    recentEvidence: recentEvidence.length ? recentEvidence : undefined,
    continuity: options.continuity && Object.keys(options.continuity).length ? options.continuity : undefined,
    status: String(session.status || '').trim() || undefined
  });
}

function compactPlan(plan) {
  if (!plan || typeof plan !== 'object' || !Array.isArray(plan.steps)) return undefined;
  const steps = plan.steps.map((step, index) => prune({
    id: String(step?.id || `step-${index + 1}`).trim(),
    title: String(step?.title || '').trim(),
    status: String(step?.status || 'pending').trim(),
    detail: String(step?.detail || '').trim() || undefined
  })).filter(step => step.title);
  if (!steps.length) return undefined;
  return prune({ revision: Math.max(0, Number(plan.revision || 0)), steps });
}

function compactCurrentState(session) {
  const stage = String(session.currentStage || '').trim();
  const activity = String(session.currentActivity || session.operation || '').trim();
  const tool = String(session.lastTool || '').trim();
  const outcome = String(session.lastOutcome || '').trim();
  if (!stage && !activity && !tool && !outcome) return undefined;
  return prune({
    stage: stage || undefined,
    activity: activity || undefined,
    tool: tool || undefined,
    outcome: outcome || undefined
  });
}

function compactRecentEvidence(events, workflow) {
  const observations = [events, workflow].map(value => Array.isArray(value) ? value : []);
  const advance = recoveryProjector();
  const recent = [];
  let cursor = 0, read = 0;
  // The Rust cursor chooses which source to consume, whether to retain the
  // observed row, and when the bounded evidence window is complete.
  while ((cursor & 3) !== 2) {
    const source = cursor & 3, rows = observations[source];
    const exhausted = read >= rows.length;
    const row = exhausted ? undefined : rows[rows.length - ++read];
    const capture = exhausted ? null : (source === 0 ? observeActivity(row) : observeWorkflow(row));
    const facts = exhausted ? 8 : capture?.facts || 0;
    const step = advance(cursor, facts);
    if (step.keep) recent.unshift(capture.value);
    if ((step.cursor & 3) !== source) read = 0;
    cursor = step.cursor;
  }
  return recent;
}

function observeActivity(item) {
  const operation = String(item?.metadata?.internalOperation || '').trim();
  const outcome = String(item?.status || '').trim();
  const tool = String(item?.tool?.name || item?.tool || '').trim();
  const summary = String(item?.summary || item?.message || '').trim();
  const paths = unique([
    item?.target?.workspaceRelativePath,
    ...(Array.isArray(item?.metadata?.changedFiles) ? item.metadata.changedFiles : [])
  ]).slice(0, 5);
  const present = Boolean(tool || summary || outcome || paths.length);
  const control = operation === 'work.begin' || operation === 'work.status';
  return {
    facts: (present ? 1 : 0) | (control ? 2 : 0) | (outcome === 'running' ? 4 : 0),
    value: prune({
      kind: String(item?.category || 'activity').trim() || 'activity',
      outcome: outcome || undefined,
      tool: tool || undefined,
      summary: summary || undefined,
      paths: paths.length ? paths : undefined
    })
  };
}

function observeWorkflow(item) {
  const paths = unique(item?.paths).slice(0, 5);
  const value = prune({
    kind: String(item?.kind || '').trim() || undefined,
    outcome: String(item?.outcome || '').trim() || undefined,
    tool: String(item?.sourceTool || '').trim() || undefined,
    check: String(item?.commandId || '').trim() || undefined,
    paths: paths.length ? paths : undefined
  });
  return { facts: Object.keys(value).length ? 1 : 0, value };
}

function compactValidation(session) {
  const status = String(session.validationStatus || session.validation || '').trim();
  return status || undefined;
}

function unique(values) {
  if (!Array.isArray(values)) return [];
  return [...new Set(values.map(item => String(item || '').trim()).filter(Boolean))];
}

function prune(value) {
  return Object.fromEntries(Object.entries(value).filter(([, child]) => child !== undefined));
}

export { compactSessionSummary };

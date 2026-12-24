// Durable Goal/Loop records share the existing state_meta namespace so upgrades
// preserve stopped goals, spent counters and unresolved submission receipts.
import { withStateDatabase, withStateDatabaseAfterJournalReady } from './stateDatabase.ts';
import { randomBytes, randomUUID } from 'node:crypto';
import { principalFingerprint } from './mcp/principal.ts';
import { principalTunnelId } from './mcp/tunnelIdentity.js';
import { goalContinuationPrompt } from './chatgptGoalProtocol.js';
import { getStateDir } from './statePaths.js';
import { withIdleTaskHistoryWorker } from './taskHistoryStorage.ts';

const PREFIX = 'chatgpt_goal:';
const LINK_PREFIX = 'chatgpt_goal_link:';

// This receipt identifies a tool response, never authorizes task execution.
function ensureChatLink(config, workId, context) {
  if (!context?.connector) return null;
  return withStateDatabase(config, db => ensureChatLinkRow(db, workId, context), { transaction: true });
}

function ensureChatLinkRow(db, workId, context) {
  const owner = principalFingerprint(context.principal || 'anonymous');
  const tunnelId = principalTunnelId(context.principal);
  const key = LINK_PREFIX + workId;
  const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(key);
  const link = row ? JSON.parse(row.value) : {
    workId, owner, tunnelId, issuedAt: Date.now(), linkId: randomBytes(24).toString('base64url'), kind: 'marker'
  };
  if (link.owner !== owner || link.tunnelId !== tunnelId) throw new Error('Chat linking owner mismatch.');
  if (!row) db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)').run(key, JSON.stringify(link));
  return { version: 1, link_id: link.linkId };
}

function acceptNormalWorkMode(config, workId, context) {
  // Acceptance receipts record requested intent. The goal row alone owns the
  // effective monitoring mode; these receipts never drive scheduling.
  const owner = principalFingerprint(context.principal || 'anonymous');
  return withStateDatabase(config, db => {
    if (readGoalRow(db, workId)) throw new Error('This task already has Goal/Loop intent. Use its exact lifecycle controls instead of restarting it as normal.');
    const key = 'work_mode:' + workId;
    const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(key);
    if (row && JSON.parse(row.value).owner !== owner) throw new Error('Work mode owner mismatch.');
    db.prepare('INSERT OR IGNORE INTO state_meta(key,value) VALUES(?,?)')
      .run(key, JSON.stringify({ workId, owner, requestedMode: 'normal', acceptedAt: Date.now() }));
    return { requested: 'normal', effective: 'normal', readiness: 'ready' };
  }, { transaction: true });
}

// This is derived discovery evidence, never task or authorization authority.
// One lease per owner/tunnel serializes catalogue and candidate reads across
// service processes. The lease token prevents a late owner overwriting a scan.
function goalDiscoveryStore(config, record) {
  const key = 'chatgpt_goal_discovery:' + record.owner + ':' + (record.tunnelId || 'local');
  const read = db => {
    const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(key);
    return row ? JSON.parse(row.value) : {};
  };
  return {
    key: getStateDir(config) + ':' + key,
    read: () => withStateDatabase(config, read, { readonly: true, missingValue: {} }),
    claim: () => withStateDatabase(config, db => {
      const current = read(db);
      if (current.lease?.until > Date.now()) return { retryAt: current.lease.until };
      const token = randomUUID();
      db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value')
        .run(key, JSON.stringify({ ...current, lease: { token, until: Date.now() + 180_000 } }));
      return { token, state: current };
    }, { transaction: true }),
    save: (token, value) => withStateDatabase(config, db => {
      const current = read(db);
      if (current.lease?.token !== token) return false;
      db.prepare('UPDATE state_meta SET value=? WHERE key=?')
        .run(JSON.stringify({ ...value, lease: null }), key);
      return true;
    }, { transaction: true })
  };
}

function readChatLink(config, record) {
  return withStateDatabase(config, db => {
    const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(LINK_PREFIX + record.workId);
    const link = row ? JSON.parse(row.value) : null;
    return link?.owner === record.owner && link.tunnelId === (record.tunnelId || '') ? link : null;
  }, { readonly: true, missingValue: null });
}


function commitGoalBinding(config, goal, match) {
  return withStateDatabase(config, db => {
    const row = readGoalRow(db, goal.workId);
    if (!row?.goal.active || row.goal.revision !== goal.revision) return null;
    const linkRow = db.prepare('SELECT value FROM state_meta WHERE key=?').get(LINK_PREFIX + goal.workId);
    const link = linkRow ? JSON.parse(linkRow.value) : null;
    if (link && (link.owner !== goal.owner || link.tunnelId !== (goal.tunnelId || ''))) return null;
    const claimKey = 'chatgpt_goal_command:' + (link ? goal.owner + ':' + (goal.tunnelId || '') + ':' : '')
      + match.conversationId + ':' + match.messageId;
    const claim = db.prepare('SELECT value FROM state_meta WHERE key=?').get(claimKey);
    if (claim && claim.value !== goal.workId) return null;
    const binding = { version: link ? 1 : 0, conversationId: match.conversationId,
      owner: goal.owner, tunnelId: goal.tunnelId || '', messageId: match.messageId,
      receiptMessageId: match.receiptMessageId || '', verifiedAt: Date.now() };
    const saved = writeGoalRow(db, row, { ...goal, conversationId: match.conversationId, candidateConversationId: '',
      ...(match.projectId ? { chatgptProjectId: match.projectId } : {}),
      binding, discoveryScan: null, state: 'monitoring', error: '', retryCount: 0, nextAttemptAt: 0, updatedAt: Date.now() });
    if (!claim) db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)').run(claimKey, goal.workId);
    return saved;
  }, { transaction: true });
}

function goalKey(workId) { return PREFIX + String(workId); }

function nonnegativeInteger(value, fallback = 0) {
  const number = Number(value);
  return Number.isSafeInteger(number) && number >= 0 ? number : fallback;
}

function normalizeGoalRecord(record) {
  if (!record || typeof record !== 'object' || Array.isArray(record)) return null;
  const sourceBounds = record.bounds && typeof record.bounds === 'object' && !Array.isArray(record.bounds)
    ? record.bounds : {};
  // Old total-count/time caps are no longer policy. Removing them from the
  // effective record does not change whether a previously stopped goal is active.
  const { maxContinuations: _maxContinuations, maxDurationMs: _maxDurationMs, ...bounds } = sourceBounds;
  const continuationCount = nonnegativeInteger(record.continuationCount);
  return {
    ...record,
    mode: record.mode === 'loop' ? 'loop' : 'goal',
    strategy: record.strategy === 'adaptive' ? 'adaptive' : 'fixed',
    objective: typeof record.objective === 'string' ? record.objective : '',
    successCriteria: Array.isArray(record.successCriteria) ? record.successCriteria : [],
    brief: typeof record.brief === 'string' ? record.brief : '',
    bounds: {
      ...bounds,
      maxNoProgress: nonnegativeInteger(bounds.maxNoProgress, 2),
      maxHelperFailures: nonnegativeInteger(bounds.maxHelperFailures, 3)
    },
    revision: nonnegativeInteger(record.revision),
    continuationCount,
    iterationCount: nonnegativeInteger(record.iterationCount),
    lastDecision: record.lastDecision ?? null,
    lastEvidenceFingerprint: typeof record.lastEvidenceFingerprint === 'string' ? record.lastEvidenceFingerprint : '',
    noProgressCount: nonnegativeInteger(record.noProgressCount),
    helperFailureCount: nonnegativeInteger(record.helperFailureCount),
    // Legacy successful sends were recorded as monitoring + a positive count.
    // Every other missing receipt remains uncertain, never implicitly unsent.
    ...(record.pendingNode && !record.pendingOutcome ? {
      pendingOutcome: record.state === 'monitoring' && continuationCount > 0 ? 'accepted' : 'uncertain'
    } : {})
  };
}

function readGoalRow(db, workId) {
  const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(goalKey(workId));
  return row ? { value: row.value, goal: normalizeGoalRecord(JSON.parse(row.value)) } : null;
}

function loadGoal(config, workId) {
  return withStateDatabase(config, db => readGoalRow(db, workId)?.goal || null,
    { readonly: true, missingValue: null });
}

function listGoals(config) {
  return withStateDatabase(config, db => db.prepare('SELECT value FROM state_meta WHERE key GLOB ?')
    .all(PREFIX + '*').map(row => normalizeGoalRecord(JSON.parse(row.value))).filter(Boolean),
  { readonly: true, missingValue: [] });
}

function writeGoalRow(db, row, goal, options = {}) {
  const current = row?.goal;
  const expectedRevision = options.expectedRevision ?? goal.revision ?? 0;
  if (current && current.revision !== expectedRevision) return current;
  // A verified explicit task completion can succeed after monitor Stop without
  // allowing any delayed browser observation or send to reactivate monitoring.
  const terminalSuccess = options.successfulCompletion === true && goal.active === false
    && goal.state === 'finished' && goal.objectiveAchieved === true;
  if (current?.state === 'stopped' && options.reactivate !== true && !terminalSuccess) {
    // An accepted transport receipt may arrive after Stop. Record it exactly
    // once, without letting the delayed sender alter Stop or newer settings.
    if (options.recordReceipt !== true || goal.active !== false || goal.state !== 'stopped'
      || !current.pendingNode || current.pendingNode !== goal.pendingNode
      || current.pendingOutcome !== 'uncertain' || goal.pendingOutcome !== 'accepted') return current;
    goal = { ...current, pendingOutcome: 'accepted', pendingPrompt: '',
      sentTaskCalls: current.pendingTaskCalls ?? current.sentTaskCalls ?? 0,
      continuationCount: current.continuationCount + 1, updatedAt: goal.updatedAt ?? Date.now() };
  }
  if (current && options.reactivate !== true && !current.active && goal.active) return current;
  if (current && current.owner !== goal.owner) throw new Error('Goal Mode owner mismatch.');
  const revision = (current?.revision ?? 0) + 1;
  if (!Number.isSafeInteger(revision)) throw new Error('Goal revision exceeds the supported range.');
  const next = normalizeGoalRecord({ ...current, ...goal,
    revision,
    // Neither explicit reactivation nor a delayed write replenishes spent work.
    continuationCount: Math.max(current?.continuationCount || 0, nonnegativeInteger(goal.continuationCount)),
    iterationCount: Math.max(current?.iterationCount || 0, nonnegativeInteger(goal.iterationCount))
  });
  const key = goalKey(next.workId);
  if (row) {
    const update = db.prepare('UPDATE state_meta SET value=? WHERE key=? AND value=?')
      .run(JSON.stringify(next), key, row.value);
    return update.changes === 1 ? next : readGoalRow(db, next.workId)?.goal || null;
  }
  const inserted = db.prepare('INSERT OR IGNORE INTO state_meta(key,value) VALUES(?,?)').run(key, JSON.stringify(next));
  return inserted.changes === 1 ? next : readGoalRow(db, next.workId)?.goal || null;
}

function saveGoal(config, goal, options = {}) {
  if (!goal || !String(goal.workId || '').trim()) throw new Error('Goal work ID is required.');
  return withStateDatabase(config, db => {
    const previous = readGoalRow(db, goal.workId);
    // An installed first activation must still see the same absent row,
    // Work and link inside the existing atomic Goal + mode transaction.
    options.beforeCreate?.(db, previous?.value);
    const saved = writeGoalRow(db, previous, goal, options);
    if (options.activationContext) {
      if (!saved || saved.revision !== (previous?.goal.revision || 0) + 1) {
        throw new Error('Goal activation changed concurrently; inspect this work_id before retrying.');
      }
      if (options.activationContext.connector) ensureChatLinkRow(db, goal.workId, options.activationContext);
      const key = 'work_mode:' + goal.workId;
      const row = db.prepare('SELECT value FROM state_meta WHERE key=?').get(key);
      if (row && JSON.parse(row.value).owner !== goal.owner) throw new Error('Work mode owner mismatch.');
      db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value')
        .run(key, JSON.stringify({ workId: goal.workId, owner: goal.owner, requestedMode: goal.mode, acceptedAt: Date.now() }));
    }
    return saved;
  },
    { transaction: true });
}

// Synchronous mutations such as Stop must operate on the current record inside
// one transaction. Async observations instead pass the revision they observed.
function updateGoal(config, workId, updater, options = {}) {
  return withStateDatabase(config, db => updateGoalInTransaction(db, workId, updater, options), { transaction: true });
}

function updateGoalAfterJournalReady(config, workId, updater, options = {}) {
  const { signal, deadlineAtMs, beforeTransaction } = options;
  return withStateDatabaseAfterJournalReady(config, db =>
    updateGoalInTransaction(db, workId, updater, options), {
    signal, deadlineAtMs, beforeTransaction,
    withWriteAdmission: (attempt, limit) => withIdleTaskHistoryWorker(config, attempt, limit, signal)
  });
}

function updateGoalInTransaction(db, workId, updater, options) {
  const row = readGoalRow(db, workId);
  if (!row?.goal) return null;
  if (options.expectedRevision !== undefined && options.expectedRevision !== row.goal.revision) return row.goal;
  // Optional owner fence, inside this same immediate transaction. A
  // revision conflict never enters either the guard or the updater.
  options.beforeUpdate?.(db, row.value);
  const next = updater(structuredClone(row.goal));
  if (!next) return null;
  if (typeof next.then === 'function') throw new TypeError('Goal state updater must be synchronous.');
  if (next.workId !== row.goal.workId) throw new Error('Goal state updater cannot change the work ID.');
  return writeGoalRow(db, row, next, { ...options, expectedRevision: row.goal.revision });
}

function claimContinuation(config, workId, nodeId, taskCalls, options = {}) {
  return withStateDatabase(config, db => {
    const row = readGoalRow(db, workId);
    const current = row?.goal;
    const link = db.prepare('SELECT 1 FROM state_meta WHERE key=?').get(LINK_PREFIX + workId);
    if (link && (!current?.binding || current.binding.version !== 1
      || current.binding.conversationId !== current.conversationId || current.binding.owner !== current.owner
      || current.binding.tunnelId !== (current.tunnelId || ''))) return null;
    if (!current?.active || !nodeId || options.expectedRevision !== current.revision
      || current.pendingNode === nodeId || current.observedNode !== nodeId
      || (current.pendingNode && !['accepted', 'not_sent'].includes(current.pendingOutcome))) return null;
    const prompt = typeof options.prompt === 'string' && options.prompt.trim()
      ? options.prompt : goalContinuationPrompt(current.workId, current.objective);
    return writeGoalRow(db, row, { ...current,
      pendingNode: nodeId, pendingOutcome: 'uncertain', pendingPrompt: prompt,
      pendingTaskCalls: nonnegativeInteger(taskCalls), state: 'sending', updatedAt: Date.now()
    }, { expectedRevision: current.revision });
  }, { transaction: true });
}

// Call only for a locally unattempted send or an explicit transport not-sent
// receipt. Revision changes do not turn known-unsent work into an ambiguous send.
function clearUnsentContinuation(config, claimed) {
  return withStateDatabase(config, db => {
    const row = readGoalRow(db, claimed.workId);
    const current = row?.goal;
    if (!current || !claimed.pendingNode || current.pendingNode !== claimed.pendingNode
      || current.pendingPrompt !== claimed.pendingPrompt || current.pendingOutcome !== 'uncertain') return current || null;
    const revision = current.revision + 1;
    if (!Number.isSafeInteger(revision)) throw new Error('Goal revision exceeds the supported range.');
    const next = { ...current, revision, pendingNode: '', pendingPrompt: '', pendingOutcome: 'not_sent',
      state: current.active && current.state === 'sending' ? 'monitoring' : current.state, updatedAt: Date.now() };
    const changed = db.prepare('UPDATE state_meta SET value=? WHERE key=? AND value=?')
      .run(JSON.stringify(next), goalKey(current.workId), row.value);
    return changed.changes === 1 ? next : readGoalRow(db, current.workId)?.goal || null;
  }, { transaction: true });
}

function assertCompletionRecord(current, workId, options) {
  if (current && options.expectedRevision !== undefined && options.expectedRevision !== current.revision) {
    throw Object.assign(new Error('Goal state changed while completion evidence was being collected; retry against the current goal.'),
      { code: 'GOAL_STATE_CHANGED' });
  }
  if (options.onAdmitted && (!current || current.workId !== workId
    || current.owner !== options.owner || current.workspace !== options.workspace)) {
    throw Object.assign(new Error('Goal/Loop ownership changed during completion.'), { code: 'GOAL_STATE_CHANGED' });
  }
}

function recordLoopMilestone(config, workId, milestone, options = {}) {
  if (!milestone || typeof milestone !== 'object' || Array.isArray(milestone)) {
    throw new TypeError('Loop milestone must be an object.');
  }
  return withStateDatabase(config, db => {
    // First statement after BEGIN IMMEDIATE. A failure from here through
    // COMMIT is never a reason to attempt this milestone a second time.
    options.onAdmitted?.();
    const row = readGoalRow(db, workId);
    const current = row?.goal;
    assertCompletionRecord(current, workId, options);
    if (!current?.active || current.mode !== 'loop' || current.state === 'stopped') return null;
    if (milestone.operationId && milestone.operationId === current.lastMilestone?.operationId) return current;
    const iterationCount = current.iterationCount + 1;
    if (!Number.isSafeInteger(iterationCount)) throw new Error('Loop iteration count exceeds the supported range.');
    const now = Date.now();
    return writeGoalRow(db, row, { ...current, iterationCount,
      lastMilestone: { ...milestone, recordedAt: now }, updatedAt: now
    }, { expectedRevision: current.revision });
  }, { transaction: true });
}

function recordGoalCompletionRequest(config, workId, completion, options = {}) {
  if (!completion || typeof completion !== 'object' || Array.isArray(completion)) {
    throw new TypeError('Goal completion request must be an object.');
  }
  return withStateDatabase(config, db => {
    // First statement after BEGIN IMMEDIATE: after this point a failure
    // may not retry the original adaptive completion request.
    options.onAdmitted?.();
    const row = readGoalRow(db, workId);
    const current = row?.goal;
    assertCompletionRecord(current, workId, options);
    if (!current || current.mode !== 'goal' || current.strategy !== 'adaptive'
      || current.objectiveAchieved || current.state === 'stopped') return null;
    if (completion.operationId && completion.operationId === current.completionRequest?.operationId) return current;
    const now = Date.now();
    return writeGoalRow(db, row, { ...current,
      completionRequest: { ...completion, recordedAt: now }, updatedAt: now
    }, { expectedRevision: current.revision });
  }, { transaction: true });
}

export { acceptNormalWorkMode, goalDiscoveryStore, ensureChatLink, readChatLink, commitGoalBinding, goalKey, normalizeGoalRecord, loadGoal, listGoals, saveGoal, updateGoal, updateGoalAfterJournalReady, claimContinuation, clearUnsentContinuation, recordLoopMilestone, recordGoalCompletionRequest };

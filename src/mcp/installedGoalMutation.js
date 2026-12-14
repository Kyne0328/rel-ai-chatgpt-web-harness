// One already admitted Goal Pause, Stop or explicit Resume. The native actor chooses the transition.
// The host can apply only that bounded patch through the existing Goal
// writer. It cannot replace an owner, link, plan or pending-send receipt.
import { createHash } from 'node:crypto';
import { loadGoal, updateGoal } from '../chatgptGoalState.js';
import { invalidateGoalPoll, stopGoalPoll, scheduleResumedGoal, statusForTask,
  terminalGoalState, missingOriginalChat } from '../chatgptGoalMode.js';
import { parseConversationUrl } from '../chatgptGoalProtocol.js';
import { READ_PENDING_PREFIX, taskHistoryClearRevision } from '../taskHistoryPersistence.ts';

function stale() {
  throw Object.assign(new Error('The admitted Goal changed.'), {code:'TASK_HISTORY_UNAVAILABLE',retryable:false});
}

function digest(row) {
  return createHash('sha256').update(row).digest('hex');
}

// Compare the same bounded raw Work, summary, controller and link observed
// together by Rust. Even a same-revision replacement must not be mutated.
function currentFence(db, workId, workspace, epoch, goal) {
  if (taskHistoryClearRevision(db) !== epoch) stale();
  const row = db.prepare(
    'SELECT h.payload AS task, s.payload AS summary, l.value AS link '
    + 'FROM task_history h JOIN task_history_summaries s ON s.id=h.id '
    + "LEFT JOIN state_meta l ON l.key='chatgpt_goal_link:' || h.id "
    + 'WHERE h.id=? AND s.workspace=? AND h.updated_at_ms=s.updated_at_ms '
    + "AND (SELECT value FROM state_meta WHERE key='task_history_clear_revision_v1')=? "
    + 'AND NOT EXISTS (SELECT 1 FROM state_meta WHERE key=?) '
    + 'AND length(CAST(h.payload AS BLOB)) BETWEEN 1 AND 16777216 '
    + 'AND length(CAST(s.payload AS BLOB)) BETWEEN 1 AND 16777216 '
    + 'AND (l.value IS NULL OR length(CAST(l.value AS BLOB)) BETWEEN 1 AND 16777216)'
  ).get(workId, workspace, epoch, READ_PENDING_PREFIX + workId);
  if (!row) stale();
  const hash = createHash('sha256');
  for (const value of [row.task, row.summary, goal, row.link ?? '']) {
    if (typeof value !== 'string' || value.includes('\0')) stale();
    hash.update(value).update('\0');
  }
  return hash.digest('hex');
}

// Never grant blanket reactivate to a child. A Resume can only merge the
// revalidation bit on the same binding, or clear a settled binding for the
// exact conversation explicitly selected in this authenticated turn.
function assertActivation(current, changes, conversationId) {
  const n = Object.keys(changes).length;
  if (missingOriginalChat(current) || changes.active !== true || changes.state !== 'monitoring'
    || !Number.isSafeInteger(changes.updatedAt) || changes.updatedAt <= 0 || changes.resumedAt !== changes.updatedAt
    || changes.error !== '' || changes.pauseReason !== '' || changes.nextAttemptAt !== 0
    || changes.retryCount !== 0 || changes.helperFailureCount !== 0 || changes.noProgressCount !== 0
    || changes.objectiveAchieved !== false) stale();
  if (conversationId && conversationId !== current.conversationId) {
    if (n !== 20 || (current.active && current.binding)
      || (current.pendingNode && !['accepted','not_sent'].includes(current.pendingOutcome))
      || changes.conversationId !== conversationId || changes.binding !== null
      || changes.candidateConversationId !== (current.active ? conversationId : '')
      || changes.candidateSelectedAt !== changes.updatedAt
      || changes.observedNode !== '' || changes.stableSince !== 0
      || changes.pendingNode !== '' || changes.pendingPrompt !== '' || changes.pendingOutcome !== 'not_sent') stale();
  } else if (current.binding?.version === 1 && current.pauseReason === 'binding_invalid') {
    if (n !== 12 || changes.binding?.revalidationRequired !== true || Object.keys(changes.binding).length !== 1) stale();
  } else if (n !== 11) stale();
}

export function installedGoalMutation(config, workId, workspace, action, conversationUrl) {
  const activation = action === 'goal_resume';
  if (!activation && action !== 'goal_pause' && action !== 'goal_stop') stale();
  // A concurrent Stop wins even before the child has observed the Goal.
  // Do not refresh a stale activation onto a different controller revision.
  const activationRevision = activation ? loadGoal(config, workId)?.revision : undefined;
  const conversationId = activation && conversationUrl ? parseConversationUrl(conversationUrl) : undefined;
  let scheduled = false;
  let epoch, retryRevision, savedRevision, entered = false;
  return Object.freeze({
    conversationId,
    settled() {
      // Avoid waking the monitor in the middle of Rust's post-write
      // validation. A lost acknowledgement must not lose a committed wake.
      if (activation && savedRevision !== undefined && !scheduled) {
        scheduled = true;
        scheduleResumedGoal(config, workId);
      }
    },
    admit(revision) {
      if (epoch !== undefined || typeof revision !== 'string') stale();
      epoch = revision;
    },
    get atRisk() { return entered; },
    confirmed(revision) { return entered && savedRevision !== undefined && savedRevision === revision; },
    exchange(sequence, intent, owner, checkOpen) {
      const {changes, revision, fence} = intent;
      if (entered || epoch === undefined || intent.epoch !== epoch || Object.keys(intent).length !== 4
        || sequence !== (retryRevision === undefined ? 1 : 2)
        || (retryRevision !== undefined && revision !== retryRevision)
        || !Number.isSafeInteger(revision) || revision < 0
        || typeof fence !== 'string' || !/^[a-f0-9]{64}$/.test(fence)
        || !changes || typeof changes !== 'object' || Array.isArray(changes)) stale();
      checkOpen();
      if (activation) {
        if (revision !== activationRevision || terminalGoalState(statusForTask(config, {workId}))) stale();
      } else {
        const n = Object.keys(changes).length;
        const permitted = action === 'goal_stop'
          ? changes.state === 'stopped' && changes.authRequired === false
          : changes.state === 'paused' && changes.pauseReason === 'user';
        if (n !== 0 && (n !== 5 || !permitted || changes.active !== false || changes.nextAttemptAt !== 0
          || !Number.isSafeInteger(changes.updatedAt) || changes.updatedAt <= 0)) stale();
      }
      let previous;
      const saved = updateGoal(config, workId, current => {
        if (current.workId !== workId || current.owner !== owner
          || (current.workspace && current.workspace !== workspace)) stale();
        if (activation) assertActivation(current, changes, conversationId);
        checkOpen();
        entered = true;
        return {...current,...changes, ...(activation && changes.binding
          ? {binding:{...current.binding,...changes.binding}} : {})};
      }, {reactivate:activation, expectedRevision:revision, beforeUpdate(db, raw) {
        if (currentFence(db, workId, workspace, epoch, raw) !== fence) stale();
        previous = raw;
      }});
      if (!saved || saved.owner !== owner || saved.workId !== workId || !Number.isSafeInteger(saved.revision)) stale();
      if (!entered) {
        // The writer explicitly rejected this revision before its callback.
        // A missing acknowledgment or post-write failure never reaches here.
        if (activation || sequence !== 1 || saved.revision <= revision || previous !== undefined) stale();
        retryRevision = saved.revision;
        return {newer:retryRevision};
      }
      if (saved.revision !== revision + 1 && (activation || saved.revision !== revision)) stale();
      savedRevision = saved.revision;
      if (action === 'goal_stop') stopGoalPoll(config, workId);
      else if (activation) invalidateGoalPoll(workId);
      else invalidateGoalPoll(workId, 'GOAL_PAUSED');
      return {saved:savedRevision,sha256:digest(savedRevision === revision ? previous : JSON.stringify(saved))};
    }
  });
}

// One already admitted Goal Pause or Stop. The native actor chooses the transition.
// The host can apply only that bounded patch through the existing Goal
// writer. It cannot replace an owner, link, plan or pending-send receipt.
import { createHash } from 'node:crypto';
import { updateGoal } from '../chatgptGoalState.js';
import { invalidateGoalPoll, stopGoalPoll } from '../chatgptGoalMode.js';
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

export function installedGoalMutation(config, workId, workspace, action) {
  if (action !== 'goal_pause' && action !== 'goal_stop') stale();
  let epoch, retryRevision, savedRevision, entered = false;
  return Object.freeze({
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
      // This is a capability ceiling, not a transition decision. In
      // particular, a child cannot reactivate a Goal or reset spent work.
      const n = Object.keys(changes).length;
      const permitted = action === 'goal_stop'
        ? changes.state === 'stopped' && changes.authRequired === false
        : changes.state === 'paused' && changes.pauseReason === 'user';
      if (n !== 0 && (n !== 5 || !permitted || changes.active !== false || changes.nextAttemptAt !== 0
        || !Number.isSafeInteger(changes.updatedAt) || changes.updatedAt <= 0)) stale();
      checkOpen();
      let previous;
      const saved = updateGoal(config, workId, current => {
        if (current.workId !== workId || current.owner !== owner
          || (current.workspace && current.workspace !== workspace)) stale();
        checkOpen();
        entered = true;
        return {...current,...changes};
      }, {expectedRevision:revision, beforeUpdate(db, raw) {
        if (currentFence(db, workId, workspace, epoch, raw) !== fence) stale();
        previous = raw;
      }});
      if (!saved || saved.owner !== owner || saved.workId !== workId || !Number.isSafeInteger(saved.revision)) stale();
      if (!entered) {
        // The writer explicitly rejected this revision before its callback.
        // A missing acknowledgment or post-write failure never reaches here.
        if (sequence !== 1 || saved.revision <= revision || previous !== undefined) stale();
        retryRevision = saved.revision;
        return {newer:retryRevision};
      }
      if (saved.revision !== revision && saved.revision !== revision + 1) stale();
      if (action === 'goal_stop') stopGoalPoll(config, workId);
      else invalidateGoalPoll(workId, 'GOAL_PAUSED');
      savedRevision = saved.revision;
      return {saved:savedRevision,sha256:digest(savedRevision === revision ? previous : JSON.stringify(saved))};
    }
  });
}

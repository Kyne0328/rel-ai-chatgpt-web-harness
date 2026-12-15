// Inputs are private observations of the already admitted Work. The child can
// choose a transition, but has no access to the writer or Goal finalization.
// No plan is published until its exact child has exited and the original
// synchronous writer rechecks this same admission under its ordinary barrier.
import { principalFingerprint } from './principal.ts';
import { getToolActivity } from '../toolActivity.js';
import { sanitizeDisplayText } from '../taskObservability.js';
import { observeTaskHistoryClearRevision } from '../taskHistoryStorage.ts';
import { goalControllerSummary } from '../chatgptGoalMode.js';
import { completeTask } from '../tools/completion.js';
import { withTaskPlanWriter, publishTaskPlan } from '../tools/taskProgress.js';

function stale() {
  return Object.assign(new Error('The admitted Work plan changed.'), {code: 'TASK_HISTORY_UNAVAILABLE', retryable: false});
}

// Keep the shared sanitizer, including its UTF-16 truncation, on the host.
// Native code owns ordered slots, default IDs, comparisons and revisions.
export const units = value => Array.from({length: value.length}, (_, i) => value.charCodeAt(i));
function text(value, cap) {
  if (!Array.isArray(value) || value.length > cap
    || value.some(unit => !Number.isInteger(unit) || unit < 0 || unit > 65535)) throw stale();
  return String.fromCharCode(...value);
}
function displayStep({id, title, status, detail}) {
  return {id: units(id || ''), title: units(title), status, detail: units(detail || '')};
}
export function requestedStep(step) {
  return displayStep({id: sanitizeDisplayText(step.id,80), title: sanitizeDisplayText(step.title,300),
    status: step.status, detail: sanitizeDisplayText(step.detail,500)});
}
export function decodeStep(step) {
  const id = text(step.id,80), title = text(step.title,300), detail = text(step.detail,500);
  if (!id || !title || !['pending','in_progress','completed','blocked','skipped'].includes(step.status)) throw stale();
  return {id, title, status: step.status, ...(detail ? {detail} : {})};
}

// A detached operation can still block Goal completion after the plan was
// saved. Await that single attempt; never replay the writer or call finish again.
export async function confirmInstalledPlanGoal(changed, completion) {
  try {
    if (!(await completion)?.completionKnown) {
      throw new Error('Goal Mode work plan could not be finalized safely. Use relai_work finish after resolving the reported completion blocker.');
    }
  } catch (cause) {
    if (!changed) throw cause;
    throw Object.assign(new Error('Work plan saved, but Goal completion was not confirmed. Check relai_work status with the same work_id. Do not repeat the plan update.', {cause}),
      {code:'TASK_INTEGRITY_PERSISTENCE_FAILED', retryable:false});
  }
}

export async function installedPlanTurn(config, args, context) {
  const workId = String(args.work_id || '').trim();
  const owner = principalFingerprint(context.principal);
  const admission = context.requestTaskContext;
  const workspace = String(admission?.session?.workspace || '').trim();
  const clearRevision = admission?.planWriter?.clearRevision;
  const empty = {revision: 0, steps: []};
  function active() {
    const current = getToolActivity().tasks.find(task => (task.id || task.taskId) === workId);
    if (!workId || context.taskId !== workId || admission?.taskId !== workId
      || admission.session?.id !== workId || admission.session.principalFingerprint !== owner
      || (admission.session.workspace || '') !== workspace || principalFingerprint(context.principal) !== owner
      || !current || (current.workspace || '') !== workspace || current.principalFingerprint !== owner
      || current.cancellationRequestedAt || !Number.isSafeInteger(Number(clearRevision))
      || observeTaskHistoryClearRevision(config) !== clearRevision) throw stale();
    return current;
  }
  function goalFacts() {
    try {
      const {goalActive,mode,strategy} = goalControllerSummary(config,{work_id:workId},context);
      return {active: goalActive === true, mode, strategy};
    } catch { return null; }
  }
  const current = await withTaskPlanWriter(config, workId, active, context);
  const before = current.plan || empty;
  const planBefore = JSON.stringify(before);
  const task = {id:workId, owner, workspace, activeCalls:Number(current.activeCalls || 0)};
  const goal = goalFacts();
  let closed = false;
  return Object.freeze({
    input: {action:'plan', work_id:workId, workspace, task, goal,
      current:{revision:before.revision,steps:before.steps.map(displayStep)}, steps:args.steps.map(requestedStep)},
    unavailable: admission.planWriter.unavailable,
    async finish(body) {
      if (closed || body.ok !== true || body.workspace !== workspace || body.work_id !== workId
        || typeof body.changed !== 'boolean' || typeof body.message !== 'string' || body.message.length > 100
        || typeof body.checkGoal !== 'boolean' || !Array.isArray(body.plan?.steps) || body.plan.steps.length > 50
        || body.plan.revision !== before.revision + Number(body.changed)) throw stale();
      closed = true;
      const plan = {revision:body.plan.revision, steps:body.plan.steps.map(decodeStep)};
      const summary = body.completion === null ? null : text(body.completion,720);
      if (!body.changed && JSON.stringify(plan) !== planBefore) throw stale();
      await withTaskPlanWriter(config, workId, () => {
        const live = active();
        if (JSON.stringify(live.plan || empty) !== planBefore) throw stale();
        // The host permits only its existing, still-current completion
        // capability. It never chooses a different Goal or recomputes a plan.
        if (body.checkGoal && (JSON.stringify(goalFacts()) !== JSON.stringify(goal)
          || Number(live.activeCalls || 0) !== task.activeCalls)) throw stale();
        if (summary !== null && (!body.checkGoal || !summary || !goal?.active || goal.mode !== 'goal'
          || goal.strategy !== 'fixed' || Number(live.activeCalls) !== 1)) throw stale();
        return publishTaskPlan(config,workId,live,{changed:body.changed,plan},undefined,
          {workId, principalFingerprint:owner, workspace, clearRevision:Number(clearRevision), terminal:false, planBefore});
      }, context);
      if (summary !== null) {
        await confirmInstalledPlanGoal(body.changed, completeTask(config, {work_id:workId,summary}, context));
      }
      return {ok:true, ...(workspace ? {workspace} : {}), work_id:workId, plan, message:body.message};
    }
  });
}

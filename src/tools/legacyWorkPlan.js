import { getToolActivity } from '../toolActivity.js';
import { goalControllerSummary } from '../chatgptGoalMode.js';
import { completeTask } from './completion.js';
import { applyTaskProgressPatch } from './taskProgress.js';

export const taskPlanHandler = async (config, args, context) => {
  const taskId = String(context?.taskId || args.work_id || '').trim();
  const workspace = String(context?.requestTaskContext?.session?.workspace || '').trim();
  const result = await applyTaskProgressPatch(config, taskId, { steps: args.steps }, undefined, context);
  const plan = result?.plan || { revision: 0, steps: [] };
  // Legacy fixed Goal Mode retains its explicit plan-close behavior.
  // Adaptive goals require evidence evaluation; Loop plans finish iterations,
  // never the user's ongoing brief.
  if (plan.steps.length && plan.steps.some(step => step.status === 'completed')
    && plan.steps.every(step => ['completed', 'blocked', 'skipped'].includes(step.status))) {
    let goal = null;
    try { goal = goalControllerSummary(config, { work_id: taskId }, context); } catch {}
    const current = getToolActivity().tasks.find(item => String(item.id || item.taskId) === taskId);
    if (goal?.goalActive && goal.mode !== 'loop' && goal.strategy !== 'adaptive'
      && Number(current?.activeCalls || 0) === 1) {
      const blocked = plan.steps.filter(step => step.status === 'blocked').map(step => step.title);
      const summary = blocked.length
        ? `Completed feasible plan steps; externally blocked: ${blocked.join('; ').slice(0, 650)}`
        : 'Completed all planned work steps.';
      const completion = await completeTask(config, { work_id: taskId, summary }, context);
      if (!completion?.completionKnown) throw new Error('Goal Mode work plan could not be finalized safely. Use relai_work finish after resolving the reported completion blocker.');
    }
  }
  return {
    ok: true,
    ...(workspace ? { workspace } : {}),
    work_id: taskId,
    plan,
    message: result?.changed
      ? `Task plan updated with ${plan.steps.length} step${plan.steps.length === 1 ? '' : 's'}.`
      : 'Task plan is unchanged.'
  };
};

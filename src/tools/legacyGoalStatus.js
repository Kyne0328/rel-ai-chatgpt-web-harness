// Only unselected product roles ship this public operation. The shared
// controller's monitor, begin, plan and mutations are separate consumers.
import { requireOwnedGoal, callerGoal, statusForTask, resolvedGoalPlan } from '../chatgptGoalMode.js';
import { isTerminalTaskStatus } from '../taskState.js';

export function goalStatus(config, args, context) {
  const goal = requireOwnedGoal(config, args, context);
  const result = callerGoal(config, goal, context);
  if (result.pairingMarker || (goal.state === 'needs_user' && goal.pauseReason === 'connection_unavailable')) return result;
  const task = statusForTask(config, goal);
  if (goal.mode === 'loop' && !isTerminalTaskStatus(task?.status)
    && resolvedGoalPlan(task) === 'finished') return { ...result,
    nextAction: 'The iteration plan is complete, but this Loop task is still open. If its objective is verified, call relai_work action "complete" with this work_id and a factual summary; otherwise plan the next necessary iteration.' };
  if (goal.mode === 'goal' && goal.objectiveAchieved && goal.state === 'needs_finalization') return { ...result,
    nextAction: 'Achievement evidence is accepted. Call relai_work action "complete" with this work_id and a factual summary.' };
  return result;
}

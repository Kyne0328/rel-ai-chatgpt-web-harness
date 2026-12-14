// Only unselected product roles ship this public effect. The shared
// Goal controller retains the monitor and its separate chat commands.
import { requireOwnedGoal, publicGoal, invalidateGoalPoll } from '../chatgptGoalMode.js';
import { updateGoal as mutateGoal } from '../chatgptGoalState.js';

export function pauseGoal(config, args, context) {
  const goal = requireOwnedGoal(config, args, context);
  const paused = mutateGoal(config, goal.workId, current => current.state === 'finished' ? current : ({ ...current,
    active: false, state: 'paused', nextAttemptAt: 0, pauseReason: 'user', updatedAt: Date.now()
  }));
  invalidateGoalPoll(goal.workId, 'GOAL_PAUSED');
  return publicGoal(config, paused);
}

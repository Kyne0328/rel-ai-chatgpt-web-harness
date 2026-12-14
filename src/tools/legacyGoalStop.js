// Only unselected product roles include this public Goal Stop handler.
// Dashboard and chat controls retain their own admission and lifecycle.
import { requireOwnedGoal, publicGoal, stopGoalPoll } from '../chatgptGoalMode.js';
import { updateGoal as mutateGoal } from '../chatgptGoalState.js';

export function stopGoal(config, args, context) {
  const workId = String(args.work_id || '').trim();
  requireOwnedGoal(config, args, context);
  const stopped = publicGoal(config, mutateGoal(config, workId, current => current.state === 'finished' ? current : ({ ...current,
    active: false, state: 'stopped', authRequired: false, nextAttemptAt: 0, updatedAt: Date.now()
  })));
  stopGoalPoll(config, workId);
  return stopped;
}

// Public Update for unselected roles only. Begin and the monitor retain
// their own lifecycle controls; selected packages remove this entire file.
import { activateGoal, requireOwnedGoal, goalConfiguration, invalidateGoalPoll, callerGoal } from '../chatgptGoalMode.js';
import { loadGoal, updateGoal as mutateGoal } from '../chatgptGoalState.js';

export function updateGoal(config, args, context) {
  // Mode is a configuration change here, not the namespace guard for controls.
  if (!loadGoal(config, String(args.work_id || '').trim())) {
    if (!['goal', 'loop'].includes(args.mode)) throw new Error('Select goal or loop to activate monitoring for this task.');
    return activateGoal(config, args, context);
  }
  const goal = requireOwnedGoal(config, { ...args, mode: undefined }, context);
  const objective = String(args.objective ?? goal.objective).trim();
  if (!objective || objective.length > 500) throw new Error('Goal objective must be 1-500 characters.');
  const configuration = goalConfiguration(args, goal);
  const updated = mutateGoal(config, goal.workId, current => ({ ...current, ...configuration, objective,
    commandResolutionPending: false,
    lastDecision: null, lastEvidenceFingerprint: '', helperFailureCount: 0, noProgressCount: 0, objectiveAchieved: false,
    nextAttemptAt: 0, updatedAt: Date.now()
  }), { reactivate: true });
  invalidateGoalPoll(goal.workId);
  return callerGoal(config, updated, context);
}

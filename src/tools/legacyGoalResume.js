// Only unselected product roles include the public Goal Resume handler.
// Authentication recovery and dashboard controls keep their separate scopes.
import { requireOwnedGoal, statusForTask, terminalGoalState, missingOriginalChat, ORIGINAL_CHAT_REQUIRED,
  pendingOutcome, invalidateGoalPoll, scheduleResumedGoal, callerGoal } from '../chatgptGoalMode.js';
import { updateGoal as mutateGoal } from '../chatgptGoalState.js';
import { parseConversationUrl } from '../chatgptGoalProtocol.js';

export function resumeGoal(config, args, context) {
  const goal = requireOwnedGoal(config, args, context);
  const task = statusForTask(config, goal);
  if (!task || terminalGoalState(task)) throw new Error('Cannot resume a finished, cancelled or unavailable work session.');
  if (missingOriginalChat(goal)) throw new Error(ORIGINAL_CHAT_REQUIRED);
  const conversationId = args.conversationUrl ? parseConversationUrl(args.conversationUrl) : goal.conversationId;
  const switching = conversationId !== goal.conversationId;
  if (switching && goal.active && goal.binding) throw new Error('Stop this goal before changing its linked conversation.');
  if (switching && goal.pendingNode && !['accepted', 'not_sent'].includes(pendingOutcome(goal))) {
    throw new Error('Reconcile the unresolved continuation in its original conversation before rebinding.');
  }
  const resumed = mutateGoal(config, goal.workId, current => ({ ...current,
    ...(switching ? { candidateConversationId: goal.active && !goal.binding && args.conversationUrl
      ? conversationId : '', candidateSelectedAt: Date.now() } : {}),
    ...(switching ? { conversationId, binding: null, observedNode: '', stableSince: 0,
      pendingNode: '', pendingPrompt: '', pendingOutcome: 'not_sent' } : {}),
    // Older paused records may only carry the pause reason. Preserve their
    // invalidation on the binding across Resume until an actual branch read.
    ...(!switching && current.binding?.version === 1 && current.pauseReason === 'binding_invalid'
      ? { binding: { ...current.binding, revalidationRequired: true } } : {}),
    active: true, state: 'monitoring', resumedAt: Date.now(), nextAttemptAt: 0, error: '', pauseReason: '',
    retryCount: 0, helperFailureCount: 0, noProgressCount: 0, objectiveAchieved: false, updatedAt: Date.now()
  }), { reactivate: true, expectedRevision: goal.revision });
  invalidateGoalPoll(goal.workId);
  scheduleResumedGoal(config, goal.workId);
  return callerGoal(config, resumed, context);
}

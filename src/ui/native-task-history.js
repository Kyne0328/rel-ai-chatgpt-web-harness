// Only typed summaries may reach native Tasks. Never hand the renderer an
// authenticated URL, HTTP response, transcript, command or mutable Work.
const STEP_STATES = new Set(['pending', 'in_progress', 'completed', 'blocked', 'skipped']);

function validId(value) {
  return typeof value === 'string' && value.length > 0 && value.length <= 200
    && value === value.trim() && !/\p{Cc}/u.test(value);
}

function cursor(value) {
  if (value === null) return null;
  if (!validId(value?.id) || !Number.isSafeInteger(value.updatedAtMs) || value.updatedAtMs <= 0
      || Object.keys(value).some(key => !['id', 'updatedAtMs'].includes(key))) {
    throw new Error('Invalid task continuation.');
  }
  return { id: value.id, updatedAtMs: value.updatedAtMs };
}

function text(value, length) {
  if (typeof value !== 'string' || value.length > length * 2 || /\p{Cc}/u.test(value)) {
    throw new Error('Invalid task summary.');
  }
  return value;
}

function count(value) {
  if (value !== null && (!Number.isSafeInteger(value) || value < 0)) throw new Error('Invalid task count.');
  return value;
}

function projectTask(row) {
  if (!validId(row?.id) || !row.status || !Array.isArray(row.steps) || row.steps.length > 50) {
    throw new Error('Invalid task.');
  }
  return {
    id: row.id, title: text(row.title, 100) || row.id, workspace: text(row.workspace, 200),
    status: text(row.status, 40), resumeStatus: text(row.resumeStatus, 40), validation: text(row.validation, 40),
    currentActivity: text(row.currentActivity, 500), summary: text(row.summary, 2000),
    startedAt: text(row.startedAt, 64), updatedAt: text(row.updatedAt, 64),
    toolCallCount: count(row.toolCallCount), activeCalls: count(row.activeCalls),
    runningOperations: count(row.runningOperations ?? null) ?? 0,
    plan: { steps: row.steps.map(step => {
      if (!STEP_STATES.has(step?.status)) throw new Error('Invalid task step.');
      return { title: text(step.title, 300), status: step.status };
    }) }
  };
}

export async function readNativeTaskHistory(bridge, from = null) {
  if (typeof bridge?.readTaskHistory !== 'function') throw new Error('Task history unavailable.');
  const previous = cursor(from);
  const response = await bridge.readTaskHistory(previous);
  if (!Array.isArray(response?.tasks) || response.tasks.length > 50) throw new Error('Invalid task history.');
  const tasks = response.tasks.map(row => ({ ...projectTask(row), sourceCursor: previous }));
  const nextCursor = cursor(response.nextCursor);
  if (new Set(tasks.map(task => task.id)).size !== tasks.length
      || (nextCursor && (!tasks.length || (previous && nextCursor.updatedAtMs === previous.updatedAtMs
        && nextCursor.id === previous.id)))) throw new Error('Invalid task history page.');
  return { tasks, nextCursor };
}

const ACTIONABLE_STATES = new Set(['queued', 'planning', 'running', 'validating']);

export function nativeTaskActions(task) {
  // The native owner, not this UI, rechecks eligibility before and after
  // OS consent. Never send a renderer decision or confirmed flag.
  if (!task || !ACTIONABLE_STATES.has(task.status)
      || typeof task.id !== 'string' || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(task.id)
      || typeof task.startedAt !== 'string' || !/^[!-~]{1,64}$/.test(task.startedAt)) return [];
  return task.runningOperations > 0 ? ['stop', 'cancel'] : ['cancel'];
}

export async function controlNativeTask(bridge, task, action) {
  if (!nativeTaskActions(task).includes(action) || typeof bridge?.controlTask !== 'function') {
    return { message: 'Task control is unavailable. Refresh tasks and check the local service.', refresh: false };
  }
  const unknown = { message: 'Could not confirm the outcome. Check task progress before trying again.', refresh: true };
  let answer;
  try {
    answer = await bridge.controlTask({
      action, id: task.id, startedAt: task.startedAt, cursor: cursor(task.sourceCursor ?? null)
    });
  } catch {
    // IPC can be interrupted after a request reaches the owner. No replay.
    return unknown;
  }
  switch (answer?.state) {
    case 'declined': return { message: 'No changes made.', refresh: false };
    case 'unavailable': return { message: 'Task control is unavailable. Check the local service in Connection.', refresh: false };
    case 'conflict': return { message: 'The task changed. No request was sent. Review its latest progress.', refresh: true };
    case 'busy': return { message: 'The local service is busy. No request was sent.', refresh: false };
    case 'stopRequested': {
      if (action !== 'stop' || !Number.isSafeInteger(answer.count) || answer.count < 1) return unknown;
      return { message: 'Stop requested for ' + answer.count + (answer.count === 1 ? ' action.' : ' actions.'), refresh: true };
    }
    case 'noRunningActions':
      return action === 'stop' ? { message: 'No matching action needed to be stopped.', refresh: true } : unknown;
    case 'cancelled':
    case 'cancelling': {
      if (action !== 'cancel' || typeof answer.cleanupConfirmed !== 'boolean') return unknown;
      const message = answer.state === 'cancelled' ? 'Task cancelled.' : 'Task cancellation requested.';
      return { message: message + (answer.cleanupConfirmed ? '' : ' Process cleanup remains unconfirmed.'), refresh: true };
    }
    default: return unknown;
  }
}

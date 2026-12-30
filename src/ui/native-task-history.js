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
  const tasks = response.tasks.map(projectTask);
  const nextCursor = cursor(response.nextCursor);
  if (new Set(tasks.map(task => task.id)).size !== tasks.length
      || (nextCursor && (!tasks.length || (previous && nextCursor.updatedAtMs === previous.updatedAtMs
        && nextCursor.id === previous.id)))) throw new Error('Invalid task history page.');
  return { tasks, nextCursor };
}

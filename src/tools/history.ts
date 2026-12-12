import { createHash } from 'node:crypto';
import { getTaskHistoryDir, listSessionSummaryPage, listRecentSessionEventPage } from '../taskHistoryStorage.ts';
import type { SessionPageCursor, EventPageCursor } from '../taskHistoryStorage.ts';
import { principalFingerprint, principalForContext } from '../mcp/principal.ts';
import { assertAuthorizedToolCall } from '../mcp/authorizationPolicy.ts';
import { boundResponsePayload, responseByteLimit } from './responseBudget.js';
import { historyProjector } from './legacyHistoryProjection.js';
import { OPERATION_IDS as OP } from './operationIds.js';

type HistoryArgs = { workspace: string; kind?: 'tasks' | 'activity'; taskId?: string; limit?: number; cursor?: string; maxResponseBytes?: number };
type HistoryRecord = Record<string, any>;
type HistoryContext = { principal?: any; connector?: boolean };
const INTERNAL_OPERATIONS = new Set<string>(Object.values(OP));

function workspaceHistory(config: Record<string, any>, args: HistoryArgs, context: HistoryContext = {}) {
  const workspace = String(args.workspace || '').trim();
  if (!workspace) throw historyError('Workspace is required for history.');
  const identity = principalForContext(context, context.connector === true);
  assertAuthorizedToolCall({ principal: identity, operationName: OP.WORK_HISTORY, workspace });
  const principal = principalFingerprint(identity);
  const kind = args.kind === 'activity' ? 'activity' : 'tasks';
  if (args.taskId && kind !== 'activity') throw historyError('taskId applies to kind activity. Omit taskId to list task summaries.');
  const scope = createHash('sha256').update(JSON.stringify([workspace, principal, kind, args.taskId || ''])).digest('base64url');
  const cursor = decodeCursor(args.cursor, scope, kind);
  const options = { workspace, principalFingerprint: principal, limit: Math.min(100, Math.max(1, Number(args.limit) || 20)), includeCursors: true };
  const directory = getTaskHistoryDir(config);
  if (kind === 'activity') {
    const page = listRecentSessionEventPage(directory, { ...options, ...(args.taskId ? { taskId: args.taskId } : {}), cursor: cursor as EventPageCursor | null });
    const project = historyProjector('activity');
    const entries = page.items.map((row: HistoryRecord) => project([
      row.eventId || row.id, row.operationId, row.taskId, row.timestamp || row.at,
      activityOperation(row), row.status,
      row.summary || row.title || '', row.errorCode || row.metadata?.errorCode
    ], workspace, encodeCursor(row._pageCursor, scope)));
    return boundResponsePayload({ ok: true, workspace, kind, entries, cursor: encodeCursor(page.cursor, scope), hasMore: page.hasMore }, responseByteLimit(args.maxResponseBytes) - 1024);
  }
  const page = listSessionSummaryPage(directory, { ...options, cursor: cursor as SessionPageCursor | null });
  const project = historyProjector('tasks');
  const tasks = page.items.map((row: HistoryRecord) => project([
    row.id || row.taskId, row.title || '', row.status, row.updatedAt || row.lastActivityAt, row.startedAt, row.endedAt
  ], workspace, encodeCursor(row._pageCursor, scope)));
  return boundResponsePayload({ ok: true, workspace, kind, tasks, cursor: encodeCursor(page.cursor, scope), hasMore: page.hasMore }, responseByteLimit(args.maxResponseBytes) - 1024);
}
// Settled tracker events retain the public tool name alongside the resolved
// internal operation. Keep the audit label only for a known operation; older
// string records and unrecognized metadata preserve their existing tool label.
function activityOperation(row: HistoryRecord): unknown {
  if (!row.tool || typeof row.tool !== 'object') return row.tool;
  const operation = row.metadata?.internalOperation;
  return typeof operation === 'string' && INTERNAL_OPERATIONS.has(operation) ? operation : row.tool.name;
}
function encodeCursor(cursor: unknown, scope: string): string { return cursor ? Buffer.from(JSON.stringify({ scope, cursor })).toString('base64url') : ''; }
function decodeCursor(value: string | undefined, scope: string, kind: string): SessionPageCursor | EventPageCursor | null {
  if (!value) return null;
  try {
    const parsed = JSON.parse(Buffer.from(value, 'base64url').toString('utf8'));
    const c = parsed?.cursor;
    if (parsed.scope !== scope || !c || typeof c !== 'object') throw new Error();
    if (kind === 'tasks' && typeof c.id === 'string' && Number.isFinite(c.updatedAtMs) && c.updatedAtMs > 0) return c;
    if (kind === 'activity' && typeof c.taskId === 'string' && typeof c.eventTimestamp === 'string' && Number.isFinite(c.taskUpdatedAtMs) && c.taskUpdatedAtMs > 0 && Number.isInteger(c.eventIndex) && c.eventIndex >= 0) return c;
  } catch {}
  throw historyError('Invalid history cursor for this principal, workspace, kind, or taskId. Start a new history page without cursor.');
}
function historyError(message: string) { return Object.assign(new Error(message), { code: 'INVALID_HISTORY_REQUEST', retryable: true }); }
export { workspaceHistory };

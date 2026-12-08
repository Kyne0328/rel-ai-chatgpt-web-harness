import {
  controlDashboardTask,
  runWorkspaceValidation,
  workspacePathPreflight
} from '../core/dashboard-actions.ts';
import { readJsonBody, sendJson } from './io.ts';
import type { HttpRouteContext } from './types.ts';

export async function handleProjectFileAccess(ctx: HttpRouteContext): Promise<void> {
  // Only the authenticated dashboard and its installed desktop host provide
  // this no-argument read. No query parameters can select config or policy.
  if (ctx.parsed.search) { sendJson(ctx.res, 400, {state:'unavailable'}); return; }
  const read = ctx.options.getProjectFileAccess;
  try {
    const state = read ? (await read()).state : 'unsupported';
    sendJson(ctx.res, 200, { state: ['on', 'off', 'missing', 'unavailable', 'unsupported'].includes(state) ? state : 'unavailable' });
  }
  catch { sendJson(ctx.res, 503, {state:'unavailable'}); }
}

async function handleOpenFolder(ctx: HttpRouteContext): Promise<void> {
  if (typeof ctx.options.openProjectFolder !== 'function') {
    sendJson(ctx.res, 200, { ok: false, unsupported: true, error: 'Opening folders is only available in the Rel.AI desktop app.' });
    return;
  }
  try {
    const payload = await readJsonBody(ctx.req, ctx.options.maxBodyBytes);
    const workspaceAlias = String(payload.workspace || '').trim();
    if (!workspaceAlias) throw new Error('workspace is required');
    const { state } = await ctx.options.openProjectFolder(workspaceAlias);
    sendJson(ctx.res, 200, { ok: state === 'opened', state });
  } catch (error) {
    sendJson(ctx.res, 200, { ok: false, error: errorMessage(error) });
  }
}

async function handleWorkspaceChecks(ctx: HttpRouteContext): Promise<void> {
  try {
    const payload = await readJsonBody(ctx.req, ctx.options.maxBodyBytes);
    const workspace = String(payload.workspace || '').trim();
    if (!workspace) throw new Error('workspace is required');
    sendJson(ctx.res, 200, await runWorkspaceValidation(workspace));
  } catch (error) {
    sendJson(ctx.res, 200, { ok: false, error: errorMessage(error) });
  }
}

async function handleTaskControl(ctx: HttpRouteContext): Promise<void> {
  try {
    const payload = await readJsonBody(ctx.req, ctx.options.maxBodyBytes);
    const action = String(payload.action || '').trim();
    const workId = String(payload.work_id || payload.workId || '').trim();
    const operationId = String(payload.operationId || '').trim();
    if (action !== 'stop' && action !== 'cancel' && action !== 'goal_stop') throw new Error('Unknown task control action.');
    if (!workId) throw new Error('work_id is required');
    sendJson(ctx.res, 200, await controlDashboardTask(action, workId, operationId));
  } catch (error) {
    sendJson(ctx.res, 200, { ok: false, error: errorMessage(error) });
  }
}

async function handlePickFolder(ctx: HttpRouteContext): Promise<void> {
  if (typeof ctx.options.pickFolder !== 'function') {
    sendJson(ctx.res, 200, { ok: false, unsupported: true, error: 'Native folder picker is only available in the Rel.AI desktop launcher.' });
    return;
  }
  try {
    const picked = await ctx.options.pickFolder();
    if (!picked) {
      sendJson(ctx.res, 200, { ok: false, canceled: true });
      return;
    }
    sendJson(ctx.res, 200, workspacePathPreflight(picked));
  } catch (error) {
    sendJson(ctx.res, 200, { ok: false, error: errorMessage(error) });
  }
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export { handleOpenFolder, handlePickFolder, handleTaskControl, handleWorkspaceChecks, workspacePathPreflight };

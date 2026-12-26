import { applyDeviceSettings, dispatchDeviceAction, getDeviceSettings } from '../core/deviceConsole.js';
import { readJsonBody, sendJson } from './io.ts';
import type { HttpRouteContext } from './types.ts';

export function handleDeviceSettings(ctx: HttpRouteContext): void {
  try { sendJson(ctx.res, 200, getDeviceSettings()); }
  catch (error) { sendJson(ctx.res, 503, { ok:false, error: description(error) }); }
}

export async function handleUpdateDeviceSettings(ctx: HttpRouteContext): Promise<void> {
  try {
    const body = await readJsonBody(ctx.req, ctx.options.maxBodyBytes);
    sendJson(ctx.res, 200, applyDeviceSettings(body));
  } catch (error) {
    sendJson(ctx.res, 400, { ok:false, error: description(error) });
  }
}

export async function handleDeviceAction(ctx: HttpRouteContext): Promise<void> {
  try {
    const body = await readJsonBody(ctx.req, ctx.options.maxBodyBytes);
    const result = await dispatchDeviceAction(body);
    sendJson(ctx.res, result?.ok === false ? 400 : 200, result);
  } catch (error) {
    sendJson(ctx.res, 400, { ok:false, error: description(error) });
  }
}

function description(error: unknown): string {
  return error instanceof Error ? error.message : 'Device request could not be completed.';
}

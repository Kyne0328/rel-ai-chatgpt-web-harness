import { telemetrySettingsPatchSchema } from '../contracts/telemetry.ts';
import { getTelemetrySettings, updateTelemetryDiagnosticsEnabled } from '../core/telemetry-settings.ts';
import { readJsonBody, sendJson } from './io.ts';
import type { HttpRouteContext } from './types.ts';

function handleApiTelemetry(ctx: HttpRouteContext): void {
  sendJson(ctx.res, 200, getTelemetrySettings());
}

async function handleApiTelemetryAction(ctx: HttpRouteContext): Promise<void> {
  try {
    const payload = await readJsonBody(ctx.req, ctx.options.maxBodyBytes);
    const parsed = telemetrySettingsPatchSchema.safeParse(payload);
    if (!parsed.success) throw new Error('Diagnostic telemetry enabled must be a boolean.');
    const result = await updateTelemetryDiagnosticsEnabled(
      parsed.data.diagnosticsEnabled, parsed.data.expectedDiagnosticsEnabled
    );
    sendJson(ctx.res, result.code === 'DIAGNOSTICS_CHANGED' ? 409 : 200, result);
  } catch (error) {
    sendJson(ctx.res, 200, { ok: false, error: error instanceof Error ? error.message : String(error) });
  }
}

export { handleApiTelemetry, handleApiTelemetryAction };

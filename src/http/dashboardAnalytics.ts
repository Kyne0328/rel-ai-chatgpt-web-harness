import { isDashboardAuthorized } from './auth.ts';
import { sendJson } from './io.ts';
import { mcpAuthorization } from './mcpAuth.ts';
import type { HttpRouteContext } from './types.ts';

export async function handleNativeMonthlyAnalytics(ctx: HttpRouteContext): Promise<void> {
  const read = ctx.options.readNativeMonthlyAnalytics;
  if (!read || ctx.req.socket.remoteAddress !== '127.0.0.1' || ctx.req.headers.host !==
    '127.0.0.1:' + ctx.req.socket.localPort) {
    sendJson(ctx.res, 404, { ok: false });
    return;
  }
  const match = /^\?month=(\d{4}-(?:0[1-9]|1[0-2]))$/u.exec(ctx.parsed.search);
  if (ctx.req.method !== 'GET' || !match?.[1] || match[1].startsWith('0000-') ||
      ctx.req.headers['transfer-encoding'] || Number(ctx.req.headers['content-length'] ?? 0) !== 0) {
    sendJson(ctx.res, 400, { ok: false });
    return;
  }
  try {
    // A dashboard cookie alone (or an independently authorized MCP tunnel)
    // cannot opt in. Require the same local owner selected by normal MCP.
    if (!ctx.options.token || mcpAuthorization(ctx.req, ctx.options)?.authInfo.clientId !== 'secure-tunnel') {
      sendJson(ctx.res, 401, { ok: false });
      return;
    }
    const analytics = await read(match[1]);
    if (!isDashboardAuthorized(ctx.req, ctx.parsed, ctx.options, ctx.res)) {
      sendJson(ctx.res, 401, { ok: false });
      return;
    }
    sendJson(ctx.res, 200, { ok: true, analytics });
  } catch {
    sendJson(ctx.res, 503, { ok: false });
  }
}

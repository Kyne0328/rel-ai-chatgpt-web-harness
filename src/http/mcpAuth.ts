import type { IncomingMessage, ServerResponse } from 'node:http';

import { createLocalMcpAuthorization, createTunnelMcpAuthorization, type McpAuthorization } from '../core/mcp-runtime.ts';
import { MCP_AUTH_MODE, type McpAuthMode } from '../contracts/mcp.ts';
import { isAuthorized, sendJson } from './io.ts';
import type { ResolvedHttpServerOptions } from './types.ts';

function mcpAuthorization(
  req: IncomingMessage,
  options: Pick<ResolvedHttpServerOptions, 'token' | 'allowNoAuth' | 'getTunnelIds'>
    & Partial<Pick<ResolvedHttpServerOptions, 'admitConfiguredBearer' | 'admitDesktopConfiguredBearer'>>
): McpAuthorization | null {
  const authorization = String(req.headers.authorization || '');
  const admit = options.admitConfiguredBearer;
  if (admit) {
    // The selected role has no second policy or fallback on an ordinary deny
    // or on owner failure. The SDK still materializes its original principal.
    return admit(authorization) === 'local_admin'
      ? localAuthorization(MCP_AUTH_MODE.STATIC_BEARER, 'secure-tunnel') : null;
  }
  const desktop = options.admitDesktopConfiguredBearer;
  if (desktop) {
    const decision = desktop(authorization);
    if (decision === 'local_admin') return localAuthorization(MCP_AUTH_MODE.STATIC_BEARER, 'secure-tunnel');
    // Only an ordinary Rust denial can continue to the separate stock tunnel
    // policy. An unavailable owner cannot reenter the old local comparison.
    if (decision !== null) throw new Error('Installed local MCP bearer owner unavailable.');
    if (!options.token || !options.getTunnelIds) return null;
  } else if (isAuthorized(req, { ...options, allowNoAuth: false })) {
    return localAuthorization(MCP_AUTH_MODE.STATIC_BEARER, 'secure-tunnel');
  }
  if (options.token && options.getTunnelIds) {
    return createTunnelMcpAuthorization(options.token, authorization, options.getTunnelIds());
  }
  if (!options.token && options.allowNoAuth === true) {
    return localAuthorization(MCP_AUTH_MODE.LOCAL_NO_AUTH, 'local-no-auth');
  }
  return null;
}

function localAuthorization(authMode: McpAuthMode, clientId: string): McpAuthorization {
  return createLocalMcpAuthorization(authMode, clientId);
}

function unauthorizedMcp(res: ServerResponse<IncomingMessage>): void {
  if (res.headersSent) return;
  res.setHeader('WWW-Authenticate', 'Bearer realm="rel-ai-local"');
  sendJson(res, 401, {
    ok: false,
    error: 'Authorization required. The local MCP endpoint accepts only the private Rel.AI bearer token supplied by OpenAI tunnel-client.'
  });
}

export { mcpAuthorization, unauthorizedMcp };

// relai-package: legacy-node-stdio begin
import { serveStdio } from '@modelcontextprotocol/server/stdio';
// relai-package: legacy-node-stdio end
import { timingSafeEqual } from 'node:crypto';
import type { ServerResponse } from 'node:http';
import { tunnelLocalToken } from '../mcp/tunnelIdentity.js';
import { readConfig } from '../config.js';
import { scheduleLocalTransportEvent } from '../localAnalytics.ts';
// relai-package: legacy-node-stdio begin
import { createRelaiCoreRuntime } from './runtime.ts';
// relai-package: legacy-node-stdio end
import { createLocalAdminPolicy } from '../mcp/authorizationPolicy.ts';
import { MCP_AUTH_MODE, type McpAuthMode } from '../contracts/mcp.ts';
import { mcpConnectionManager } from '../mcp/connectionManager.js';
import {
  LEGACY_LIFECYCLE_METHODS,
  MCP_PROTOCOL_VERSION,
  validateJsonRpcRequestEnvelope
} from '../mcp/protocol.js';
import {
  createHttpPrincipal,
  // relai-package: legacy-node-stdio begin
  createStdioPrincipal,
  // relai-package: legacy-node-stdio end
  principalFingerprint,
} from '../mcp/principal.ts';
import {
  bindInstalledHttpPrincipal,
  // relai-package: legacy-node-stdio begin
  bindInstalledStdioPrincipal,
  // relai-package: legacy-node-stdio end
  installedActionTransport,
} from '../mcp/installedActionProtocol.ts';
import { handleMcpEventRequest } from '../mcp/events.ts';
import { buildToolManifest } from '../mcp/toolManifest.js';
import { acknowledgeFallbackCompletionDelivery } from '../mcp/fallbackExecutions.js';
import {
  handleTransportFallbackRequest,
  // relai-package: legacy-node-stdio begin
  createFallbackAwareStdioTransport,
  // relai-package: legacy-node-stdio end
} from '../mcp/transportFallback.ts';
import { createRelaiMcpServer, SERVER_INSTANCE_ID } from '../mcpServer.ts';
import {
  measurePerformancePhase,
  measurePerformancePhaseSync,
  performanceTimingAttributes,
  withPerformanceBreakdownIfAbsent
} from '../performanceObservability.ts';
import { runSpan, setSpanAttributes } from '../telemetry.ts';
import { withInstalledUiStartProbe as observeInstalledUiStart } from '../transportTiming.ts';

export { LEGACY_LIFECYCLE_METHODS, MCP_PROTOCOL_VERSION, SERVER_INSTANCE_ID };
export { recordTransportTiming } from '../transportTiming.ts';

export interface McpAuthorization {
  authMode: McpAuthMode;
  authInfo: {
    clientId: string;
    scopes: string[];
    authorizationPolicy: unknown;
  };
}

export interface CoreMcpRequestContext {
  readonly config: Record<string, unknown>;
  readonly principal: unknown;
}

export interface McpEnvelopeValidation extends Record<string, unknown> {
  readonly ok: boolean;
  readonly code?: number;
  readonly error?: string;
  readonly data?: unknown;
}

export interface McpTransportResponse {
  readonly status?: number;
  readonly body?: Record<string, unknown> | null;
  readonly onDelivered?: () => void;
}

export function createLocalMcpAuthorization(authMode: McpAuthMode, clientId: string): McpAuthorization {
  return {
    authMode,
    authInfo: { clientId, scopes: ['mcp'], authorizationPolicy: createLocalAdminPolicy() }
  };
}

export function createTunnelMcpAuthorization(localToken: string, authorization: string, tunnelIds: readonly string[]): McpAuthorization | null {
  const supplied = Buffer.from(authorization.trim());
  for (const tunnelId of [...new Set(tunnelIds)].slice(0, 13)) {
    const expected = Buffer.from('Bearer ' + tunnelLocalToken(localToken, tunnelId));
    if (supplied.length === expected.length && timingSafeEqual(supplied, expected)) {
      return createLocalMcpAuthorization(MCP_AUTH_MODE.STATIC_BEARER, 'secure-tunnel:' + tunnelId);
    }
  }
  return null;
}

export function createMcpServerForRequest(
  authInfo: Record<string, unknown>,
  era: string
): ReturnType<typeof createRelaiMcpServer> {
  const authMode = String(authInfo.authMode || MCP_AUTH_MODE.STATIC_BEARER);
  const principal = createHttpPrincipal(authInfo, authMode);
  bindInstalledHttpPrincipal(principal);
  return createRelaiMcpServer({
    config: readConfig(),
    publicHttpOnly: true,
    transportType: 'streamable-http',
    legacyCompatibility: era === 'legacy',
    principal,
    requestId: String(authInfo.relaiRequestId || '')
  });
}

export function createMcpRequestContext(authInfo: Record<string, unknown>, authMode: string): CoreMcpRequestContext {
  const principal = createHttpPrincipal(authInfo, authMode);
  bindInstalledHttpPrincipal(principal);
  return Object.freeze({ config: readConfig(), principal });
}

// The HTTP adapter selects the fixed fixture request; Core owns the installed
// principal binding and delegates only an authenticated owner to the probe.
export function withInstalledUiStartProbe<T>(
  context: CoreMcpRequestContext,
  response: ServerResponse,
  dispatch: () => T,
  nonce?: unknown,
  fixture: 'ui' | 'browser' = 'ui'
): T {
  return installedActionTransport(context.principal) === 'authenticated-http'
    ? observeInstalledUiStart(response, dispatch, nonce, fixture) : dispatch();
}

export function validateMcpRequestEnvelope(message: unknown): McpEnvelopeValidation {
  return validateJsonRpcRequestEnvelope(message) as McpEnvelopeValidation;
}

export function noteMcpAuthenticationFailure(reason: string): void {
  mcpConnectionManager.noteAuthenticationFailure(reason);
}

export function beginMcpRequest(details: Record<string, unknown>): string {
  return mcpConnectionManager.beginRequest(details);
}

export function finishMcpRequest(requestId: string, details: Record<string, unknown>): void {
  mcpConnectionManager.finishRequest(requestId, details);
}

export function recordMcpTransportEvent(event: string, details: Record<string, unknown> = {}): void {
  try {
    scheduleLocalTransportEvent(readConfig(), { event });
  } catch {}
  try {
    mcpConnectionManager.record(`mcp_transport_${event}`, details);
  } catch {}
}

export function observeMcpRequestManifest(context: CoreMcpRequestContext, method: string): Promise<void> {
  return mcpConnectionManager.observeManifest(buildToolManifest(context.config), method);
}

export function handleMcpFallbackRequest(
  context: CoreMcpRequestContext,
  message: unknown,
  options: Record<string, unknown>
): Promise<McpTransportResponse | null | undefined> {
  return handleTransportFallbackRequest(context.config, message, {
    ...options,
    principal: context.principal,
    transportType: 'streamable-http'
  }) as Promise<McpTransportResponse | null | undefined>;
}

export function acknowledgeMcpFallbackCompletionDelivery(
  context: CoreMcpRequestContext,
  requestId: unknown
): boolean {
  return acknowledgeFallbackCompletionDelivery(principalFingerprint(context.principal), requestId);
}

export function handleMcpEventsRequest(
  context: CoreMcpRequestContext,
  message: Record<string, unknown>
): Promise<Record<string, unknown> | null> {
  return handleMcpEventRequest(context.config, context.principal, message);
}

export function withMcpPerformanceBreakdown<T>(operation: () => T): T {
  return withPerformanceBreakdownIfAbsent(operation);
}

export function measureMcpPhase<T>(name: string, operation: () => Promise<T> | T): Promise<T> {
  return Promise.resolve(measurePerformancePhase(name, operation));
}

export function measureMcpPhaseSync<T>(name: string, operation: () => T): T {
  return measurePerformancePhaseSync(name, operation);
}

export function finishMcpSpanTimings(): void {
  setSpanAttributes(performanceTimingAttributes());
}

export function runMcpRequestSpan<T>(
  context: CoreMcpRequestContext,
  details: { protocolVersion?: unknown; method?: unknown; principalId?: unknown; carrier?: Record<string, unknown>; metadata?: Record<string, unknown> },
  callback: () => Promise<T>
): Promise<T> {
  return runSpan(context.config, 'relai.mcp.request', {
    'mcp.protocol.version': String(details.protocolVersion || ''),
    'mcp.method': String(details.method || ''),
    'mcp.authenticated': Boolean(details.principalId)
  }, callback, { carrier: mcpTraceCarrier(details.carrier || {}, details.metadata || {}) });
}

function mcpTraceCarrier(headers: Record<string, unknown>, metadata: Record<string, unknown>): Record<string, unknown> {
  // A caller-owned header context wins as a unit, including malformed context.
  // Never combine one caller's parent with another caller's trace state.
  if (Object.keys(headers).some(key => ['traceparent', 'tracestate'].includes(key.toLowerCase()))) return headers;
  const carrier = { ...headers };
  for (const key of ['traceparent', 'tracestate']) {
    const value = metadata[key];
    if (typeof value === 'string' && value.length <= 512) carrier[key] = value;
  }
  // OpenTelemetry validates the W3C values. Other MCP metadata, including
  // baggage, is deliberately excluded from this fallback carrier.
  return carrier;
}

// relai-package: legacy-node-stdio begin
export async function startMcpStdio(): Promise<unknown> {
  const coreRuntime = createRelaiCoreRuntime({ownsProcessWorkWriter:true});
  coreRuntime.start();
  const config = coreRuntime.config;
  const principal = createStdioPrincipal();
  bindInstalledStdioPrincipal(principal);
  let acceptingRequests = true;
  const admittedRequests = new Set<Promise<unknown>>();
  const withAdmittedRequest = <T>(operation: () => T | Promise<T>): Promise<T> => {
    if (!acceptingRequests) return Promise.reject(new Error('Stdio service is stopping.'));
    // Track the callback itself, not just its abort signal or response delivery.
    const request = Promise.resolve().then(operation);
    admittedRequests.add(request);
    void request.then(() => admittedRequests.delete(request), () => admittedRequests.delete(request));
    return request;
  };
  const transport: ReturnType<typeof createFallbackAwareStdioTransport> = createFallbackAwareStdioTransport({
    config, principal, withAdmittedRequest
  });
  let cleanupPromise: Promise<void> | undefined;
  let stoppingOnSignal = false;
  const cleanup = (closeTransport = false): Promise<void> => {
    acceptingRequests = false;
    // Publish the promise before closing the transport: its onclose handler
    // can call back into cleanup while stopping a still-connected client.
    cleanupPromise ??= Promise.resolve().then(async () => {
      let transportClosed = true;
      if (closeTransport) {
        try { await transport.close(); }
        catch { transportClosed = false; }
      }
      // Closing the SDK transport aborts handlers but does not join them. A
      // handler can still settle Work after abort; join before the final flush.
      const drained=await Promise.allSettled([...admittedRequests, transport.drain()]);
      const result=await coreRuntime.shutdown();
      const owner=await coreRuntime.finishWorkTransport(transportClosed && drained.every(item=>item.status==='fulfilled'));
      return transportClosed && result.clean === true && owner;
    }).catch(() => false).then(clean => {
      if (clean) return;
      process.exitCode = 1;
      console.error('[rel-ai-mcp] Shutdown cleanup could not be confirmed.');
    });
    return cleanupPromise;
  };

  const stopOnSignal = () => {
    // Repeated signals must not bypass the first signal's durable drain.
    if (stoppingOnSignal) return;
    stoppingOnSignal = true;
    void cleanup(true).then(() => process.exit(process.exitCode ?? 0));
  };
  process.on('SIGINT', stopOnSignal);
  process.on('SIGTERM', stopOnSignal);
  process.once('beforeExit', () => { void cleanup(); });

  const handle = serveStdio(
    () => createRelaiMcpServer({
      config,
      transportType: 'stdio',
      principal,
      withAdmittedRequest
    }),
    {
      legacy: 'reject',
      transport,
      onerror(error: unknown) {
        console.error(`[rel-ai-mcp] MCP stdio error: ${error instanceof Error ? error.message : String(error)}`);
      }
    }
  );

  const sdkOnClose = transport.onclose;
  transport.onclose = () => {
    sdkOnClose?.();
    void cleanup();
  };
  return handle;
}
// relai-package: legacy-node-stdio end

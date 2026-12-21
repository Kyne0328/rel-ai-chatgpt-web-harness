// Private, ordinary package-to-canonical-Rust channel. Public MCP input is
// never an authenticated principal, transport role, package path or profile.
import { randomUUID } from 'node:crypto';
import type { PrincipalIdentity } from '../contracts/authorization.ts';
import { MCP_AUTH_MODE } from '../contracts/mcp.ts';
import { CAPABILITIES } from './authorizationPolicy.ts';
import { principalFingerprint, principalKind } from './principal.ts';
import { PRINCIPAL_KIND } from './contracts.ts';

type InstalledTransport = 'dashboard-work-cancel' | 'dashboard-work-stop' | 'stdio' | 'authenticated-http' | 'developer-loopback-http';
type InstalledTool = 'relai_read' | 'relai_snapshot' | 'relai_search' | 'relai_changes' | 'relai_exec' | 'relai_process' | 'relai_work' | 'relai_validate' | 'relai_inspect' | 'relai_compose' | 'relai_computer' | 'relai_ui' | 'relai_browser' | 'relai_publish' | 'relai_edit' | 'relai_desktop';
type InstalledRequest = Readonly<
  { method: 'tools/call'; tool: InstalledTool; arguments: Record<string, unknown> }
  | { method: 'resources/read'; uri: string }
>;
export const INSTALLED_ACTION_VERSION = 2;
const MAX_FRAME_BYTES = 1024 * 1024;
const sourcePrincipals = new WeakMap<PrincipalIdentity, { role: InstalledTransport; fingerprint: string }>();
function remember(principal: Readonly<PrincipalIdentity>, role: InstalledTransport): void {
  sourcePrincipals.set(principal, Object.freeze({ role, fingerprint: principalFingerprint(principal) }));
}
const adminCapabilities: readonly string[] = Object.values(CAPABILITIES);

export function bindInstalledStdioPrincipal(principal: Readonly<PrincipalIdentity>): void {
  if (principalKind(principal) === PRINCIPAL_KIND.STDIO_SESSION) remember(principal, 'stdio');
}

// Called only in core's authenticated HTTP request factories, not by a tool
// callback. The two stock HTTP token classes mint this exact grant. Limited
// or arbitrary policy values must never be promoted to the local owner.
export function bindInstalledHttpPrincipal(principal: Readonly<PrincipalIdentity>): void {
  const policy = principal.authorizationPolicy;
  if (!policy || typeof policy !== 'object' || Array.isArray(policy)) return;
  const { version, kind, capabilities, workspaces } = policy as Record<string, unknown>;
  if (version !== 1 || kind !== 'local_admin' || !Array.isArray(workspaces)
    || workspaces.length !== 1 || workspaces[0] !== '*' || !Array.isArray(capabilities)
    || capabilities.length !== adminCapabilities.length || !adminCapabilities.every(name => capabilities.includes(name))) return;
  if (principal.authMode === MCP_AUTH_MODE.STATIC_BEARER
    && (principal.clientId === 'secure-tunnel' || principal.clientId?.startsWith('secure-tunnel:'))) {
    remember(principal, 'authenticated-http');
  } else if (principal.authMode === MCP_AUTH_MODE.LOCAL_NO_AUTH && principal.clientId === 'local-no-auth') {
    // Shipped --allow-no-auth is an intentional developer loopback mode,
    // never the ordinary installed desktop's authorized HTTP mode.
    remember(principal, 'developer-loopback-http');
  }
}

// Only the registered caller identity can select the private transport.
// An Exec stream must select its role before reserving the process group.
export function installedActionTransport(principal: unknown): InstalledTransport | null {
  return principal && typeof principal === 'object'
    ? sourcePrincipals.get(principal as PrincipalIdentity)?.role ?? null : null;
}

export function installedActionEnvelope(principal: unknown, request: InstalledRequest, traceDispatch = false, localStop: boolean | 'cancel' = false): {
  role: InstalledTransport; requestId: string; principalFingerprint: string; bytes: Buffer;
} | null {
  // The authenticated local dashboard already has a private task-control
  // path. Do not register it as an MCP session or forge an HTTP receipt.
  const receipt = localStop && !traceDispatch && principalKind(principal) === PRINCIPAL_KIND.LOCAL_TRUSTED
    && request.method === 'tools/call' && request.tool === 'relai_work' && request.arguments.action === (localStop === 'cancel' ? 'cancel' : 'stop')
    ? {role:localStop === 'cancel' ? 'dashboard-work-cancel' as const : 'dashboard-work-stop' as const, fingerprint:principalFingerprint(principal)}
    : !localStop && principal && typeof principal === 'object' ? sourcePrincipals.get(principal as PrincipalIdentity) : null;
  if (!receipt) return null;
  const requestId = randomUUID();
  const bytes = Buffer.from(JSON.stringify({
    version: INSTALLED_ACTION_VERSION, requestId, principalFingerprint: receipt.fingerprint, request,
    ...(traceDispatch ? { traceDispatch:true } : {})
  }) + '\n');
  // Exec's request carries the bounded command argv + host-approved environment,
  // not command input/output. Those are raw streams. Do not widen ordinary MCP.
  const limit = request.method === 'tools/call' && (request.tool === 'relai_exec'
    || (!traceDispatch && request.tool === 'relai_validate' && request.arguments.action === 'checks-unit'))
    ? 32 * MAX_FRAME_BYTES : MAX_FRAME_BYTES;
  if (bytes.length > limit) return null;
  return { role: receipt.role, requestId, principalFingerprint: receipt.fingerprint, bytes };
}

export type { InstalledRequest, InstalledTool, InstalledTransport };

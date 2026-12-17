import { AsyncLocalStorage } from 'node:async_hooks';
import { randomUUID } from 'node:crypto';
import { performance } from 'node:perf_hooks';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { BROWSER_LAUNCH_HEADER, observeInstalledUiLaunch, UI_LAUNCH_HEADER, type LaunchFixture } from './installedUiLaunchEvidence.ts';

const phases = new Set([
  'http_entry', 'body_complete', 'runtime_dispatch', 'call_tool_entry',
  'call_tool_return', 'call_tool_error', 'response_finished', 'delivery_interrupted',
  'request_interrupted'
]);
interface TimingScope { transportId: string; started: number; }
const timing = new AsyncLocalStorage<TimingScope>();

// Local, opt-in diagnostics only. Never serialize caller-controlled fields,
// headers, URLs, arguments, results, credentials, or exception/abort messages.
function writeTiming(scope: TimingScope, phase: string): void {
  if (!phases.has(phase)) return;
  try {
    console.error('[rel-ai-mcp:transport-timing] ' + JSON.stringify({
      transportId: scope.transportId,
      phase,
      at: new Date().toISOString(),
      elapsedMs: Math.round(Math.max(0, performance.now() - scope.started) * 1000) / 1000
    }));
  } catch { /* Diagnostics must never change the operation result. */ }
}

export function recordTransportTiming(phase: string): void {
  const scope = timing.getStore();
  if (scope) writeTiming(scope, phase);
}

export function withHttpTransportTiming<T>(
  req: IncomingMessage,
  res: ServerResponse,
  callback: () => T
): T {
  if (process.env.REL_AI_MCP_TRANSPORT_TIMING !== '1'
    || req.method !== 'POST' || String(req.url || '').split('?', 1)[0] !== '/mcp') return callback();
  const scope = { transportId: randomUUID(), started: performance.now() };
  return timing.run(scope, () => {
    writeTiming(scope, 'http_entry');
    // Node finish means the response was handed to the socket, not that the
    // remote application received it. These callbacks capture the exact scope.
    res.once('finish', () => { writeTiming(scope, 'response_finished'); });
    res.once('close', () => { if (!res.writableFinished) writeTiming(scope, 'delivery_interrupted'); });
    req.once('aborted', () => { writeTiming(scope, 'request_interrupted'); });
    return callback();
  });
}

const uiStartPhases = ['admitted', 'launch-entered', 'launch-resolved', 'context-created',
  'routes-ready', 'page-created', 'navigation-entered', 'navigation-resolved'] as const;
interface UiStartProbe {
  readonly fixture: LaunchFixture;
  phase: number;
  valid: boolean;
  closed: boolean;
  readonly res: ServerResponse;
  launch?: ReturnType<typeof observeInstalledUiLaunch>;
}
const uiStartProbe = new AsyncLocalStorage<UiStartProbe>();

// Only authenticated installed UI #521 and Browser #644 enter this scope. The
// delivery close is diagnostic only; it is not a Work cancellation signal.
export function withInstalledUiStartProbe<T>(
  res: ServerResponse, call: () => T, nonce?: unknown, fixture: LaunchFixture = 'ui'
): T {
  if (process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH !== '1'
    || process.env.REL_AI_MCP_PARENT_CONTROL !== '1'
    || process.argv[1] !== '/usr/libexec/rel-ai-mcp-launcher/resources/bin/rel-ai-mcp-http.js') return call();
  const state: UiStartProbe = {fixture, phase:0, valid:true, closed:false, res};
  state.launch = observeInstalledUiLaunch(nonce, () =>
    uiStartProbe.getStore() === state && state.valid && !state.closed
      && state.phase === (fixture === 'browser' ? 1 : 2), fixture);
  const disposeLaunch = () => {
    state.launch?.dispose();
    state.launch = null;
    res.off('finish', disposeLaunch);
  };
  if (state.launch) res.once('finish', disposeLaunch);
  res.once('close', () => {
    state.closed = true;
    disposeLaunch();
    if (fixture !== 'ui' || res.writableFinished || (!state.phase && state.valid)) return;
    const prefix = state.valid ? '01234567'.slice(0, state.phase) : 'invalid';
    try { process.stderr.write('REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=' + prefix + '\n'); }
    catch { /* This observer never changes the request result. */ }
  });
  try {
    const result = uiStartProbe.run(state, call);
    if (state.launch) void Promise.resolve(result).then(disposeLaunch, disposeLaunch);
    return result;
  } catch (error) {
    disposeLaunch();
    throw error;
  }
}

// Bracket only a newly allocated ephemeral session. Reuse, a failed navigation,
// a concurrent request or a second launch cannot supply this receipt.
export function beginInstalledBrowserLaunch(sessionId: string): (() => void) | undefined {
  const state = uiStartProbe.getStore();
  if (state?.fixture !== 'browser' || !state.launch || state.closed) return;
  if (state.phase !== 0) { state.valid = false; return; }
  state.phase = 1;
  return () => {
    if (uiStartProbe.getStore() !== state || state.phase !== 1) return;
    state.phase = 2;
    confirmLaunch(state, sessionId, BROWSER_LAUNCH_HEADER);
  };
}

export function confirmInstalledUiStartLaunch(sessionId: string): void {
  const state = uiStartProbe.getStore();
  if (state?.fixture !== 'ui' || state.phase !== uiStartPhases.length) return;
  confirmLaunch(state, sessionId, UI_LAUNCH_HEADER);
}

function confirmLaunch(state: UiStartProbe, sessionId: string, header: string): void {
  if (!state.launch || !state.valid || state.closed || state.res.destroyed || state.res.headersSent) return;
  const digest = state.launch.confirm(sessionId);
  if (!digest) return;
  try { state.res.setHeader(header, digest); }
  catch { /* A missing witness fails only the installed acceptance fixture. */ }
}

export function recordInstalledUiStartPhase(phase: (typeof uiStartPhases)[number]): void {
  const state = uiStartProbe.getStore();
  if (state?.fixture !== 'ui' || state.closed || !state.valid) return;
  if (uiStartPhases[state.phase] !== phase) state.valid = false;
  else state.phase++;
}

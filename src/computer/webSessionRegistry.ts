import * as crypto from 'node:crypto';
import { throwIfAborted, withAbort } from '../abortablePromise.ts';
import { uiConsole, uiInteract, uiNavigate, uiNetwork, uiReload, uiScreenshot, uiSnapshot, uiStart, uiStop, uiViewport } from './uiStopOwner.js';
import { taskError } from '../toolActivity.js';
import { confirmInstalledUiStartLaunch, recordInstalledUiStartPhase } from '../transportTiming.ts';
import {
  assertAutomationAttribution,
  createAutomationAttribution,
  taskIdFor,
  type AutomationAttribution,
  type AutomationContext,
  type AutomationWorkspace
} from './automationAttribution.ts';
import {
  launchWebBrowserSession,
  type BrowserInteractionArgs,
  type WebBrowserSession
} from './webBrowserAdapter.ts';
import {
  assertUiSessionId,
  formatHost,
  normalizeAllowedPorts,
  normalizeLoopbackHost,
  normalizePort,
  normalizeProtocol,
  normalizeViewport,
  resolveUiRoute,
  timeoutFor
} from './webPolicy.ts';

const MAX_ACTIVE_SESSIONS = 8;

type UiArgs = Readonly<Record<string, unknown> & BrowserInteractionArgs & {
  action?: unknown;
  port?: unknown;
  protocol?: unknown;
  host?: unknown;
  allowedPorts?: unknown;
  route?: unknown;
  width?: unknown;
  height?: unknown;
  headless?: unknown;
  timeoutMs?: unknown;
  sessionId?: unknown;
  work_id?: unknown;
  fullPage?: unknown;
  maxEntries?: unknown;
  clear?: unknown;
}>;

type UiContext = AutomationContext & Readonly<Record<string, unknown>> & Readonly<{ signal?: AbortSignal }>;

type UiSessionRecord = Readonly<{
  sessionId: string;
  attribution: AutomationAttribution;
  origin: string;
  allowedPorts: ReadonlySet<number>;
  browser: WebBrowserSession;
  createdAt: string;
}>;

type SessionCallback<T> = (record: UiSessionRecord) => Promise<T> | T;

const sessions = new Map<string, UiSessionRecord>();
const pendingStarts = new Set<{ taskId: string; cancelled: boolean; done: Promise<void> }>();
const closingSessions = new Map<string, Promise<void>>();
// Reserve synchronously across owner admission, so concurrent uses cannot
// slip through before Go. Public stops and task/global cleanup share one
// teardown attempt; a failed close remains retryable once the callers drain.
type StopReservation = { callers: number; attempt: Promise<void> | undefined };
const reservedStops = new Map<UiSessionRecord, StopReservation>();
const taskCleanups = new Map<string, Promise<{ stopped: number }>>();
let shutdownPromise: Promise<{ stopped: number }> | null = null;

async function startUiSession(
  workspace: AutomationWorkspace,
  args: UiArgs = {},
  context: UiContext = {},
  config?: unknown
): Promise<Record<string, unknown>> {
  throwIfAborted(context.signal, uiCancellationError);
  if (shutdownPromise) throw taskError('UI_RUNTIME_SHUTTING_DOWN', 'Wait for UI browser shutdown to finish before starting another session.');
  const taskId = taskIdFor(args, context);
  if (taskId && taskCleanups.has(taskId)) throw taskError('UI_SESSION_CLOSING', 'Wait for this work session\'s UI browser cleanup to finish before starting another session.');
  const existing = taskId ? [...sessions.values()].find(record => record.attribution.taskId === taskId) : null;
  const pendingForTask = taskId ? [...pendingStarts].some(pending => pending.taskId === taskId) : false;
  if (existing || pendingForTask) {
    const detail = existing ? `: ${existing.sessionId}` : '';
    throw taskError('UI_SESSION_ALREADY_ACTIVE', `Work session already has an active or starting UI test session${detail}. Stop it before starting another.`);
  }
  if (sessions.size + pendingStarts.size >= MAX_ACTIVE_SESSIONS) {
    throw taskError('UI_SESSION_LIMIT', `Rel.AI supports at most ${MAX_ACTIVE_SESSIONS} concurrent UI test sessions.`);
  }

  const port = normalizePort(args.port, 'port');
  const protocol = normalizeProtocol(args.protocol);
  const host = normalizeLoopbackHost(args.host || '127.0.0.1');
  const allowedPorts = normalizeAllowedPorts(port, args.allowedPorts);
  const origin = `${protocol}://${formatHost(host)}:${port}`;
  const initialUrl = resolveUiRoute(origin, args.route || '/');
  const viewport = normalizeViewport(args.width, args.height);
  const attribution = createAutomationAttribution(workspace, args, context);
  const sessionId = `ui_${crypto.randomBytes(24).toString('base64url')}`;
  const createdAt = new Date().toISOString();
  let resolveStartDone: (() => void) | undefined;
  const startDone = new Promise<void>(resolve => { resolveStartDone = resolve; });
  const pendingStart = { taskId, cancelled: false, done: startDone };
  pendingStarts.add(pendingStart);
  const startState: { launching?: Promise<UiSessionRecord>; record?: UiSessionRecord; publish?: () => void } = {};
  let launchSettled = false;
  let cleanupAttempted = false;
  const finishStart = () => { pendingStarts.delete(pendingStart); resolveStartDone?.(); };
  const assertStartActive = (signal?: AbortSignal) => {
    throwIfAborted(context.signal, uiCancellationError);
    throwIfAborted(signal, uiCancellationError);
    if (pendingStart.cancelled || !pendingStarts.has(pendingStart)) {
      throw taskError('UI_OPERATION_CANCELLED', 'UI browser startup was cancelled during cleanup.');
    }
    if (startState.record && sessions.get(sessionId) !== startState.record) {
      throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
    }
  };
  try {
    // The existing synchronous reservation remains visible to task/global cleanup
    // while the canonical owner prepares, runs and confirms the one browser.
    const result = await uiStart(workspace, config, args, context, Object.freeze({
      check: assertStartActive,
      allowedPortCount: allowedPorts.size,
      deferDispatch(publish: () => void) {
        assertStartActive();
        if (startState.publish) throw taskError('NATIVE_UI_START_UNAVAILABLE', 'UI startup receipt was duplicated.');
        startState.publish = publish;
      },
      async launch(width: number, height: number, headless: boolean, timeoutMs: number, signal?: AbortSignal) {
        assertStartActive(signal);
        if (startState.launching || viewport.width !== width || viewport.height !== height
          || headless !== (args.headless !== false) || timeoutMs !== timeoutFor(args.timeoutMs)) {
          throw taskError('NATIVE_UI_START_UNAVAILABLE', 'UI startup intent changed.');
        }
        const effectSignal = context.signal && signal ? AbortSignal.any([context.signal, signal]) : context.signal ?? signal;
        recordInstalledUiStartPhase('admitted');
        startState.launching = launchWebBrowserSession({ protocol, viewport, headless, allowedPorts }).then(async browser => {
          const acquired: UiSessionRecord = Object.freeze({
            sessionId, attribution, origin, allowedPorts, browser, createdAt
          });
          startState.record = acquired;
          sessions.set(sessionId, acquired);
          browser.onDisconnected(() => {
            if (!closingSessions.has(sessionId)) sessions.delete(sessionId);
          });
          if (pendingStart.cancelled || effectSignal?.aborted) {
            cleanupAttempted = true;
            await closeUiRecord(acquired);
            assertStartActive(effectSignal);
          }
          return acquired;
        }).finally(() => { launchSettled = true; });
        const acquired = await withAbort(startState.launching, effectSignal, uiCancellationError);
        assertStartActive(effectSignal);
        recordInstalledUiStartPhase('navigation-entered');
        const initialNavigation = await withAbort(acquired.browser.navigate(initialUrl, timeoutMs), effectSignal, uiCancellationError);
        assertStartActive(effectSignal);
        return {
          sessionId, url: initialNavigation.url, origin, statusCode: initialNavigation.statusCode ?? null,
          title: initialNavigation.title ?? '', viewport, browserEngine: 'chromium',
          browserProduct: acquired.browser.browserProduct,
          allowedPorts: [...allowedPorts].sort((left, right) => left - right), createdAt
        };
      }
    }));
    assertStartActive();
    confirmInstalledUiStartLaunch(sessionId);
    // The exact held session is now ready to be returned. A failed/aborted
    // native turn must never leave a successful Start receipt behind.
    startState.publish?.();
    return result;
  } catch (error) {
    const acquired = startState.record;
    if (acquired && !cleanupAttempted) await closeUiRecord(acquired).catch(() => {});
    throw error;
  } finally {
    if (startState.launching && !launchSettled) void startState.launching.catch(() => {}).finally(finishStart);
    else finishStart();
  }
}

function withUiSession<T>(
  workspace: AutomationWorkspace,
  args: UiArgs,
  context: UiContext,
  callback: SessionCallback<T>
): Promise<T> | T {
  throwIfAborted(context.signal, uiCancellationError);
  return callback(requireUiSession(workspace, args, context));
}

function requireUiSession(
  workspace: AutomationWorkspace,
  args: UiArgs = {},
  context: UiContext = {},
  allowClosing = false
): UiSessionRecord {
  const sessionId = assertUiSessionId(args.sessionId);
  const record = sessions.get(sessionId);
  // Task/global cleanup revokes public use before awaiting resource teardown.
  if (!record || (!allowClosing && (shutdownPromise || taskCleanups.has(record.attribution.taskId)))) {
    throw taskError('UI_SESSION_NOT_FOUND', `Unknown or closed UI test session: ${sessionId}.`);
  }
  assertAutomationAttribution(record.attribution, workspace, args, context);
  if (!allowClosing && (closingSessions.has(sessionId) || reservedStops.has(record))) throw taskError('UI_SESSION_CLOSING', 'Wait for UI browser cleanup to finish before using this session.');
  return record;
}

async function entryUiSession(
  action: 'console' | 'network',
  workspace: AutomationWorkspace,
  config: unknown,
  args: UiArgs,
  context: UiContext
): Promise<Record<string, unknown>> {
  return withUiSession(workspace, args, context, record => {
    const check = () => {
      throwIfAborted(context.signal, uiCancellationError);
      if (requireUiSession(workspace, args, context) !== record) {
        throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
      }
    };
    const take = action === 'network' ? uiNetwork : uiConsole;
    return take(workspace, config, args, context, Object.freeze({
      sessionId: record.sessionId, check,
      take(limit: number, clear: boolean) {
        check();
        return action === 'network'
          ? record.browser.takeNetwork(limit, clear)
          : record.browser.takeConsole(limit, clear);
      }
    }));
  });
}

const consoleUiSession = entryUiSession.bind(null, 'console');
const networkUiSession = entryUiSession.bind(null, 'network');

async function viewportUiSession(
  workspace: AutomationWorkspace,
  config: unknown,
  args: UiArgs,
  context: UiContext
): Promise<Record<string, unknown>> {
  return withUiSession(workspace, args, context, record => {
    // Keep the browser and session identifier on this side of the owner turn.
    // Reject a close, task teardown or changed attribution before resizing.
    const check = () => {
      throwIfAborted(context.signal, uiCancellationError);
      if (requireUiSession(workspace, args, context) !== record) {
        throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
      }
    };
    return uiViewport(workspace, config, args, context, Object.freeze({
      sessionId: record.sessionId, check,
      resize(size: { width: number; height: number }) {
        check();
        return record.browser.setViewport(size);
      }
    }));
  });
}

async function reloadUiSession(
  workspace: AutomationWorkspace,
  config: unknown,
  args: UiArgs,
  context: UiContext
): Promise<Record<string, unknown>> {
  return withUiSession(workspace, args, context, record => {
    const check = () => {
      throwIfAborted(context.signal, uiCancellationError);
      if (requireUiSession(workspace, args, context) !== record) {
        throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
      }
    };
    return uiReload(workspace, config, args, context, Object.freeze({
      sessionId: record.sessionId, check,
      reload(timeoutMs: number) {
        check();
        return record.browser.reload(timeoutMs);
      }
    }));
  });
}

async function screenshotUiSession(
  workspace: AutomationWorkspace,
  config: unknown,
  args: UiArgs,
  context: UiContext
): Promise<Record<string, unknown>> {
  return withUiSession(workspace, args, context, record => {
    const check = () => {
      throwIfAborted(context.signal, uiCancellationError);
      if (requireUiSession(workspace, args, context) !== record) {
        throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
      }
    };
    return uiScreenshot(workspace, config, args, context, Object.freeze({
      sessionId: record.sessionId, check,
      captureImage(fullPage: boolean) {
        check();
        return record.browser.screenshot(fullPage);
      }
    }));
  });
}

async function interactUiSession(
  workspace: AutomationWorkspace,
  config: unknown,
  args: UiArgs,
  context: UiContext
): Promise<Record<string, unknown>> {
  return withUiSession(workspace, args, context, record => {
    const check = () => {
      throwIfAborted(context.signal, uiCancellationError);
      if (requireUiSession(workspace, args, context) !== record) {
        throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
      }
    };
    let used = false;
    return uiInteract(workspace, config, args, context, Object.freeze({
      sessionId: record.sessionId, check,
      checkTarget(target: BrowserInteractionArgs['target']) {
        check();
        record.browser.checkTarget(target);
      },
      interact(input: BrowserInteractionArgs, timeoutMs: number) {
        check();
        if (used) throw taskError('NATIVE_UI_INTERACT_UNAVAILABLE', 'UI interact unavailable.');
        used = true;
        return record.browser.interact(input, timeoutMs);
      }
    }));
  });
}

async function navigateUiSession(
  workspace: AutomationWorkspace,
  config: unknown,
  args: UiArgs,
  context: UiContext
): Promise<Record<string, unknown>> {
  return withUiSession(workspace, args, context, record => {
    const check = () => {
      throwIfAborted(context.signal, uiCancellationError);
      if (requireUiSession(workspace, args, context) !== record) {
        throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
      }
    };
    return uiNavigate(workspace, config, args, context, Object.freeze({
      sessionId: record.sessionId, origin: record.origin, check,
      navigate(target: string, timeoutMs: number) {
        check();
        if (new URL(target).origin !== record.origin) {
          throw new Error('UI route escaped the configured local origin.');
        }
        return record.browser.navigate(target, timeoutMs);
      }
    }));
  });
}

async function snapshotUiSession(
  workspace: AutomationWorkspace,
  config: unknown,
  args: UiArgs,
  context: UiContext
): Promise<Record<string, unknown>> {
  return withUiSession(workspace, args, context, record => {
    const check = () => {
      throwIfAborted(context.signal, uiCancellationError);
      if (requireUiSession(workspace, args, context) !== record) {
        throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
      }
    };
    return uiSnapshot(workspace, config, args, context, Object.freeze({
      sessionId: record.sessionId, check,
      capture(timeoutMs: number, maxUnits: number) {
        check();
        return record.browser.captureSnapshot(timeoutMs, maxUnits);
      }
    }));
  });
}

async function stopUiSession(
  workspace: AutomationWorkspace,
  args: UiArgs = {},
  context: UiContext = {},
  config?: unknown
): Promise<Record<string, unknown>> {
  const record = requireUiSession(workspace, args, context, true);
  const slot = reservedStops.get(record) ?? { callers: 0, attempt: closingSessions.get(record.sessionId) };
  slot.callers++;
  reservedStops.set(record, slot);
  try {
    return await uiStop(workspace, config, args, context, Object.freeze({
      sessionId: record.sessionId,
      joining: () => Boolean(slot.attempt),
      close() {
        assertAutomationAttribution(record.attribution, workspace, args, context);
        if (slot.attempt) return slot.attempt;
        if (sessions.get(record.sessionId) !== record) {
          throw taskError('UI_SESSION_NOT_FOUND', 'UI test session is no longer available.');
        }
        return closeUiRecord(record);
      }
    }));
  } finally {
    if (--slot.callers === 0) reservedStops.delete(record);
  }
}

function stopUiSessionsForTask(taskId: string): Promise<{ stopped: number }> {
  const id = String(taskId || '').trim();
  if (!id) return Promise.resolve({ stopped: 0 });
  const existing = taskCleanups.get(id);
  if (existing) return existing;
  const cleanup = (async () => {
    const starts = [...pendingStarts].filter(pending => pending.taskId === id);
    for (const pending of starts) pending.cancelled = true;
    await Promise.all(starts.map(pending => pending.done));
    const records = [...sessions.values()].filter(record => record.attribution.taskId === id);
    await closeUiRecords(records);
    return { stopped: records.length };
  })().finally(() => { taskCleanups.delete(id); });
  taskCleanups.set(id, cleanup);
  return cleanup;
}

function stopAllUiSessions(): Promise<{ stopped: number }> {
  if (shutdownPromise) return shutdownPromise;
  shutdownPromise = (async () => {
    const starts = [...pendingStarts];
    for (const pending of starts) pending.cancelled = true;
    await Promise.all(starts.map(pending => pending.done));
    const records = [...sessions.values()];
    await closeUiRecords(records);
    return { stopped: records.length };
  })().finally(() => { shutdownPromise = null; });
  return shutdownPromise;
}

function closeUiRecord(record: UiSessionRecord): Promise<void> {
  const slot = reservedStops.get(record);
  const existing = closingSessions.get(record.sessionId) ?? slot?.attempt;
  if (existing) return existing;
  const closing = Promise.resolve().then(() => record.browser.close())
    .then(() => { sessions.delete(record.sessionId); })
    .finally(() => { closingSessions.delete(record.sessionId); });
  closingSessions.set(record.sessionId, closing);
  if (slot) slot.attempt = closing;
  return closing;
}

async function closeUiRecords(records: readonly UiSessionRecord[]): Promise<void> {
  const results = await Promise.allSettled(records.map(closeUiRecord));
  const failures = results.filter(result => result.status === 'rejected');
  if (failures.length) throw new AggregateError(failures.map(result => result.reason), 'UI browser cleanup failed.');
}

function uiCancellationError(signal: AbortSignal): Error {
  return taskError('UI_OPERATION_CANCELLED', errorMessage(signal.reason || 'UI operation cancelled.'));
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error || 'unknown error');
}

export {
  consoleUiSession,
  interactUiSession,
  navigateUiSession,
  networkUiSession,
  reloadUiSession,
  startUiSession,
  screenshotUiSession,
  snapshotUiSession,
  stopAllUiSessions,
  stopUiSession,
  stopUiSessionsForTask,
  viewportUiSession,
  withUiSession
};
export type { UiArgs, UiContext };

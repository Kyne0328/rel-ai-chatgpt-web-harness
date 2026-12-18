import * as crypto from 'node:crypto';
import { beginInstalledBrowserLaunch } from '../transportTiming.ts';
import { browserStatus } from './statusOwner.js';
import { browserHandoff } from './handoffOwner.js';
import { browserNavigate } from './navigateOwner.js';
import { browserResume } from './resumeOwner.js';
import { browserDownload } from './downloadOwner.js';
import { browserDownloadLease } from './browserDownloadLease.ts';
import { browserUpload } from './uploadOwner.js';
import { browserInteract } from './interactOwner.js';
import { browserTabs } from './tabsOwner.js';
import { browserOpenTab } from './openTabOwner.js';
import { browserStop } from './stopOwner.js';
import { browserCloseTab } from './closeTabOwner.js';
import { browserSnapshot } from './snapshotOwner.js';
import { normalizeBrowserUrl } from './navigationPolicy.ts';
import { browserStart } from './startOwner.js';
import { browserScreenshot } from './screenshotOwner.js';
import { throwIfAborted, withAbort, withAbortResource } from '../abortablePromise.ts';
import { readConfig } from '../config.js';
import { browserProfilePrincipalFingerprint } from '../mcp/principal.ts';
import { taskError } from '../toolActivity.js';
import {
  assertAutomationAttribution,
  createAutomationAttribution,
  registerTerminalTaskCleanup,
  type AutomationAttribution,
  type AutomationContext,
  type AutomationWorkspace
} from '../computer/automationAttribution.ts';
import { timeoutFor } from '../computer/webPolicy.ts';
import { clearBrowserProfileSession, launchBrowserDriver, type BrowserPageDriver, type BrowserPageResult, type LocalBrowserDriver, type StagedBrowserUpload } from './browserDriver.ts';
import { assertPersistentBrowserProfileSafe, clearPersistentBrowserProfile, preparePersistentBrowserProfile, recordPersistentBrowserSite, type BrowserProfileMode } from './browserProfile.ts';
import type { StructuredInteractionArgs } from './playwrightPrimitives.ts';
import { BROWSER_HANDOFF_TTL_MS, browserHandoffExpired } from './browserHandoffPolicy.ts';

type BrowserLocalIoWorkspace = Readonly<{
  alias: string;
  path: string;
  sourcePaths?: readonly string[];
}>;

const MAX_ACTIVE_BROWSER_SESSIONS = 8;
const MAX_ACTIVE_BROWSER_TABS_PER_SESSION = 8;
const BROWSER_SESSION_ID = /^browser_[A-Za-z0-9_-]{20,160}$/;
const BROWSER_TAB_ID = /^tab_[A-Za-z0-9_-]{20,160}$/;

type BrowserContext = AutomationContext & Readonly<Record<string, unknown> & { signal?: AbortSignal }>;
type BrowserArgs = Readonly<Record<string, unknown> & StructuredInteractionArgs & {
  work_id?: unknown;
  sessionId?: unknown;
  tabId?: unknown;
  url?: unknown;
  width?: unknown;
  height?: unknown;
  ignoreHTTPSErrors?: unknown;
  timeoutMs?: unknown;
  detail?: unknown;
  fullPage?: unknown;
  path?: unknown;
  profile?: unknown;
  reason?: unknown;
}>;

type BrowserOperationOptions = Readonly<{ signal?: AbortSignal }>;
type NewPagePort = Pick<BrowserPageDriver, 'describe' | 'navigate'>;
type BrowserStartOrder = Readonly<{
  profile: BrowserProfileMode;
  width: number;
  height: number;
  timeoutMs: number;
  ignoreHTTPSErrors: boolean;
}>;
type BrowserStartObservation = Readonly<{
  reused: boolean;
  details: Record<string, unknown>;
  verify(): void;
  rollback(): Promise<void>;
}>;

type BrowserTabRecord = {
  tabId: string;
  page: BrowserPageDriver;
  createdAt: string;
};

type BrowserSessionRecord = {
  sessionId: string;
  attribution: AutomationAttribution;
  driver: LocalBrowserDriver;
  released: boolean;
  closeFailed: boolean;
  tabs: Map<string, BrowserTabRecord>;
  activeTabId: string;
  createdAt: string;
  browserProduct: string;
  profileMode: BrowserProfileMode;
  profileDirectory: string;
  profileKey: string;
  handoff: Readonly<{ active: true; reason: string; startedAt: string; expiresAt: string }> | null;
  handoffGeneration: symbol;
};

type BrowserRuntimeDependencies = Readonly<{
  launch?: typeof launchBrowserDriver;
  getProfileConfig?: () => Record<string, unknown>;
}>;

interface BrowserRuntime {
  status(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, config?: unknown): Promise<Record<string, unknown>>;
  start(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, options?: BrowserOperationOptions, config?: unknown): Promise<Record<string, unknown>>;
  listTabs(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, config?: unknown): Promise<Record<string, unknown>>;
  openTab(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, options?: BrowserOperationOptions, config?: unknown): Promise<Record<string, unknown>>;
  closeTab(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, config?: unknown): Promise<Record<string, unknown>>;
  navigate(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, options?: BrowserOperationOptions, config?: unknown): Promise<Record<string, unknown>>;
  snapshot(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, options?: BrowserOperationOptions, config?: unknown): Promise<Record<string, unknown>>;
  interact(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, options?: BrowserOperationOptions, config?: unknown): Promise<Record<string, unknown>>;
  screenshot(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, options?: BrowserOperationOptions, config?: unknown): Promise<Record<string, unknown>>;
  upload(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, options?: BrowserOperationOptions, config?: unknown): Promise<Record<string, unknown>>;
  download(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, options?: BrowserOperationOptions, config?: unknown): Promise<Record<string, unknown>>;
  handoff(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, config?: unknown): Promise<Record<string, unknown>>;
  resume(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, config?: unknown): Promise<Record<string, unknown>>;
  clearProfile(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext): Promise<Record<string, unknown>>;
  stop(workspace: AutomationWorkspace, args?: BrowserArgs, context?: BrowserContext, config?: unknown): Promise<Record<string, unknown>>;
  stopSessionsForTask(taskId: string): Promise<{ stopped: number }>;
  shutdown(): Promise<{ stopped: number }>;
  activeSessionCount(): number;
}

function createBrowserRuntime(dependencies: BrowserRuntimeDependencies = {}): BrowserRuntime {
  const launch = dependencies.launch || launchBrowserDriver;
  const getProfileConfig = dependencies.getProfileConfig || (() => readConfig({ allowMissing: true }));
  const sessions = new Map<string, BrowserSessionRecord>();
  const activeProfiles = new Map<string, string>();
  const pendingStarts = new Set<{ attribution: AutomationAttribution; profileKey: string; cancelled: boolean; done: Promise<void> }>();
  const pendingProfiles = new Set<string>();
  const reservedStops = new Map<BrowserSessionRecord, { callers: number; attempt: Promise<void> | undefined }>();
  const closingSessions = new Map<string, Promise<void>>();
  const closingTabs = new Set<BrowserTabRecord>();
  const resumingSessions = new Map<string, symbol>();
  const taskCleanups = new Map<string, Promise<{ stopped: number }>>();
  let shutdownPromise: Promise<{ stopped: number }> | null = null;

  async function status(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    // The service owns live tabs and attribution. This observation has no
    // ability to start a session, change active tabs or acquire user control.
    const metadata = (record: BrowserSessionRecord) => ({
      id: record.sessionId, active: record.activeTabId, mode: record.profileMode, handoff: record.handoff
    });
    return browserStatus(workspace, config, args, context, {
      inventory: () => [...sessions.values()]
        .filter(record => attributionMatches(record.attribution, workspace, context))
        .map(record => ({
          ...metadata(record), tabs: record.tabs.size, product: record.browserProduct,
          task: Boolean(record.attribution.taskId), created: record.createdAt
        })),
      detail: async () => {
        const record = requireSession(workspace, args, context, true);
        const tabs = await tabSummaries(record);
        return { ...metadata(record), tabs };
      }
    });
  }

  async function start(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    options: BrowserOperationOptions = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    throwIfAborted(options.signal, browserCancellationError);
    if (shutdownPromise) throw taskError('BROWSER_RUNTIME_SHUTTING_DOWN', 'Wait for local browser shutdown to finish before starting another session.');
    const attribution = createAutomationAttribution(workspace, args, context);
    // Keep the actual destination in the browser host. An installed action
    // can order only a launch/reuse using this already validated target.
    const preparedTarget = args.url ? normalizeBrowserUrl(args.url) : '';
    const verify = () => {
      throwIfAborted(options.signal, browserCancellationError);
      if (shutdownPromise) throw taskError('BROWSER_RUNTIME_SHUTTING_DOWN', 'Wait for local browser shutdown to finish before starting another session.');
      if (attribution.taskId && taskCleanups.has(attribution.taskId)) {
        throw taskError('BROWSER_SESSION_CLOSING', 'Wait for this work session\'s browser cleanup to finish before starting another session.');
      }
      assertAutomationAttribution(attribution, workspace, args, context, { resource: 'browser' });
    };
    verify();
    return browserStart(workspace, config, args, context, {
      scheme: preparedTarget ? (preparedTarget.startsWith('https:') ? 'https' : 'http') : 'none',
      signal: options.signal,
      verify,
      acquire: (order: BrowserStartOrder, signal?: AbortSignal, drainLate = false) => {
        verify();
        return launchOwnedBrowser(workspace, args, context, attribution, order, preparedTarget, signal ? {signal} : {}, drainLate);
      }
    });
  }

  async function launchOwnedBrowser(
    workspace: AutomationWorkspace,
    args: BrowserArgs,
    context: BrowserContext,
    attribution: AutomationAttribution,
    order: BrowserStartOrder,
    target: string,
    options: BrowserOperationOptions,
    drainLate: boolean
  ): Promise<BrowserStartObservation> {
    throwIfAborted(options.signal, browserCancellationError);
    if (shutdownPromise) throw taskError('BROWSER_RUNTIME_SHUTTING_DOWN', 'Wait for local browser shutdown to finish before starting another session.');
    const requestedProfile = order.profile;
    const taskId = attribution.taskId;
    function observed(record: BrowserSessionRecord, reused: boolean, view: Record<string, unknown>): BrowserStartObservation {
      return {
        reused,
        details: {
          sessionId: record.sessionId,
          activeTabId: record.activeTabId,
          handoff: record.handoff,
          browserProduct: record.browserProduct,
          ...view
        },
        verify() {
          throwIfAborted(options.signal, browserCancellationError);
          const current = requireSession(workspace, { ...args, sessionId: record.sessionId }, context);
          if (current !== record) throw taskError('BROWSER_SESSION_NOT_FOUND', 'The local browser session closed during startup.');
        },
        async rollback() {
          // A lost newly acquired turn never closes or transfers a reused
          // user-owned profile. It drains only the newly launched session.
          if (!reused && sessions.get(record.sessionId) === record) await closeSession(record);
        }
      };
    }
    if (taskId && taskCleanups.has(taskId)) throw taskError('BROWSER_SESSION_CLOSING', 'Wait for this work session\'s browser cleanup to finish before starting another session.');
    const existing = taskId ? [...sessions.values()].find(record =>
      record.attribution.taskId === taskId && attributionMatches(record.attribution, workspace, context)
    ) : null;
    const pendingForTask = taskId ? [...pendingStarts].some(pending =>
      pending.attribution.taskId === taskId && attributionMatches(pending.attribution, workspace, context)
    ) : false;
    if (pendingForTask) throw taskError('BROWSER_SESSION_ALREADY_ACTIVE', 'Browser launch is already in progress for this task.');
    if (existing) {
      if (existing.closeFailed || closingSessions.has(existing.sessionId) || reservedStops.has(existing)) throw taskError('BROWSER_SESSION_CLOSING', 'This browser session has not completed cleanup.');
      if (existing.profileMode !== requestedProfile) throw taskError('BROWSER_SESSION_ALREADY_ACTIVE', 'Stop the existing browser session before changing its privacy mode.');
      return observed(existing, true, await reuseBrowser(existing, target, order.timeoutMs, options.signal));
    }

    const viewport = { width: order.width, height: order.height };
    const sessionId = `browser_${crypto.randomBytes(24).toString('base64url')}`;
    const createdAt = new Date().toISOString();
    const profileMode = requestedProfile;
    const profileDirectory = profileMode === 'persistent'
      ? preparePersistentBrowserProfile(getProfileConfig(), browserProfilePrincipalFingerprint(context.principal), attribution.principalFingerprint)
      : '';
    const profileKey = normalizeProfileKey(profileDirectory);
    if (profileKey && activeProfiles.has(profileKey)) {
      const active = sessions.get(activeProfiles.get(profileKey)!);
      if (!active) throw taskError('BROWSER_PROFILE_ALREADY_ACTIVE', 'The saved browser is unavailable while its profile remains reserved.');
      if (active.closeFailed || closingSessions.has(active.sessionId) || reservedStops.has(active))
        throw taskError('BROWSER_PROFILE_ALREADY_ACTIVE', 'The saved browser has unfinished cleanup.');
      if (active.attribution.workspaceId !== workspace.alias)
        throw taskError('BROWSER_SESSION_WORKSPACE_MISMATCH', 'The saved browser is currently assigned to another workspace.');
      if (!active.released && active.attribution.taskId !== taskId)
        throw taskError('BROWSER_SESSION_BUSY', 'The saved browser is currently in use by another work session.');
      if (active.handoff?.active)
        throw taskError('BROWSER_USER_CONTROL_ACTIVE', 'Finish the user browser handoff before reusing this session.');
      active.attribution = attribution;
      active.released = false;
      return observed(active, true, await reuseBrowser(active, target, order.timeoutMs, options.signal));
    }
    if (profileKey && pendingProfiles.has(profileKey))
      throw taskError('BROWSER_PROFILE_ALREADY_ACTIVE', 'Saved browser profile is currently starting or being cleared.');
    if (sessions.size + pendingStarts.size >= MAX_ACTIVE_BROWSER_SESSIONS)
      throw taskError('BROWSER_SESSION_LIMIT', `Rel.AI supports at most ${MAX_ACTIVE_BROWSER_SESSIONS} concurrent local browser sessions.`);

    let resolveStartDone: (() => void) | undefined;
    const startDone = new Promise<void>(resolve => { resolveStartDone = resolve; });
    const pendingStart = { attribution, profileKey, cancelled: false, done: startDone };
    pendingStarts.add(pendingStart);
    if (profileKey) pendingProfiles.add(profileKey);
    let record: BrowserSessionRecord | null = null;
    let launching: Promise<BrowserSessionRecord> | null = null;
    let launchSettled = false;
    let cleanupAttempted = false;
    const finishStart = () => {
      pendingStarts.delete(pendingStart);
      if (profileKey) pendingProfiles.delete(profileKey);
      resolveStartDone?.();
    };
    const assertStartActive = () => {
      throwIfAborted(options.signal, browserCancellationError);
      if (pendingStart.cancelled) throw taskError('BROWSER_OPERATION_CANCELLED', 'Local browser startup was cancelled during cleanup.');
    };
    try {
      const confirmLaunch = profileMode === 'ephemeral' ? beginInstalledBrowserLaunch(sessionId) : undefined;
      launching = launch({
        viewport,
        ignoreHTTPSErrors: order.ignoreHTTPSErrors,
        ...(options.signal ? { signal: options.signal } : {}),
        ...(profileDirectory ? { profileDirectory } : {})
      }).then(async driver => {
        // Every acquired driver has one owner, including a launch that completes
        // after caller cancellation. Failed cleanup stays visible and retryable.
        const acquired: BrowserSessionRecord = {
          sessionId, attribution, driver, released: false, closeFailed: false, tabs: new Map(), activeTabId: '',
          createdAt, browserProduct: driver.browserProduct, profileMode,
          profileDirectory, profileKey, handoff: null, handoffGeneration: Symbol()
        };
        record = acquired;
        sessions.set(sessionId, acquired);
        if (profileKey) activeProfiles.set(profileKey, sessionId);
        driver.onDisconnected(() => {
          if (!closingSessions.has(sessionId)) removeSession(acquired);
        });
        driver.onPageCreated?.((page, active) => {
          if ([...acquired.tabs.values()].some(tab => tab.page === page)) return;
          // Reserving a future Stop is not permission to close a page.
          if (sessions.get(sessionId) !== acquired || closingSessions.has(sessionId) || shutdownPromise
            || taskCleanups.has(acquired.attribution.taskId)
            || acquired.tabs.size >= MAX_ACTIVE_BROWSER_TABS_PER_SESSION) {
            void page.close().catch(() => {});
            return;
          }
          registerTab(acquired, page, active);
        });
        if (pendingStart.cancelled || options.signal?.aborted) {
          cleanupAttempted = true;
          await closeSession(acquired);
          assertStartActive();
        }
        return acquired;
      }).finally(() => { launchSettled = true; });
      record = await withAbort(launching, options.signal, browserCancellationError);
      assertStartActive();

      const tab = await createTab(record, options.signal);
      const initial = target
        ? await navigateTab(tab, target, order.timeoutMs, options.signal)
        : await withAbort(tab.page.describe(options.signal), options.signal, browserCancellationError);
      if (profileDirectory && initial.url && !record.driver.recordsPersistentSites) await recordPersistentBrowserSite(profileDirectory, initial.url);
      assertStartActive();
      confirmLaunch?.();
      return observed(record, false, { tabId: tab.tabId, createdAt, ...initial });
    } catch (error) {
      if (record && !cleanupAttempted) await closeSession(record).catch(() => {});
      throw error;
    } finally {
      // An aborted launch can still create a driver. Keep its profile reserved
      // until the late resource has actually been closed.
      if (launching && !launchSettled) {
        const drain = launching.catch(() => {}).finally(finishStart);
        if (drainLate) await drain;
      } else {
        finishStart();
      }
    }
  }

  async function reuseBrowser(record: BrowserSessionRecord, target: string, timeoutMs: number, signal?: AbortSignal): Promise<Record<string, unknown>> {
    const tab = record.tabs.get(record.activeTabId);
    const page = target && tab ? await navigateTab(tab, target, timeoutMs, signal) : {};
    if (target && !tab) {
      const created = await createTab(record, signal);
      Object.assign(page, await navigateTab(created, target, timeoutMs, signal));
    }
    if (target && record.profileDirectory && !record.driver.recordsPersistentSites)
      await recordPersistentBrowserSite(record.profileDirectory, target);
    return { tabs: await tabSummaries(record), ...page };
  }

  async function listTabs(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    return browserTabs(workspace, config, args, context, async () => {
      const record = requireSession(workspace, args, context);
      const selected = [...record.tabs.values()];
      const active = record.activeTabId;
      const mode = record.profileMode, handoff = record.handoff;
      const verify = () => {
        if (requireSession(workspace, args, context) !== record || record.activeTabId !== active
          || record.handoff !== handoff || record.tabs.size !== selected.length
          || selected.some(tab => record.tabs.get(tab.tabId) !== tab)) {
          throw taskError('BROWSER_TABS_CHANGED', 'The local browser tabs changed during observation.');
        }
      };
      const tabs = await describeTabs(selected, active);
      verify();
      return { id:record.sessionId, active, mode, handoff, tabs, verify };
    });
  }

  async function openTab(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    options: BrowserOperationOptions = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    const record = requireSession(workspace, args, context);
    assertAiControl(record, 'open a tab');
    const attribution = record.attribution;
    let tab: BrowserTabRecord | undefined, acquired = false;
    function check() {
      throwIfAborted(options.signal, browserCancellationError);
      if (requireSession(workspace, args, context) !== record || record.attribution !== attribution
        || (tab && record.tabs.get(tab.tabId) !== tab)) {
        throw taskError('BROWSER_SESSION_NOT_FOUND', 'The original local browser session or tab changed.');
      }
      assertAiControl(record, 'open a tab');
    }
    try {
      return await browserOpenTab(workspace, config, args, context, Object.freeze({
        check, session: record.sessionId, signal: options.signal,
        normalizedDestination: () => normalizeBrowserUrl(args.url),
        timeout: () => timeoutFor(args.timeoutMs),
        // Keep this generic page turn in the existing browser registry.
        // Its caller gets neither the browser handle nor any other tab.
        withNewPage: async (operation: (page: NewPagePort) => Promise<BrowserPageResult>, signal?: AbortSignal) => {
          if (acquired) throw taskError('BROWSER_TAB_UNAVAILABLE', 'This browser page turn was already used.');
          acquired = true;
          check();
          signal?.throwIfAborted();
          tab = await createTab(record, signal);
          const pageForTurn = tab;
          const live = () => { signal?.throwIfAborted(); check(); };
          live();
          const result = await operation(Object.freeze({
            navigate: (url: string, timeout: number) => {
              live();
              return navigateTab(pageForTurn, url, timeout, signal);
            },
            describe: () => {
              live();
              return withAbort(pageForTurn.page.describe(signal), signal, browserCancellationError);
            }
          }));
          live();
          if (record.profileDirectory && result.url && !record.driver.recordsPersistentSites) {
            await recordPersistentBrowserSite(record.profileDirectory, result.url);
          }
          live();
          return { tabId: pageForTurn.tabId, activeTabId: record.activeTabId,
            profile: record.profileMode, handoff: record.handoff, result };
        }
      }));
    } catch (error) {
      if (!tab) throw error;
      try {
        await tab.page.close();
      } catch {
        const retained = record.tabs.get(tab.tabId) === tab;
        const failure = error instanceof Error ? error : new Error(String(error));
        failure.message += '\n\nBrowser tab ' + tab.tabId + ' cleanup also failed. '
          + (retained ? 'The tab remains available for cleanup.' : 'Inspect the existing session before retrying.');
        throw failure;
      }
      record.tabs.delete(tab.tabId);
      if (record.activeTabId === tab.tabId) record.activeTabId = firstTabId(record);
      throw error;
    }
  }

  async function closeTab(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    throwIfAborted(context.signal, browserCancellationError);
    const record = requireSession(workspace, args, context);
    assertAiControl(record, 'close a tab');
    const tab = requireTab(record, args.tabId);
    if (closingTabs.has(tab)) throw taskError('BROWSER_TAB_CLOSING', 'Wait for the owned tab to close.');
    const attribution = record.attribution;
    const checkSession = () => {
      throwIfAborted(context.signal, browserCancellationError);
      if (requireSession(workspace, args, context) !== record || record.attribution !== attribution) {
        throw taskError('BROWSER_SESSION_NOT_FOUND', 'The owned browser session changed.');
      }
      assertAiControl(record, 'close a tab');
    };
    const check = () => {
      checkSession();
      if (requireTab(record, args.tabId) !== tab) {
        throw taskError('BROWSER_TAB_NOT_FOUND', 'The owned tab selection changed.');
      }
    };
    closingTabs.add(tab);
    try {
      return await browserCloseTab(workspace, config, args, context, Object.freeze({
        check,
        checkSession,
        async close() {
          check();
          await tab.page.close();
          forgetTab(record, tab);
        },
        facts() {
          checkSession();
          if (record.tabs.has(tab.tabId)) throw taskError('BROWSER_TAB_CLOSING', 'The owned tab has not closed.');
          return { sessionId: record.sessionId, tabId: tab.tabId, activeTabId: record.activeTabId,
            profile: record.profileMode, handoff: record.handoff };
        }
      }));
    } finally {
      closingTabs.delete(tab);
    }
  }

  async function navigate(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    options: BrowserOperationOptions = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    const record = requireSession(workspace, args, context);
    assertAiControl(record, 'navigate');
    const tab = requireTab(record, args.tabId);
    const url = normalizeBrowserUrl(args.url);
    // A fixed capability over one already attributed page and one normalized
    // URL. Neither the child nor its reply can select a destination or tab.
    const verify = (before: boolean) => {
      throwIfAborted(options.signal, browserCancellationError);
      const current = requireSession(workspace, args, context);
      assertAiControl(current, 'navigate');
      if (current !== record || record.tabs.get(tab.tabId) !== tab || (before && requireTab(record, args.tabId) !== tab)) {
        throw taskError('BROWSER_TAB_NOT_FOUND', 'The admitted local browser tab is no longer current.');
      }
    };
    async function publish(result: Record<string, unknown>, check?: () => void) {
      check?.();
      if (record.profileDirectory && result.url && !record.driver.recordsPersistentSites) await recordPersistentBrowserSite(record.profileDirectory, result.url);
      check?.();
      record.activeTabId = tab.tabId;
      return {sessionId:record.sessionId,activeTabId:record.activeTabId,profile:record.profileMode,
        handoff:record.handoff,tabId:tab.tabId,...result};
    }
    return browserNavigate(workspace,config,args,context,Object.freeze({
      signal:options.signal,
      scheme:url.startsWith('https:') ? 'https' : 'http',
      verify,
      perform:(timeoutMs: number, signal?: AbortSignal) => tab.page.navigate(url,timeoutMs,signal),
      cancelled:browserCancellationError,
      publish
    }));
  }

  async function snapshot(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    options: BrowserOperationOptions = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    return browserSnapshot(workspace, config, args, context, () => {
      throwIfAborted(options.signal, browserCancellationError);
      const record = requireSession(workspace, args, context);
      assertAiControl(record, 'snapshot');
      const tab = requireTab(record, args.tabId);
      const attribution = record.attribution;
      const check = () => {
        throwIfAborted(options.signal, browserCancellationError);
        if (requireSession(workspace, args, context) !== record || record.attribution !== attribution) {
          throw taskError('BROWSER_SESSION_NOT_FOUND', 'The owned browser session changed.');
        }
        assertAiControl(record, 'snapshot');
        if (record.tabs.get(tab.tabId) !== tab) {
          throw taskError('BROWSER_TAB_NOT_FOUND', 'The owned browser tab is no longer available.');
        }
      };
      return Object.freeze({
        check,
        async capture(timeoutMs: number, detail: 'semantic' | 'layout', maxUnits: number, ownerSignal?: AbortSignal) {
          const signal = ownerSignal && options.signal ? AbortSignal.any([ownerSignal, options.signal])
            : ownerSignal ?? options.signal;
          throwIfAborted(signal, browserCancellationError);
          check();
          if (requireTab(record, args.tabId) !== tab) {
            throw taskError('BROWSER_TAB_NOT_FOUND', 'The owned tab selection changed.');
          }
          // Keep stock active-tab behavior, but only an admitted observation
          // may begin a capture or change which tab is active.
          record.activeTabId = tab.tabId;
          const pending = tab.page.snapshot(timeoutMs, detail, signal, maxUnits);
          // The installed request retains the held native effect until Playwright
          // actually settles; stock keeps its original cancellation behavior.
          const observed = await (ownerSignal ? pending : withAbort(pending, signal, browserCancellationError));
          throwIfAborted(signal, browserCancellationError);
          check();
          return observed;
        },
        identity() {
          check();
          return {sessionId:record.sessionId,tabId:tab.tabId,activeTabId:record.activeTabId,
            profile:record.profileMode,handoff:record.handoff};
        }
      });
    });
  }

  async function interact(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    options: BrowserOperationOptions = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    throwIfAborted(options.signal, browserCancellationError);
    const record = requireSession(workspace, args, context);
    assertAiControl(record, 'interact');
    const tabInput = args.tabId;
    const tab = requireTab(record, tabInput);
    const {attribution, handoffGeneration} = record;
    let used = false;
    function check() {
      throwIfAborted(options.signal, browserCancellationError);
      if (requireSession(workspace, args, context) !== record || record.attribution !== attribution
        || record.tabs.get(tab.tabId) !== tab) {
        throw taskError('BROWSER_TAB_NOT_FOUND', 'The original local browser session or tab changed.');
      }
      assertAiControl(record, 'interact');
      if (record.handoffGeneration !== handoffGeneration) {
        throw taskError('BROWSER_INTERACT_SCOPE_CHANGED', 'Browser user control changed during this interaction.', {retryable:false});
      }
      // A current implicit target may have changed while Rust prepared this
      // turn. Never act on the old active tab or silently select another.
      if (!used && requireTab(record, tabInput) !== tab) {
        throw taskError('BROWSER_TAB_NOT_FOUND', 'The admitted local browser tab is no longer current.');
      }
    }
    return browserInteract(workspace, config, args, context, Object.freeze({
      check, signal: options.signal, session: record.sessionId, tabId: tab.tabId,
      timeout: () => timeoutFor(args.timeoutMs),
      waitForCaller: <T>(result: Promise<T>) => withAbort(result, options.signal, browserCancellationError),
      metadata: () => ({ sessionId:record.sessionId, tabId:tab.tabId, activeTabId:record.activeTabId,
        profile:record.profileMode, handoff:record.handoff }),
      perform: (order: StructuredInteractionArgs, timeout: number, signal?: AbortSignal) => {
        if (used) throw taskError('BROWSER_TAB_UNAVAILABLE', 'This browser page turn was already used.');
        check();
        signal?.throwIfAborted();
        used = true;
        record.activeTabId = tab.tabId;
        // Keep the existing generic driver and actual promise. The selected
        // owner drains it before returning after canceled/lost acknowledgment.
        return tab.page.interact(order, timeout, signal);
      }
    }));
  }

  async function screenshot(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    options: BrowserOperationOptions = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    throwIfAborted(options.signal, browserCancellationError);
    const record = requireSession(workspace, args, context);
    assertAiControl(record, 'screenshot');
    const tab = requireTab(record, args.tabId);
    const {attribution, handoffGeneration} = record;
    const verify = () => {
      throwIfAborted(options.signal, browserCancellationError);
      const current = requireSession(workspace, args, context);
      assertAiControl(current, 'screenshot');
      if (current !== record || current.attribution !== attribution || current.handoffGeneration !== handoffGeneration) {
        throw taskError('BROWSER_HANDOFF_SCOPE_CHANGED', 'Browser control changed before screenshot completion.', {retryable:false});
      }
      // A popup may have changed the implicit active slot while waiting
      // for admission. An explicit, still-owned tab remains selectable.
      if (requireTab(current, args.tabId) !== tab) {
        throw taskError('BROWSER_TAB_NOT_FOUND', 'The owned tab selection changed.');
      }
    };
    const result = await browserScreenshot(workspace, config, args, context, {
      verify,
      signal: options.signal,
      awaitCapture: (pending: ReturnType<BrowserPageDriver['screenshot']>) =>
        withAbort(pending, options.signal, browserCancellationError),
      capture: (fullPage: boolean, signal?: AbortSignal) => {
        verify();
        record.activeTabId = tab.tabId;
        return tab.page.screenshot(fullPage, signal);
      }
    });
    // Final owner cleanup may itself yield after validating the PNG.
    verify();
    return sessionResult(record, 'screenshot', { tabId: tab.tabId, ...result });
  }

  async function upload(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    options: BrowserOperationOptions = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    return browserUpload(workspace, config, args, context, () => {
      throwIfAborted(options.signal, browserCancellationError);
      const record = requireSession(workspace, args, context);
      assertAiControl(record, 'upload');
      const tabInput = args.tabId;
      const tab = requireTab(record,tabInput);
      const {attribution,handoffGeneration} = record;
      let assigned = false;
      const check = () => {
        throwIfAborted(options.signal, browserCancellationError);
        if (requireSession(workspace, args, context) !== record || record.attribution !== attribution) {
          throw taskError('BROWSER_SESSION_NOT_FOUND', 'The owned browser session changed.');
        }
        assertAiControl(record, 'upload');
        if (record.handoffGeneration !== handoffGeneration) {
          throw taskError('BROWSER_UPLOAD_SCOPE_CHANGED','Browser user control changed during this upload.');
        }
        if (record.tabs.get(tab.tabId) !== tab || (!assigned && requireTab(record,tabInput) !== tab)) {
          throw taskError('BROWSER_TAB_NOT_FOUND', 'The owned browser tab changed.');
        }
      };
      return Object.freeze({
        check,
        workspace: requireLocalIoWorkspace(workspace),
        timeoutMs: timeoutFor(args.timeoutMs),
        async assign(file: string, timeoutMs: number) {
          check();
          if (assigned) throw taskError('BROWSER_UPLOAD_OUTCOME_UNKNOWN','The upload cannot be replayed.');
          assigned = true;
          record.activeTabId = tab.tabId;
          const result = await withAbort(tab.page.upload(args,file,timeoutMs,options.signal),options.signal,browserCancellationError);
          check();
          return result;
        },
        async assignRetained(file: StagedBrowserUpload, timeoutMs: number, ownerSignal: AbortSignal, admit: () => void) {
          const signal = options.signal ? AbortSignal.any([ownerSignal,options.signal]) : ownerSignal;
          signal.throwIfAborted();
          check();
          if (assigned || !tab.page.uploadRetained) {
            throw taskError('NATIVE_BROWSER_UPLOAD_UNAVAILABLE','The current browser driver cannot hold an admitted upload.');
          }
          const result = await tab.page.uploadRetained(args,file,timeoutMs,signal,() => {
            signal.throwIfAborted();
            check();
            admit();
            assigned = true;
            record.activeTabId = tab.tabId;
          });
          signal.throwIfAborted();
          check();
          return result;
        },
        identity() {
          check();
          return {sessionId:record.sessionId,tabId:tab.tabId,activeTabId:record.activeTabId,
            profile:record.profileMode,handoff:record.handoff};
        }
      });
    });
  }

  async function download(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    options: BrowserOperationOptions = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    throwIfAborted(options.signal, browserCancellationError);
    const record = requireSession(workspace, args, context);
    assertAiControl(record, 'download');
    const tabInput = args.tabId;
    const tab = requireTab(record, tabInput);
    const {attribution, handoffGeneration} = record;
    const local = requireLocalIoWorkspace(workspace);
    let activated = false;
    const verify = () => {
      throwIfAborted(options.signal, browserCancellationError);
      const current = requireSession(workspace, args, context);
      if (current !== record || current.attribution !== attribution || current.tabs.get(tab.tabId) !== tab
          || requireLocalIoWorkspace(workspace).path !== local.path) {
        throw taskError('BROWSER_TAB_NOT_FOUND', 'The local browser tab changed during download.');
      }
      assertAiControl(current, 'download');
      if (current.handoffGeneration !== handoffGeneration) {
        throw taskError('BROWSER_DOWNLOAD_SCOPE_CHANGED', 'Browser user control changed during this download.', {retryable:false});
      }
      // Resolve an implicit selection again until the browser effect starts.
      // After activation, a popup does not retarget the already-held stream.
      if (!activated && requireTab(current, tabInput) !== tab) {
        throw taskError('BROWSER_TAB_NOT_FOUND', 'The admitted local browser tab is no longer current.');
      }
    };
    const lease = browserDownloadLease(local.path, tab.page, args, options.signal, verify, () => {
      verify();
      activated = true;
      record.activeTabId = tab.tabId;
    });
    try {
      const result = await browserDownload(workspace, config, args, context, lease);
      return sessionResult(record, 'download', { tabId: tab.tabId, ...result });
    } finally {
      lease.dispose();
    }
  }

  async function handoff(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    const record = requireSession(workspace, args, context);
    const reason = normalizeHandoffReason(args.reason);
    const tab = requireTab(record, args.tabId);
    const attribution = record.attribution;
    const generation = Symbol();
    let expected = record.handoff, expectedGeneration = record.handoffGeneration;
    let started = false;
    function check() {
      if (requireSession(workspace, args, context) !== record || record.attribution !== attribution
        || record.tabs.get(tab.tabId) !== tab || record.handoff !== expected
        || record.handoffGeneration !== expectedGeneration) {
        throw taskError('BROWSER_HANDOFF_SCOPE_CHANGED', 'The original browser handoff changed. Inspect the existing session before retrying.', {retryable:false});
      }
    }
    const observe = () => {
      check();
      return !expected ? 'none' : browserHandoffExpired(expected) ? 'expired' : 'active';
    };
    return browserHandoff(workspace, config, args, context, Object.freeze({
      session: record.sessionId, tabId: tab.tabId, reason, check, observe,
      switchControl: async (turn: 'create' | 'keep', signal?: AbortSignal) => {
        signal?.throwIfAborted();
        const current = observe();
        if (started || turn !== (current === 'active' ? 'keep' : 'create')) {
          throw taskError('BROWSER_HANDOFF_SCOPE_CHANGED', 'The original browser handoff changed before control was transferred.', {retryable:false});
        }
        started = true;
        // Close the AI gate before the existing local driver yields control
        // to the actual user. Never automatically clear it after owner loss.
        record.activeTabId = tab.tabId;
        record.handoffGeneration = expectedGeneration = generation;
        if (turn === 'create') {
          const now = Date.now();
          record.handoff = expected = Object.freeze({active:true,reason,
            startedAt: new Date(now).toISOString(), expiresAt: new Date(now + BROWSER_HANDOFF_TTL_MS).toISOString()});
        }
        await record.driver.setControl?.('user', reason);
        signal?.throwIfAborted();
        check();
        const page = await tab.page.describe(signal);
        signal?.throwIfAborted();
        check();
        return {sessionId:record.sessionId, tabId:tab.tabId, activeTabId:record.activeTabId,
          profile:record.profileMode, handoff:record.handoff, page};
      }
    }));
  }

  async function resume(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    // A completed Work can leave the user's handoff on a saved browser.
    // A release of that control must not reacquire Work or reassign it.
    const record = requireSession(workspace, args, context, true);
    const {attribution, released, handoff, handoffGeneration, sessionId, activeTabId} = record;
    const activeTab = record.tabs.get(activeTabId);
    const turn = Symbol();
    let started = false, applied = false, committed = false;
    const changed = () => taskError('BROWSER_RESUME_SCOPE_CHANGED', 'The original browser handoff changed. Inspect the session before resuming.', { retryable:false });
    function check() {
      // allowClosing permits an already released persistent session, not an
      // outstanding shutdown, revoked task lease, or failed/pending close.
      if (requireSession(workspace, args, context, true) !== record || record.attribution !== attribution
        || shutdownPromise || taskCleanups.has(attribution.taskId) || record.closeFailed || closingSessions.has(sessionId)
        || record.activeTabId !== activeTabId || record.tabs.get(activeTabId) !== activeTab
        || record.released !== released || record.handoffGeneration !== handoffGeneration
        || record.handoff !== (committed ? null : handoff)) throw changed();
    }
    const observe = () => {
      check();
      return Object.freeze({released, handoff: handoff?.active === true,
        expired: !released && handoff?.active === true && browserHandoffExpired(handoff)});
    };
    try {
      return await browserResume(workspace, config, args, context, Object.freeze({
        session: sessionId, observe, check,
        switchControl: async () => {
          check();
          if (started || resumingSessions.has(sessionId)) throw changed();
          started = true;
          resumingSessions.set(sessionId, turn);
          await record.driver.setControl?.('ai');
          check();
          applied = true;
        },
        confirm: () => {
          check();
          if (!applied || committed || resumingSessions.get(sessionId) !== turn) throw changed();
          // Only publish the local input gate transition once the selected
          // owner has the exact acknowledgment. Never change release/Work.
          record.handoff = null;
          committed = true;
          return {sessionId, activeTabId:record.activeTabId, profile:record.profileMode, handoff:record.handoff};
        }
      }));
    } finally {
      if (resumingSessions.get(sessionId) === turn) resumingSessions.delete(sessionId);
    }
  }

  async function clearProfile(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {}
  ): Promise<Record<string, unknown>> {
    const attribution = createAutomationAttribution(workspace, args, context);
    const config = getProfileConfig();
    const directory = assertPersistentBrowserProfileSafe(config, browserProfilePrincipalFingerprint(context.principal));
    const profileKey = normalizeProfileKey(directory);
    if (activeProfiles.has(profileKey) || pendingProfiles.has(profileKey)) {
      throw taskError('BROWSER_PROFILE_ALREADY_ACTIVE', 'Stop the persistent browser session before clearing its saved site data.');
    }
    pendingProfiles.add(profileKey);
    try {
      await clearBrowserProfileSession(directory);
      const result = await clearPersistentBrowserProfile(config, browserProfilePrincipalFingerprint(context.principal));
      return { ok: true, workspace: workspace.alias, action: 'clear_profile', profile: 'persistent', cleared: result.cleared };
    } finally {
      pendingProfiles.delete(profileKey);
    }
  }

  async function stop(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    config?: unknown
  ): Promise<Record<string, unknown>> {
    const record = requireSession(workspace, args, context, true);
    const attribution = record.attribution;
    const slot = reservedStops.get(record) ?? { callers: 0, attempt: closingSessions.get(record.sessionId) };
    slot.callers++;
    reservedStops.set(record, slot);
    const check = () => {
      assertAutomationAttribution(record.attribution, workspace, args, context, { resource: 'browser' });
      if (record.attribution !== attribution || (!slot.attempt && sessions.get(record.sessionId) !== record)) {
        throw taskError('BROWSER_SESSION_NOT_FOUND', 'Local browser session is no longer available.');
      }
    };
    try {
      return await browserStop(workspace, config, args, context, Object.freeze({
        sessionId: record.sessionId,
        check,
        joining() { check(); return Boolean(slot.attempt); },
        close() { check(); return closeSession(record); }
      }));
    } finally {
      if (--slot.callers === 0) reservedStops.delete(record);
    }
  }

  function stopSessionsForTask(taskId: string): Promise<{ stopped: number }> {
    const id = String(taskId || '').trim();
    if (!id) return Promise.resolve({ stopped: 0 });
    const existing = taskCleanups.get(id);
    if (existing) return existing;
    const cleanup = (async () => {
      const starts = [...pendingStarts].filter(pending => pending.attribution.taskId === id);
      for (const pending of starts) pending.cancelled = true;
      await Promise.all(starts.map(pending => pending.done));
      const records = [...sessions.values()].filter(record => record.attribution.taskId === id);
      // A completed task releases its lease, not the signed-in browser profile.
      const ephemeral = records.filter(record => record.profileMode === 'ephemeral');
      await trackClose(ephemeral);
      for (const record of records) {
        if (record.profileMode === 'persistent' && sessions.get(record.sessionId) === record) {
          record.attribution = { ...record.attribution, taskId: '' };
          record.released = true;
        }
      }
      return { stopped: ephemeral.length };
    })().finally(() => { taskCleanups.delete(id); });
    taskCleanups.set(id, cleanup);
    return cleanup;
  }

  function shutdown(): Promise<{ stopped: number }> {
    if (shutdownPromise) return shutdownPromise;
    shutdownPromise = (async () => {
      const starts = [...pendingStarts];
      for (const pending of starts) pending.cancelled = true;
      await Promise.all(starts.map(pending => pending.done));
      const records = [...sessions.values()];
      await trackClose(records);
      return { stopped: records.length };
    })().finally(() => { shutdownPromise = null; });
    return shutdownPromise;
  }

  async function createTab(record: BrowserSessionRecord, signal?: AbortSignal): Promise<BrowserTabRecord> {
    throwIfAborted(signal, browserCancellationError);
    if (record.tabs.size >= MAX_ACTIVE_BROWSER_TABS_PER_SESSION) {
      throw taskError('BROWSER_TAB_LIMIT', `Rel.AI supports at most ${MAX_ACTIVE_BROWSER_TABS_PER_SESSION} tabs in one local browser session.`);
    }
    const page = await withAbortResource(record.driver.createPage(signal), signal, page => page.close(), browserCancellationError);
    if (sessions.get(record.sessionId) !== record || closingSessions.has(record.sessionId) || shutdownPromise
      || taskCleanups.has(record.attribution.taskId)) {
      await page.close();
      throw taskError('BROWSER_SESSION_CLOSING', 'The local browser session closed while opening a tab.');
    }
    if (![...record.tabs.values()].some(tab => tab.page === page) && record.tabs.size >= MAX_ACTIVE_BROWSER_TABS_PER_SESSION) {
      await page.close();
      throw taskError('BROWSER_TAB_LIMIT', `Rel.AI supports at most ${MAX_ACTIVE_BROWSER_TABS_PER_SESSION} tabs in one local browser session.`);
    }
    return registerTab(record, page, true);
  }

  function registerTab(record: BrowserSessionRecord, page: BrowserPageDriver, active: boolean): BrowserTabRecord {
    const existing = [...record.tabs.values()].find(tab => tab.page === page);
    if (existing) {
      if (active) record.activeTabId = existing.tabId;
      return existing;
    }
    const tab: BrowserTabRecord = {
      tabId: `tab_${crypto.randomBytes(24).toString('base64url')}`,
      page,
      createdAt: new Date().toISOString()
    };
    record.tabs.set(tab.tabId, tab);
    if (active || !record.activeTabId) record.activeTabId = tab.tabId;
    const remove = () => forgetTab(record, tab);
    page.onClosed(remove);
    page.onCrashed(remove);
    return tab;
  }

  function requireSession(
    workspace: AutomationWorkspace,
    args: BrowserArgs = {},
    context: BrowserContext = {},
    allowClosing = false
  ): BrowserSessionRecord {
    const sessionId = assertBrowserSessionId(args.sessionId);
    const record = sessions.get(sessionId);
    // Task/global cleanup revokes public use before awaiting resource teardown.
    if (!record || (!allowClosing && (shutdownPromise || taskCleanups.has(record.attribution.taskId)))) {
      throw taskError('BROWSER_SESSION_NOT_FOUND', `Unknown or closed local browser session: ${sessionId}.`);
    }
    assertAutomationAttribution(record.attribution, workspace, args, context, { resource: 'browser' });
    if (!allowClosing && record.released) throw taskError('BROWSER_SESSION_REQUIRES_START', 'Start the saved browser to acquire control for this work session.');
    if (!allowClosing && record.closeFailed) throw taskError('BROWSER_SESSION_CLOSING', 'This browser has unfinished cleanup.');
    if (!allowClosing && (closingSessions.has(sessionId) || reservedStops.has(record))) throw taskError('BROWSER_SESSION_CLOSING', 'Wait for local browser cleanup to finish before using this session.');
    return record;
  }

  function requireTab(record: BrowserSessionRecord, value: unknown): BrowserTabRecord {
    const tabId = value == null || String(value).trim() === '' ? record.activeTabId : assertBrowserTabId(value);
    if (!tabId) throw taskError('BROWSER_TAB_NOT_FOUND', 'The local browser session has no active tab.');
    const tab = record.tabs.get(tabId);
    if (!tab) throw taskError('BROWSER_TAB_NOT_FOUND', `Unknown or closed local browser tab: ${tabId}.`);
    return tab;
  }

  async function tabSummaries(record: BrowserSessionRecord): Promise<Record<string, unknown>[]> {
    return describeTabs([...record.tabs.values()], record.activeTabId);
  }

  async function describeTabs(tabs: BrowserTabRecord[], active: string): Promise<Record<string, unknown>[]> {
    return Promise.all(tabs.map(async tab => ({
      tabId: tab.tabId,
      active: tab.tabId === active,
      createdAt: tab.createdAt,
      ...(await tab.page.describe())
    })));
  }

  function removeSession(record: BrowserSessionRecord): void {
    sessions.delete(record.sessionId);
    if (record.profileKey && activeProfiles.get(record.profileKey) === record.sessionId) {
      activeProfiles.delete(record.profileKey);
    }
  }

  function closeSession(record: BrowserSessionRecord): Promise<void> {
    const slot = reservedStops.get(record);
    const existing = closingSessions.get(record.sessionId) ?? slot?.attempt;
    if (existing) return existing;
    // Retain session and profile ownership until close succeeds. A failed close
    // remains retryable and must not permit another driver to use its profile.
    const closing = Promise.resolve().then(() => record.driver.close())
      .then(() => removeSession(record))
      .catch(error => { record.closeFailed = true; throw error; })
      .finally(() => { closingSessions.delete(record.sessionId); });
    closingSessions.set(record.sessionId, closing);
    if (slot) slot.attempt = closing;
    return closing;
  }

  async function trackClose(records: readonly BrowserSessionRecord[]): Promise<void> {
    const results = await Promise.allSettled(records.map(closeSession));
    const failures = results.filter(result => result.status === 'rejected');
    if (failures.length) throw new AggregateError(failures.map(result => result.reason), 'Local browser cleanup failed.');
  }

  return Object.freeze({
    status,
    start,
    listTabs,
    openTab,
    closeTab,
    navigate,
    snapshot,
    interact,
    screenshot,
    upload,
    download,
    handoff,
    resume,
    clearProfile,
    stop,
    stopSessionsForTask,
    shutdown,
    activeSessionCount: () => sessions.size
  });
}

async function navigateTab(tab: BrowserTabRecord, url: string, timeoutMs: number, signal?: AbortSignal): Promise<BrowserPageResult> {
  return withAbort(tab.page.navigate(url, timeoutMs, signal), signal, browserCancellationError);
}

function sessionResult(record: BrowserSessionRecord, action: string, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    ok: true,
    workspace: record.attribution.workspaceId,
    action,
    sessionId: record.sessionId,
    activeTabId: record.activeTabId,
    profile: record.profileMode,
    handoff: record.handoff,
    ...extra
  };
}

function assertAiControl(record: BrowserSessionRecord, action: string): void {
  if (!record.handoff?.active) return;
  throw taskError('BROWSER_USER_CONTROL_ACTIVE', `The user currently controls this browser session. Resume AI control before trying to ${action}.`);
}

function normalizeHandoffReason(value: unknown): string {
  const reason = String(value || 'sign_in').trim().toLowerCase();
  if (!['sign_in', 'mfa', 'captcha', 'user_input'].includes(reason)) {
    throw new Error('Browser handoff reason must be sign_in, mfa, captcha, or user_input.');
  }
  return reason;
}

function assertBrowserSessionId(value: unknown): string {
  const sessionId = String(value || '').trim();
  if (!BROWSER_SESSION_ID.test(sessionId)) throw new Error('Invalid browser sessionId.');
  return sessionId;
}

function assertBrowserTabId(value: unknown): string {
  const tabId = String(value || '').trim();
  if (!BROWSER_TAB_ID.test(tabId)) throw new Error('Invalid browser tabId.');
  return tabId;
}

// The same registry operation handles page events and completed driver closes.
function forgetTab(record: BrowserSessionRecord, tab: BrowserTabRecord): void {
  if (record.tabs.get(tab.tabId) !== tab) return;
  record.tabs.delete(tab.tabId);
  if (record.activeTabId === tab.tabId) record.activeTabId = firstTabId(record);
}

function firstTabId(record: BrowserSessionRecord): string {
  return record.tabs.keys().next().value || '';
}

function normalizeProfileKey(value: string): string {
  const path = String(value || '').trim();
  return process.platform === 'win32' ? path.toLowerCase() : path;
}

function requireLocalIoWorkspace(workspace: AutomationWorkspace): BrowserLocalIoWorkspace {
  const candidate = workspace as AutomationWorkspace & { path?: unknown; sourcePaths?: unknown };
  const path = String(candidate.path || '').trim();
  if (!path) throw new Error('Browser file transfer requires a resolved local workspace path.');
  return {
    alias: workspace.alias,
    path,
    ...(Array.isArray(candidate.sourcePaths) ? { sourcePaths: candidate.sourcePaths.map(String) } : {})
  };
}

function attributionMatches(attribution: AutomationAttribution, workspace: AutomationWorkspace, context: BrowserContext): boolean {
  try {
    assertAutomationAttribution(attribution, workspace, {}, context, { resource: 'browser', ignoreTask: true });
    return true;
  } catch {
    return false;
  }
}

function browserCancellationError(signal: AbortSignal): Error {
  return taskError('BROWSER_OPERATION_CANCELLED', errorMessage(signal.reason || 'Browser operation cancelled.'));
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error || 'unknown error');
}

const browserRuntime = createBrowserRuntime();
registerTerminalTaskCleanup(taskId => browserRuntime.stopSessionsForTask(taskId));

async function stopAllBrowserSessions(): Promise<{ stopped: number }> {
  return browserRuntime.shutdown();
}

export { browserRuntime, createBrowserRuntime, normalizeBrowserUrl, stopAllBrowserSessions };

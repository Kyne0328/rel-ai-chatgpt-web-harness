import type { Readable } from 'node:stream';
import { chromium, type Browser, type BrowserContext, type Download, type Page } from 'playwright-core';
import { taskError } from '../toolActivity.js';
import { httpCliPlaywrightShutdownOptions } from '../http/close-server.js';
import { MAX_SNAPSHOT_CHARS, sanitizeUiUrl } from '../computer/webPolicy.ts';
import { layoutSnapshotExpression, normalizeBrowserSnapshotDetail } from './layoutSnapshot.js';
import {
  performStructuredInteraction,
  resolveChromiumRuntime,
  safeTitle,
  screenshotPage,
  targetLocator,
  type StructuredInteractionArgs
} from './playwrightPrimitives.ts';

type Viewport = Readonly<{ width: number; height: number }>;

type BrowserPageResult = Record<string, unknown> & Readonly<{ url: string }>;
type BrowserSnapshotDetail = 'semantic' | 'layout';

type LaunchBrowserDriverOptions = Readonly<{
  viewport: Viewport;
  ignoreHTTPSErrors?: boolean;
  profileDirectory?: string;
  signal?: AbortSignal;
}>;

interface BrowserDownloadHandle {
  readonly suggestedFilename: string;
  createReadStream(): Promise<Readable>;
  cancel(): Promise<void>;
  delete(): Promise<void>;
}

type StagedBrowserUpload = Readonly<{
  file: string;
  verify(): void;
  verifySource(): void;
  dispose(): void;
}>;

interface BrowserPageDriver {
  describe(signal?: AbortSignal): Promise<BrowserPageResult>;
  navigate(url: string, timeoutMs: number, signal?: AbortSignal): Promise<BrowserPageResult>;
  snapshot(timeoutMs: number, detail?: BrowserSnapshotDetail, signal?: AbortSignal, maxUnits?: number): Promise<BrowserPageResult>;
  interact(args: StructuredInteractionArgs, timeoutMs: number, signal?: AbortSignal): Promise<BrowserPageResult>;
  screenshot(fullPage: boolean, signal?: AbortSignal): Promise<BrowserPageResult>;
  upload(args: StructuredInteractionArgs, filePath: string, timeoutMs: number, signal?: AbortSignal): Promise<BrowserPageResult>;
  uploadRetained?(args: StructuredInteractionArgs, staged: StagedBrowserUpload, timeoutMs: number,
    signal: AbortSignal, admit: () => void): Promise<BrowserPageResult>;
  beginDownload(args: StructuredInteractionArgs, timeoutMs: number, signal?: AbortSignal): Promise<BrowserDownloadHandle>;
  close(): Promise<void>;
  onClosed(listener: () => void): void;
  onCrashed(listener: () => void): void;
}

interface LocalBrowserDriver {
  readonly recordsPersistentSites?: boolean;
  readonly browserProduct: string;
  createPage(signal?: AbortSignal): Promise<BrowserPageDriver>;
  close(): Promise<void>;
  onDisconnected(listener: () => void): void;
  onPageCreated?(listener: (page: BrowserPageDriver, active: boolean) => void): void;
  setControl?(owner: 'ai' | 'user', reason?: string): Promise<void>;
}

async function launchLocalBrowserDriver(options: LaunchBrowserDriverOptions): Promise<LocalBrowserDriver> {
  const runtime = resolveChromiumRuntime({
    overrideEnvironmentVariables: ['REL_AI_BROWSER_CHROMIUM_PATH', 'REL_AI_UI_CHROMIUM_PATH'],
    invalidOverrideMessage: 'Configured Chromium path does not point to an available file.',
    unavailableCode: 'BROWSER_RUNTIME_UNAVAILABLE',
    unavailableMessage: 'No supported local Chromium runtime was found. Install Chrome, Edge, or Chromium, or configure a Chromium path.'
  });
  const persistent = Boolean(options.profileDirectory);
  let browser: Browser | undefined;
  let context: BrowserContext | undefined;
  try {
    if (persistent) {
      context = await chromium.launchPersistentContext(String(options.profileDirectory), {
        headless: false,
        executablePath: runtime.executablePath,
        viewport: options.viewport,
        ignoreHTTPSErrors: options.ignoreHTTPSErrors === true,
        ...httpCliPlaywrightShutdownOptions()
      });
      browser = context.browser() || undefined;
    } else {
      browser = await chromium.launch({ headless: false, executablePath: runtime.executablePath,
        ...httpCliPlaywrightShutdownOptions() });
      context = await browser.newContext({
        viewport: options.viewport,
        ignoreHTTPSErrors: options.ignoreHTTPSErrors === true
      });
    }
    return createPlaywrightBrowserDriver(context, browser, { persistent, browserProduct: runtime.product });
  } catch (error) {
    await context?.close().catch(() => {});
    if (!persistent) await browser?.close().catch(() => {});
    if (persistent) {
      const wrapped = taskError(
        'BROWSER_PROFILE_UNAVAILABLE',
        'The persistent Rel.AI browser profile could not be opened. Close other sessions using it or clear the invalid browser profile before retrying.'
      ) as Error & { cause?: unknown };
      wrapped.cause = error;
      throw wrapped;
    }
    throw error;
  }
}

function createPlaywrightBrowserDriver(
  context: BrowserContext,
  browser: Browser | undefined,
  options: Readonly<{ persistent: boolean; browserProduct: string }>
): LocalBrowserDriver {
  const pages = new WeakMap<Page, BrowserPageDriver>();
  const observedPages = new WeakSet<Page>();
  const pendingPages = new Map<Page, BrowserPageDriver>();
  let pageCreated: ((page: BrowserPageDriver, active: boolean) => void) | undefined;
  let disconnected: (() => void) | undefined;
  let disposed = false;
  // Chromium can reopen an assigned File after navigation or page close.
  // The actual local driver/context release, not Work end, ends custody.
  const uploads = new Set<StagedBrowserUpload>();
  const retainUpload = (file: StagedBrowserUpload) => {
    if (disposed || uploads.has(file)) throw taskError('BROWSER_UPLOAD_SCOPE_CHANGED', 'The browser upload context is no longer held.');
    uploads.add(file);
    return () => { uploads.delete(file); };
  };
  const pageDriver = (page: Page): BrowserPageDriver => {
    let driver = pages.get(page);
    if (!driver) {
      driver = wrapPage(page,retainUpload);
      pages.set(page, driver);
    }
    return driver;
  };
  const onPage = (page: Page): void => {
    if (disposed || page.isClosed() || observedPages.has(page)) return;
    observedPages.add(page);
    const driver = pageDriver(page);
    if (pageCreated) pageCreated(driver, true);
    else pendingPages.set(page, driver);
  };
  const releaseListeners = (): void => {
    if (disposed) return;
    disposed = true;
    context.off('page', onPage);
    context.off('close', onDisconnected);
    browser?.off('disconnected', onDisconnected);
    pendingPages.clear();
    for (const file of uploads) {
      try { file.dispose(); } catch { /* an unverified name is never removed */ }
    }
    uploads.clear();
    pageCreated = undefined;
    disconnected = undefined;
  };
  const onDisconnected = (): void => {
    const listener = disconnected;
    releaseListeners();
    listener?.();
  };
  context.on('page', onPage);
  context.once('close', onDisconnected);
  browser?.once('disconnected', onDisconnected);
  return Object.freeze({
    browserProduct: options.browserProduct,
    // Context page events can precede newPage's result. Both paths must share
    // the exact same wrapper so runtime registration can deduplicate them.
    createPage: async () => pageDriver(await context.newPage()),
    onPageCreated: (listener: (page: BrowserPageDriver, active: boolean) => void) => {
      if (disposed) return;
      pageCreated = listener;
      for (const [page, driver] of pendingPages) {
        if (!page.isClosed()) listener(driver, true);
      }
      pendingPages.clear();
    },
    close: async () => {
      const failures: unknown[] = [];
      await context.close().catch(error => failures.push(error));
      if (!options.persistent) await browser?.close().catch(error => failures.push(error));
      if (failures.length) throw new Error(failures.map(errorMessage).join('; '));
      releaseListeners();
    },
    onDisconnected: (listener: () => void) => { if (!disposed) disconnected = listener; },
    setControl: async () => {}
  });
}

function wrapPage(page: Page, retainUpload: (file: StagedBrowserUpload) => (() => void)): BrowserPageDriver {
  return Object.freeze({
    describe: async (_signal?: AbortSignal) => {
      assertSupportedPageUrl(page, true);
      return pageResult(page, { title: await safeTitle(page) });
    },
    navigate: async (url: string, timeoutMs: number, _signal?: AbortSignal) => {
      const response = await page.goto(url, { waitUntil: 'domcontentloaded', timeout: timeoutMs });
      assertSupportedPageUrl(page);
      return pageResult(page, { statusCode: response?.status() ?? null, title: await safeTitle(page) });
    },
    snapshot: async (timeoutMs: number, detail: BrowserSnapshotDetail = 'semantic', signal?: AbortSignal,
      maxUnits: number = MAX_SNAPSHOT_CHARS + 1) => {
      signal?.throwIfAborted();
      assertSupportedPageUrl(page);
      if (!Number.isSafeInteger(maxUnits) || maxUnits < 1 || maxUnits > MAX_SNAPSHOT_CHARS + 1) {
        throw new Error('Browser snapshot observation bound is invalid.');
      }
      const normalizedDetail = normalizeBrowserSnapshotDetail(detail) as BrowserSnapshotDetail;
      const raw = normalizedDetail === 'layout'
        ? String(await page.evaluate(layoutSnapshotExpression()))
        : await semanticSnapshotWithFrames(page, timeoutMs, signal);
      signal?.throwIfAborted();
      return pageResult(page, { title: await safeTitle(page), detail: normalizedDetail, snapshotPrefix:raw.slice(0,maxUnits) });
    },
    interact: async (args: StructuredInteractionArgs, timeoutMs: number, _signal?: AbortSignal) => {
      assertSupportedPageUrl(page);
      const interaction = await performStructuredInteraction(page, args, timeoutMs, 'browser');
      assertSupportedPageUrl(page);
      return pageResult(page, { ...interaction, title: await safeTitle(page) });
    },
    screenshot: async (fullPage: boolean, _signal?: AbortSignal) => {
      assertSupportedPageUrl(page);
      return pageResult(page, {
        title: await safeTitle(page),
        ...(await screenshotPage(page, fullPage, 'Browser screenshot'))
      });
    },
    upload: async (args: StructuredInteractionArgs, filePath: string, timeoutMs: number, _signal?: AbortSignal) => {
      assertSupportedPageUrl(page);
      await targetLocator(page, args.target).setInputFiles(filePath, { timeout: timeoutMs });
      assertSupportedPageUrl(page);
      return pageResult(page, { interaction: 'upload', title: await safeTitle(page) });
    },
    uploadRetained: async (args: StructuredInteractionArgs, file: StagedBrowserUpload, timeoutMs: number,
      signal: AbortSignal, admit: () => void) => {
      signal.throwIfAborted();
      assertSupportedPageUrl(page);
      file.verify();
      file.verifySource();
      const locator = targetLocator(page,args.target);
      const revoke = retainUpload(file);
      try { admit(); } catch (error) { revoke(); throw error; }
      // Drain the actual assignment; a cancellation or lost ACK cannot
      // remove the context's retained File or reissue the operation.
      await locator.setInputFiles(file.file,{timeout:timeoutMs});
      signal.throwIfAborted();
      assertSupportedPageUrl(page);
      file.verify();
      return pageResult(page,{interaction:'upload',title:await safeTitle(page)});
    },
    beginDownload: async (args: StructuredInteractionArgs, timeoutMs: number, _signal?: AbortSignal) => {
      assertSupportedPageUrl(page);
      const [download] = await Promise.all([
        page.waitForEvent('download', { timeout: timeoutMs }),
        performStructuredInteraction(page, args, timeoutMs, 'browser download')
      ]);
      assertSupportedPageUrl(page);
      return wrapDownload(download);
    },
    close: () => page.close(),
    onClosed: (listener: () => void) => page.once('close', listener),
    onCrashed: (listener: () => void) => page.once('crash', listener)
  });
}

function wrapDownload(download: Download): BrowserDownloadHandle {
  return Object.freeze({
    suggestedFilename: download.suggestedFilename(),
    createReadStream: async () => {
      const stream = await download.createReadStream();
      if (!stream) throw new Error('Browser download content is unavailable.');
      return stream;
    },
    cancel: () => download.cancel(),
    delete: () => download.delete()
  });
}

async function semanticSnapshotWithFrames(page: Page, timeoutMs: number, signal?: AbortSignal): Promise<string> {
  const sections: string[] = [await page.locator('body').ariaSnapshot({ timeout: timeoutMs })];
  const frames = page.frames().filter(frame => frame !== page.mainFrame());
  for (let index = 0; index < frames.length; index += 1) {
    signal?.throwIfAborted();
    const frame = frames[index];
    if (!frame) continue;
    try {
      const snapshot = await frame.locator('body').ariaSnapshot({ timeout: timeoutMs });
      sections.push(`[Frame ${index}: ${frame.name() || 'unnamed'} ${sanitizeUiUrl(frame.url())}]\n${snapshot}`);
    } catch {}
  }
  return sections.join('\n\n');
}

function pageResult(page: Page, extra: Record<string, unknown> = {}): BrowserPageResult {
  const frames = page.frames().filter(frame => frame !== page.mainFrame()).map((frame, index) => ({
    index,
    name: frame.name(),
    url: sanitizeUiUrl(frame.url())
  }));
  return { url: sanitizeUiUrl(page.url()), ...(frames.length ? { frames } : {}), ...extra };
}

function assertSupportedPageUrl(page: Page, allowBlank = false): void {
  const value = page.url();
  if (allowBlank && value === 'about:blank') return;
  try {
    const url = new URL(value);
    if (['http:', 'https:'].includes(url.protocol)) return;
  } catch {}
  throw taskError('BROWSER_NAVIGATION_BLOCKED', 'The page navigated outside the supported http/https browser boundary.');
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error || 'unknown error');
}

export { createPlaywrightBrowserDriver, launchLocalBrowserDriver };
export type {
  BrowserDownloadHandle,
  BrowserPageDriver,
  BrowserPageResult,
  LaunchBrowserDriverOptions,
  LocalBrowserDriver,
  StagedBrowserUpload
};



import { createDashboardWindowSession } from "./dashboard-window-session.js";
import { fileURLToPath, URL } from 'node:url';
import { normalizeRouteHash, planDashboardNavigation, safeOrigin, safeUrl, validateConnection } from './dashboard-window-navigation.js';
import { localWindowWebPreferences } from './window-security.js';
import { STARTUP_BACKGROUND_COLOR } from './startup-background.js';

const dashboardPreloadPath = fileURLToPath(new URL('./preload.cjs', import.meta.url));
const DASHBOARD_WINDOW_LIMITS = Object.freeze({ minWidth: 900, minHeight: 600 });
// The page load event precedes the first React route's commit.
// Wait for actual route content rather than revealing its loading skeleton.
const DASHBOARD_READY_SCRIPT = `new Promise((resolve, reject) => {
  const ready = () => {
    const shell = document.querySelector('[data-react-dashboard-ready="true"]');
    const route = document.getElementById('routeRoot')?.firstElementChild;
    return Boolean(shell && route && !route.classList.contains('dashboard-state-loading'));
  };
  let settled = false;
  let timeout;
  const observer = new MutationObserver(() => { if (ready()) finish(); });
  function finish(error) {
    if (settled) return;
    settled = true;
    observer.disconnect();
    clearTimeout(timeout);
    if (error) reject(error);
    else resolve(true);
  }
  observer.observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] });
  timeout = setTimeout(() => finish(new Error('Dashboard UI did not finish loading.')), 30000);
  if (ready()) finish();
})`;
import { dashboardTitleBarOverlay, dashboardWindowChrome, dashboardWindowChromeState } from "./window-chrome.js";

function createDashboardWindowManager(deps) {
  const {
    BrowserWindow, shell, app, dialog, screen, getConnection, getConnectionIdentity,
    nativeTheme,
    platform = process.platform,
    iconPath = '',
    canHideOnClose = () => true,
    canUserClose = () => true,
    isQuitting = () => false,
    onError = () => {},
    onLoadError = onError,
    onRendererGone = () => {}
  } = deps;
  const windowSession = deps.windowSession ?? createDashboardWindowSession(app.getPath?.('userData'));
  let dashboardWindow = null;
  let windowCreationPromise = null;
  let dashboardOrigin = '';
  let dashboardAuthGeneration = '';
  let readyDocument = null;
  let documentRevision = 0;
  let pendingOpen = null;
  let reloadRequired = false;
  let persistTimer = null;
  let persistTail = Promise.resolve();
  let lastPersisted = null;
  let persistRevision = 0;
  let themePreference = 'system';
  let rendererRecoveryTimer = null;
  let lastRendererCrashAt = 0;

  nativeTheme?.on?.('updated', () => {
    if (themePreference === 'system') applyTitleBarOverlay();
  });

  async function open(routeHash = '', options = {}) {
    if (isQuitting()) throw new Error('Dashboard window is unavailable while Rel.AI is quitting.');
    if (!routeHash && options.forceReload !== true) {
      // A second activation must not expose a cold document or race a reauthentication.
      if (pendingOpen) return pendingOpen;
      const win = getWindow();
      if (win && readyDocument?.win === win) {
        const live = getConnectionIdentity?.();
        if (live && readyDocument.authGeneration && String(live.authGeneration) === readyDocument.authGeneration
          && live.origin === readyDocument.origin && safeOrigin(win.webContents.getURL()) === live.origin
          && !win.webContents.isCrashed()) {
          return reveal(win);
        }
      }
    }
    // Preserve explicit navigation order; a Settings click must not overtake a
    // pending forced authentication. Ordinary tray gestures above join the tail.
    const perform = () => openWithConnection(routeHash, options);
    const pending = pendingOpen ? pendingOpen.then(perform) : perform();
    pendingOpen = pending;
    try { return await pending; }
    finally { if (pendingOpen === pending) pendingOpen = null; }
  }

  async function openWithConnection(routeHash, options) {
    if (isQuitting()) throw new Error('Dashboard window is unavailable while Rel.AI is quitting.');
    if (options.forceReload === true) {
      readyDocument = null;
      reloadRequired = true;
    }
    const connection = await getConnection();
    const target = validateConnection(connection);
    const authGeneration = String(connection?.authGeneration ?? '');
    const requestedHash = routeHash ? normalizeRouteHash(routeHash) : '';
    if (requestedHash) target.hash = requestedHash;
    dashboardOrigin = target.origin;
    const win = await getOrCreateWindow();
    const current = safeUrl(win.webContents.getURL());
    const forceReload = reloadRequired;
    if (forceReload && !requestedHash && current?.hash) target.hash = current.hash;
    const { sameDashboard, authRefreshRequired } = planDashboardNavigation(current, target, { requestedHash, currentAuthGeneration: dashboardAuthGeneration, nextAuthGeneration: authGeneration });
    let checkedRevision = null;
    try {
      if (!sameDashboard || authRefreshRequired || forceReload) {
        readyDocument = null;
        try { await win.loadURL(target.href); }
        catch (error) { if (!isAbortedNavigationError(error)) throw error; }
      } else if (requestedHash && current.hash !== requestedHash) {
        await navigateDashboardHash(win, requestedHash);
      }
      if (!win.isVisible()) {
        checkedRevision = documentRevision;
        await win.webContents.executeJavaScript(DASHBOARD_READY_SCRIPT);
      }
    } catch (error) {
      // A failed initial boot must remain hidden and reload on the next retry.
      if ((checkedRevision === null || checkedRevision === documentRevision) && !win.isDestroyed() && !win.isVisible()) win.destroy();
      throw error;
    }
    const live = getConnectionIdentity?.();
    if ((getConnectionIdentity && (!live || live.origin !== target.origin || String(live.authGeneration) !== authGeneration))
      || (checkedRevision !== null && checkedRevision !== documentRevision)
      || safeOrigin(win.webContents.getURL()) !== target.origin) {
      // No proof for the replacement document. Leave it intact and let startup recovery retry.
      throw new Error('Dashboard connection or document changed before it was ready.');
    }
    if (checkedRevision !== null) readyDocument = { win, origin: target.origin, authGeneration };
    if (authGeneration) dashboardAuthGeneration = authGeneration;
    reloadRequired = false;
    return reveal(win);
  }

  function reveal(win) {
    if (win.isMinimized()) win.restore();
    win.show();
    win.focus();
    return win;
  }

  async function navigateDashboardHash(win, hash) {
    if (typeof win.webContents.executeJavaScript === 'function') {
      await win.webContents.executeJavaScript(`location.hash = ${JSON.stringify(hash)}`);
      return;
    }
    const current = safeUrl(win.webContents.getURL());
    if (!current) return;
    current.hash = hash;
    await win.loadURL(current.href);
  }

  async function getOrCreateWindow() {
    if (dashboardWindow && !dashboardWindow.isDestroyed()) return dashboardWindow;
    if (windowCreationPromise) return windowCreationPromise;
    const pending = createWindow();
    windowCreationPromise = pending;
    try {
      return await pending;
    } finally {
      if (windowCreationPromise === pending) windowCreationPromise = null;
    }
  }

  async function createWindow() {
    const bounds = await readBounds();
    if (isQuitting()) throw new Error('Dashboard window is unavailable while Rel.AI is quitting.');
    if (dashboardWindow && !dashboardWindow.isDestroyed()) return dashboardWindow;
    const chrome = dashboardWindowChrome(platform, resolvedTheme());
    dashboardWindow = new BrowserWindow({
      ...bounds,
      ...chrome.windowOptions,
      minWidth: Math.min(DASHBOARD_WINDOW_LIMITS.minWidth, bounds.width),
      minHeight: Math.min(DASHBOARD_WINDOW_LIMITS.minHeight, bounds.height),
      show: false,
      autoHideMenuBar: true,
      title: 'Rel.AI MCP Dashboard',
      icon: iconPath || undefined,
      backgroundColor: STARTUP_BACKGROUND_COLOR,
      webPreferences: {
        ...localWindowWebPreferences(dashboardPreloadPath, 'persist:relai-dashboard', 'dashboard')
      }
    });
    secureSession(dashboardWindow.webContents.session);
    configureNavigation(dashboardWindow);
    dashboardWindow.on('resize', schedulePersist);
    dashboardWindow.on('move', schedulePersist);
    bindWindowState(dashboardWindow);
    dashboardWindow.on('close', event => {
      void persistBounds();
      if (isQuitting()) return;
      event.preventDefault();
      if (!canUserClose()) {
        dashboardWindow.show();
        dashboardWindow.focus();
        return;
      }
      if (!canHideOnClose()) {
        app.quit();
        return;
      }
      dashboardWindow.hide();
    });
    dashboardWindow.on('closed', () => { readyDocument = null; dashboardWindow = null; });
    return dashboardWindow;
  }

  function secureSession(session) {
    session.setPermissionRequestHandler((_webContents, _permission, callback) => callback(false));
    session.setPermissionCheckHandler(() => false);
  }

  function configureNavigation(win) {
    // A reload replaces the document; a hash change keeps the already-rendered shell.
    win.webContents.on('did-start-navigation', details => {
      if (details.isMainFrame && !details.isSameDocument) {
        documentRevision++;
        readyDocument = null;
      }
    });
    win.webContents.on('will-attach-webview', event => event.preventDefault());
    win.webContents.on('will-navigate', (event, target) => {
      if (safeOrigin(target) === dashboardOrigin) return;
      event.preventDefault();
      openExternal(target);
    });
    win.webContents.setWindowOpenHandler(({ url }) => {
      openExternal(url);
      return { action: 'deny' };
    });
    win.webContents.on('did-fail-load', (_event, code, description, url, isMainFrame) => {
      if (isMainFrame && code !== -3) onLoadError(new Error(`Dashboard failed to load ${url}: ${description}`));
    });
    win.webContents.on('render-process-gone', (_event, details) => handleRendererGone(win, details));
    win.webContents.on('before-input-event', (event, input) => {
      const reload = input.key === 'F5' || ((input.control || input.meta) && input.key.toLowerCase() === 'r');
      if (!reload) return;
      event.preventDefault();
      win.webContents.reload();
    });
  }

  function handleRendererGone(win, details = {}) {
    if (isQuitting() || win !== dashboardWindow) return;
    const reason = String(details.reason || 'unknown');
    const exitCode = Number.isInteger(details.exitCode) ? details.exitCode : null;
    const current = safeUrl(win.webContents.getURL());
    const routeHash = current?.hash || '';
    onRendererGone(new Error(`Dashboard renderer exited (${reason}${exitCode == null ? '' : `, code ${exitCode}`}).`), {
      reason,
      exitCode
    });
    if (!win.isDestroyed()) win.destroy();
    const now = Date.now();
    if (now - lastRendererCrashAt < 5_000) {
      onLoadError(new Error('Dashboard renderer failed repeatedly. Open Troubleshooting and review the local crash diagnostics.'));
      return;
    }
    lastRendererCrashAt = now;
    if (rendererRecoveryTimer) clearTimeout(rendererRecoveryTimer);
    rendererRecoveryTimer = setTimeout(() => {
      rendererRecoveryTimer = null;
      void open(routeHash, { forceReload: true }).catch(onLoadError);
    }, 100);
    rendererRecoveryTimer.unref?.();
  }

  function isAbortedNavigationError(error) {
    const message = String(error?.message || error || '');
    return error?.code === 'ERR_ABORTED'
      || Number(error?.code) === -3
      || Number(error?.errno) === -3
      || /\bERR_ABORTED\b/i.test(message);
  }

  function openExternal(target) {
    try {
      const url = new URL(target);
      if (url.protocol === 'https:') Promise.resolve(shell.openExternal(url.href)).catch(onError);
    } catch { /* Invalid and non-HTTPS targets stay blocked. */ }
  }

  async function pickFolder() {
    const parent = dashboardWindow && !dashboardWindow.isDestroyed() ? dashboardWindow : createPickerAnchor();
    try {
      if (parent !== dashboardWindow) {
        parent.showInactive();
        parent.moveTop();
        app.focus({ steal: true });
        parent.focus();
      }
      const result = await dialog.showOpenDialog(parent, {
        title: 'Select workspace folder',
        properties: ['openDirectory']
      });
      return result && !result.canceled && result.filePaths?.[0] ? result.filePaths[0] : null;
    } finally {
      if (parent !== dashboardWindow && !parent.isDestroyed()) parent.destroy();
    }
  }

  function createPickerAnchor() {
    return new BrowserWindow({
      width: 1,
      height: 1,
      show: false,
      frame: false,
      skipTaskbar: true,
      alwaysOnTop: true,
      focusable: true
    });
  }

  function schedulePersist() {
    if (persistTimer) clearTimeout(persistTimer);
    const revision = ++persistRevision;
    persistTimer = setTimeout(() => {
      persistTimer = null;
      void queuePersist(revision);
    }, 250);
    persistTimer.unref?.();
  }

  function queuePersist(revision) {
    const win = getWindow();
    if (!win || typeof win.getBounds !== 'function') return persistTail;
    const raw = readNormalBounds(win);
    const area = resolveWorkArea(screen, raw);
    // Never overlap native replacements; capture normal bounds before destruction.
    // Superseded/identical events need no process and a final close waits for its save.
    persistTail = persistTail.then(async () => {
      if (revision !== persistRevision) return;
      try {
        if (lastPersisted &&
          ['x', 'y', 'width', 'height'].every(key => raw[key] === lastPersisted[key])) return;
        lastPersisted = await windowSession.save(area, raw);
      } catch { /* An unavailable profile must not prevent the dashboard from closing. */ }
    });
    return persistTail;
  }

  function persistBounds() {
    if (persistTimer) clearTimeout(persistTimer);
    persistTimer = null;
    return queuePersist(++persistRevision);
  }

  async function readBounds() {
    let saved = null;
    try { saved = await windowSession.read(); } catch { /* No usable saved bounds. */ }
    const area = resolveWorkArea(screen, saved || {});
    const bounds = await windowSession.place(area, saved);
    lastPersisted = saved;
    return bounds;
  }

  function readNormalBounds(win) {
    if (!win) return {};
    try {
      if (typeof win.getNormalBounds === 'function') return win.getNormalBounds();
    } catch { /* fall back to current bounds */ }
    return typeof win.getBounds === 'function' ? win.getBounds() : {};
  }

  function resolveWorkArea(screenApi, bounds) {
    let display = null;
    try {
      if (screenApi && typeof screenApi.getDisplayMatching === 'function' && hasPosition(bounds)) {
        display = screenApi.getDisplayMatching(bounds);
      }
      if (!display && screenApi && typeof screenApi.getPrimaryDisplay === 'function') display = screenApi.getPrimaryDisplay();
    } catch { /* use a fixed fallback work area */ }
    const area = display?.workArea;
    if (area && positive(area.width) && positive(area.height)) return area;
    const size = display?.workAreaSize;
    if (size && positive(size.width) && positive(size.height)) return { x: 0, y: 0, width: Number(size.width), height: Number(size.height) };
    return { x: 0, y: 0, width: 1440, height: 900 };
  }

  function hasPosition(value) {
    return Number.isFinite(Number(value?.x)) && Number.isFinite(Number(value?.y));
  }

  function positive(value) {
    return Number.isFinite(Number(value)) && Number(value) > 0;
  }

  function getState() {
    return dashboardWindowChromeState(getWindow(), platform);
  }

  function setThemePreference(value) {
    themePreference = ['dark', 'light'].includes(value) ? value : 'system';
    applyTitleBarOverlay();
    return themePreference;
  }

  function resolvedTheme() {
    if (themePreference !== 'system') return themePreference;
    return nativeTheme?.shouldUseDarkColors === false ? 'light' : 'dark';
  }

  function applyTitleBarOverlay() {
    const win = getWindow();
    if (platform !== 'win32' || !win || typeof win.setTitleBarOverlay !== 'function') return;
    win.setTitleBarOverlay(dashboardTitleBarOverlay(resolvedTheme()));
  }

  function requireWindow() {
    const win = getWindow();
    if (!win) throw new Error('Dashboard window is not available.');
    return win;
  }

  function sendWindowState() {
    const win = getWindow();
    if (win && typeof win.webContents?.send === 'function') {
      win.webContents.send('desktop:window-state', getState());
    }
  }

  function bindWindowState(win) {
    for (const name of ['show', 'minimize', 'restore', 'maximize', 'unmaximize', 'enter-full-screen', 'leave-full-screen']) {
      win.on(name, sendWindowState);
    }
  }

  function minimize() {
    requireWindow().minimize();
    return getState();
  }

  function toggleMaximize() {
    const win = requireWindow();
    if (win.isMaximized()) win.unmaximize();
    else win.maximize();
    return getState();
  }

  function requestClose() {
    requireWindow().close();
    return { ok: true };
  }

  async function close() {
    if (rendererRecoveryTimer) clearTimeout(rendererRecoveryTimer);
    rendererRecoveryTimer = null;
    if (windowCreationPromise) {
      try { await windowCreationPromise; } catch {}
    }
    await persistBounds();
    if (dashboardWindow && !dashboardWindow.isDestroyed()) dashboardWindow.destroy();
    dashboardWindow = null;
  }

  function getWindow() {
    return dashboardWindow && !dashboardWindow.isDestroyed() ? dashboardWindow : null;
  }

  return { open, close, getWindow, pickFolder, getState, setThemePreference, minimize, toggleMaximize, requestClose };
}

export { createDashboardWindowManager, validateConnection, normalizeRouteHash };

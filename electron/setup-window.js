import { fitWindowToContent, WINDOW_SIZE_LIMITS } from './window-size.js';
import { installLocalProtocol, localRendererUrl } from './local-protocol.js';
import { localWindowWebPreferences, secureLocalWindow } from './window-security.js';
import { STARTUP_BACKGROUND_COLOR } from './startup-background.js';

function createSetupWindowManager(deps) {
  const {
    BrowserWindow, iconPath = '', preloadPath, rendererRoot, runtimeLogs, isQuitting, startupSplash,
    shouldQuitOnClose = () => false, requestQuit
  } = deps;
  let window = null;
  let recoveryMode = false;
  let updateMode = false;
  let updateVersions = { previousVersion: '', currentVersion: '' };
  let returnToFallback = false;

  function create(options = {}) {
    if (window && !window.isDestroyed()) {
      window.show();
      window.focus();
      return window;
    }
    recoveryMode = options.recovery === true;
    updateMode = recoveryMode ? false : options.update === true;
    updateVersions = {
      previousVersion: sanitizeVersion(options.previousVersion),
      currentVersion: sanitizeVersion(options.currentVersion)
    };
    returnToFallback = recoveryMode;
    const query = recoveryMode
      ? { recovery: '1' }
      : updateMode
        ? { update: '1', previousVersion: updateVersions.previousVersion, currentVersion: updateVersions.currentVersion }
        : {};
    const rendererUrl = localRendererUrl('wizard.html', query);
    window = new BrowserWindow({
      width: WINDOW_SIZE_LIMITS.wizard.minWidth,
      height: 620,
      minWidth: WINDOW_SIZE_LIMITS.wizard.minWidth,
      minHeight: WINDOW_SIZE_LIMITS.wizard.minHeight,
      resizable: true,
      maximizable: true,
      useContentSize: true,
      webPreferences: localWindowWebPreferences(preloadPath, 'relai-setup', 'application'),
      backgroundColor: STARTUP_BACKGROUND_COLOR,
      title: recoveryMode ? 'Rel.AI MCP - Connection Recovery' : updateMode ? 'Rel.AI MCP - Update' : 'Rel.AI MCP - Setup',
      icon: iconPath || undefined,
      autoHideMenuBar: true
    });
    installLocalProtocol(window.webContents.session.protocol, rendererRoot);
    secureLocalWindow(window, {
      allowedUrl: rendererUrl,
      onError: error => runtimeLogs.append(error.message, { level: 'warning', source: 'electron-security' })
    });
    const created = window;
    const reportInitialView = !recoveryMode && !updateMode ? options.reportInitialView : null;
    if (reportInitialView && rendererUrl === NORMAL_SETUP_URL) {
      observeInitialSetup(created, reportInitialView, () => window === created && !isQuitting());
    }
    void created.loadURL(rendererUrl).catch(error => {
      runtimeLogs.append(`Setup renderer failed to load: ${formatError(error)}`, { level: 'error', source: 'electron-renderer' });
    });
    created.webContents.on('did-finish-load', () => fitWindowToContent(created, { type: 'wizard' }));
    created.on('close', event => {
      if (window !== created || recoveryMode || updateMode || isQuitting() || !shouldQuitOnClose()) return;
      event.preventDefault();
      requestQuit();
    });
    created.on('closed', () => reset());
    return window;
  }

  function close(options = {}) {
    returnToFallback = options.returnToFallback === true && recoveryMode;
    if (window && !window.isDestroyed()) window.destroy();
    else reset();
  }

  function reset() {
    const shouldReturn = returnToFallback;
    window = null;
    recoveryMode = false;
    updateMode = false;
    updateVersions = { previousVersion: '', currentVersion: '' };
    returnToFallback = false;
    if (shouldReturn && !isQuitting()) {
      startupSplash.show();
      startupSplash.update('Connection setup was closed.', { blocked: true });
    }
  }

  function getWindow() {
    return window && !window.isDestroyed() ? window : null;
  }

  function isUpdateMode() {
    return updateMode === true && getWindow() !== null;
  }

  return { create, close, getWindow, isUpdateMode };
}

const NORMAL_SETUP_URL = 'relai-app://renderer/wizard.html';
const NORMAL_SETUP_WORLD = 1001;
const NORMAL_SETUP_DOM = `(() => {
  if (document.URL !== 'relai-app://renderer/wizard.html' || document.readyState !== 'complete') return false;
  const heading = document.querySelector('h1#wizardTitle');
  const button = document.querySelector('button#connectBtn');
  return heading?.textContent.trim() === 'Connect this computer to OpenAI'
    && button?.textContent.trim() === 'Connect this computer'
    && button.disabled === false;
})()`;

// Observe the existing window; never change when it is loaded or shown.
function observeInitialSetup(window, report, isCurrent) {
  const contents = window.webContents;
  let revision = 0;
  let inspected = -1;
  let started = false;
  let responseOk = false;
  let loaded = false;
  let lastState = 'normal-loading';
  const publish = (state, hwnd = '') => {
    if (lastState === state) return;
    lastState = state;
    report(state, hwnd);
  };
  const invalidateDocument = state => {
    revision++;
    started = responseOk = loaded = false;
    publish(state);
  };
  const canInspect = () => responseOk && loaded && isCurrent() && !window.isDestroyed() && !contents.isDestroyed()
    && contents.getURL() === NORMAL_SETUP_URL && !contents.isLoadingMainFrame()
    && window.isVisible() && !window.isMinimized();
  const inspect = async () => {
    if (inspected === revision || !canInspect()) return;
    const boundRevision = inspected = revision;
    let normalDom = false;
    try {
      // No arguments or script from the renderer, no user gesture, and no
      // data or values cross back from the packaged page except one boolean.
      normalDom = await contents.executeJavaScriptInIsolatedWorld(NORMAL_SETUP_WORLD, [{ code: NORMAL_SETUP_DOM }], false);
    } catch {
      // A failed evaluation does not certify a loaded page.
    }
    if (revision !== boundRevision || !canInspect()) return;
    if (normalDom !== true) { publish('normal-dom-unverified'); return; }
    try {
      const native = window.getNativeWindowHandle();
      const handle = native.length === 8 ? native.readBigUInt64LE()
        : native.length === 4 ? BigInt(native.readUInt32LE()) : 0n;
      if (handle > 0n && handle <= 0x7fff_ffff_ffff_ffffn) publish('normal-ready', String(handle));
      else publish('normal-window-unavailable');
    } catch {
      publish('normal-window-unavailable');
    }
  };
  contents.on('did-start-navigation', event => {
    if (event.isMainFrame !== true) return;
    if (event.isSameDocument || event.url !== NORMAL_SETUP_URL) {
      invalidateDocument('normal-response-invalid');
      return;
    }
    invalidateDocument('normal-loading');
    started = true;
  });
  contents.on('did-navigate', (_event, url, statusCode) => {
    if (!started || url !== NORMAL_SETUP_URL || statusCode !== 200) {
      invalidateDocument('normal-response-invalid');
      return;
    }
    responseOk = true;
  });
  contents.on('did-finish-load', () => {
    if (!responseOk) return;
    loaded = true;
    void inspect();
  });
  contents.on('did-stop-loading', () => { void inspect(); });
  contents.on('did-fail-load', (_event, _code, _description, _url, isMainFrame) => {
    if (isMainFrame === true) invalidateDocument('normal-load-failed');
  });
  contents.on('did-navigate-in-page', (_event, url, isMainFrame) => {
    if (isMainFrame === true && url !== NORMAL_SETUP_URL) invalidateDocument('normal-response-invalid');
  });
  contents.on('render-process-gone', () => invalidateDocument('normal-window-unavailable'));
  const hidden = () => {
    revision++;
    publish('normal-window-unavailable');
  };
  window.on('show', () => { void inspect(); });
  window.on('restore', () => { void inspect(); });
  window.on('hide', hidden);
  window.on('minimize', hidden);
  window.once('closed', () => invalidateDocument('normal-window-unavailable'));
}

function sanitizeVersion(value) {
  return String(value || '').replace(/[\r\n\t]+/g, ' ').replace(/\s+/g, ' ').trim().slice(0, 80);
}

function formatError(error) {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}

export { createSetupWindowManager };

import * as path from 'node:path';
import { fileURLToPath } from 'node:url';

import { createAppUpdater } from './app-updater.js';
import { configureApplicationIdentity } from './app-identity.js';
import { createBrowserSurfaceHost } from './browser-surface-host.js';
import { readBuildStatus } from './build-provenance.js';
import { createDashboardWindowManager } from './dashboard-window.js';
import { createDesktopLifecycleManager, installedWindowsActivationPath, installedWindowsRelaunchArgs } from './desktop-lifecycle.js';
import { createDesktopLocalDataManager } from './desktop-local-data.js';
import { createDesktopOsOperations } from './desktop-os-operations.js';
import { createDesktopNotifications } from './desktop-notifications.js';
import { createDesktopPowerIntegration } from './desktop-power.js';
import { createDesktopTray } from './desktop-tray.js';
import { desktopStatusFailure, initialDesktopStatus, normalizeDesktopStatus } from './desktop-status.js';
import { createDiagnosticFiles } from './diagnostic-files.js';
import { registerIpcHandlers } from './ipc-handlers.js';
import { hasExistingConfig, isManualUpdateInstall, readGuiConfig } from './launcher-utils.js';
import { installLocalProtocol, localRendererUrl, registerLocalScheme } from './local-protocol.js';
import { createPulseWindowManager } from './pulse-window.js';
import { importResourceModule } from './resource-path.js';
import { createRuntimeLogBuffer } from './runtime-log-buffer.js';
import { createSecureTunnelRuntime } from './secure-tunnel-runtime.js';
import { createDesktopServiceRuntime } from './service-runtime.js';
import { createServiceProcessClient } from './service-process-client.js';
import { createInstalledClipboardOwner } from './installed-clipboard-actor.js';
import { createSetupWindowManager } from './setup-window.js';
import { createStartupSplashManager } from './startup-splash.js';
import { createShutdownCoordinator } from './shutdown-coordinator.js';
import { clearUpdateInstallMarker, completeUpdateInstallMarker, createUpdateInstallMarker, markUpdateInstallPhase } from './update-install-marker.js';
import { launchUpdateStatusHelper } from './update-status-helper.js';
import { createTaskCodeIdeLauncher } from './task-code-ide.js';
import { createTaskbarCompletionBadge } from './taskbar-completion-badge.js';
import { taskActivityBlockReason } from './tool-sleep-blocker.js';
import { createTunnelCredentialStore } from './tunnel-credentials.js';
import { createTunnelConnectionStore } from './tunnel-connections.js';
import { createTunnelRecoverySupervisor } from './tunnel-recovery-supervisor.js';
import { createTunnelRuntimePool } from './tunnel-runtime-pool.js';
import { createUpdateSupportPolicy } from './update-support-policy.js';
import { fitWindowToContent } from './window-size.js';
import { recordControllerInitialView, removeControllerRuntimeMarker, writeControllerRuntimeMarker } from './controller-runtime.js';
import { readDesktopSettings, saveDesktopSettings } from './desktop-settings.js';

const electronRoot = path.dirname(fileURLToPath(import.meta.url));
const preloadPath = path.join(electronRoot, 'preload.cjs');
const rendererRoot = path.join(electronRoot, 'renderer');
const smokeLog = stage => {
  if (process.env.REL_AI_DESKTOP_SMOKE_NONCE) console.error(`[rel-ai-smoke] ${stage}`);
};

async function createDesktopHost(options = {}) {
  const {
    app,
    BrowserWindow,
    WebContentsView,
    ipcMain,
    Tray,
    Menu,
    clipboard,
    shell,
    nativeImage,
    nativeTheme,
    powerMonitor,
    powerSaveBlocker,
    Notification,
    dialog,
    screen,
    protocol,
    session,
    safeStorage,
    utilityProcess,
    autoUpdater
  } = options;
  requireDesktopDependencies(options);

  registerLocalScheme(protocol);
  configureApplicationIdentity(app);

  smokeLog('desktop host resource imports start');
  const [connection, configModule, errorContracts, processEnvironment, browserProfiles, goalState] = await Promise.all([
    importResourceModule('src/connectionProfile.js'),
    importResourceModule('src/config.js'),
    importResourceModule('src/contracts/errors.ts'),
    importResourceModule('src/processEnvironment.js'),
    importResourceModule('src/browser/browserProfile.ts'),
    importResourceModule('src/chatgptGoalState.js')
  ]);
  smokeLog('desktop host resource imports complete');
  const { ERROR_CODES } = errorContracts;
  let processModulePromise = null;
  const terminateProcessTree = async (...args) => {
    processModulePromise ||= importResourceModule('src/process.js');
    const processModule = await processModulePromise;
    return processModule.terminateProcessTree(...args);
  };
  const { makeServiceProcessEnvironment, makeTunnelProcessEnvironment } = processEnvironment;
  const iconPath = app.isPackaged
    ? path.join(process.resourcesPath, 'app-icon.png')
    : path.join(electronRoot, 'build', 'icon.png');
  const useTrayNotificationFallback = process.platform === 'win32' && app.isPackaged !== true;

  let serviceRuntime = null;
  let serviceProcessClient = null;
  let desktopTray = null;
  let tunnelRecoverySupervisor = null;
  let appUpdater = null;
  let updateSupportPolicy = null;
  let isQuitting = false;
  let pendingLogout = null;
  // Split activation must not erase an uncertain old-owner drain merely
  // because utility invalidation removed its last queryable child.
  let installedActivationDrainPending = false;
  let allowUpdaterQuit = false;
  let updateInstallPrepared = false;
  let lastServiceContextKey = '';
  let startPromise = null;
  let startupRetryTimer = null;
  let startupRetryAttempt = 0;
  let eventsBound = false;
  const buildStatus = readBuildStatus({ app });
  let currentStatus = initialDesktopStatus(app.getVersion(), buildStatus);

  const diagnosticFiles = createDiagnosticFiles({ app, shell });
  const runtimeLogs = createRuntimeLogBuffer({ filePath: () => diagnosticFiles.serviceLogPath() });
  const desktopNotifications = createDesktopNotifications({
    app,
    Notification,
    iconPath,
    isReady: () => app.isReady(),
    useNativeNotifications: !useTrayNotificationFallback,
    showFallbackNotification: content => desktopTray?.showBalloon(content) === true,
    onNotificationClick: focusActiveWindow,
    onLog: (message, logOptions) => runtimeLogs.append(message, logOptions)
  });
  const tunnelCredentials = createTunnelCredentialStore({ safeStorage });
  const tunnelConnections = createTunnelConnectionStore({ safeStorage });
  const taskCodeIde = createTaskCodeIdeLauncher({ shell });
  const startupSplash = createStartupSplashManager({
    BrowserWindow,
    iconPath,
    preloadPath,
    rendererUrl: localRendererUrl('splash.html'),
    installProtocol: sessionProtocol => installLocalProtocol(sessionProtocol, rendererRoot),
    isQuitting: () => isQuitting,
    onError: error => runtimeLogs.append(error.message, { level: 'warning', source: 'startup-splash' })
  });
  const setupWindowManager = createSetupWindowManager({
    BrowserWindow,
    iconPath,
    preloadPath,
    rendererRoot,
    runtimeLogs,
    isQuitting: () => isQuitting,
    // Honor the same explicit nonresident policy on normal Portable Setup.
    // A window close must use the regular application shutdown coordinator.
    shouldQuitOnClose: () => portable && desktopLifecycle.getStatus().keepRunningOnClose === false,
    requestQuit: () => app.quit(),
    startupSplash
  });
  const pulseWindowManager = createPulseWindowManager({
    BrowserWindow,
    screen,
    iconPath,
    preloadPath,
    rendererUrl: localRendererUrl('pulse.html'),
    installProtocol: sessionProtocol => installLocalProtocol(sessionProtocol, rendererRoot),
    isQuitting: () => isQuitting,
    onSecurityError: error => runtimeLogs.append(error.message, { level: 'warning', source: 'electron-security' })
  });
  const secureTunnelRuntime = createSecureTunnelRuntime({
    stopProcess: terminateProcessTree,
    makeEnvironment: makeTunnelProcessEnvironment,
    onLog: entry => {
      publicConnectionLog('openai-tunnel', entry);
      if (entry?.code === 'tunnel_upstream_5xx') {
        serviceProcessClient?.updateContext({
          transportEvent: { event: 'upstream_5xx', at: entry.ts || new Date().toISOString() }
        });
      }
    },
    onStatus: handleTunnelStatus
  });
  const additionalTunnelRuntime = createTunnelRuntimePool({
    createRuntime: createSecureTunnelRuntime,
    runtimeOptions: {
      stopProcess: terminateProcessTree,
      makeEnvironment: makeTunnelProcessEnvironment
    },
    onLog: entry => publicConnectionLog('openai-tunnel', entry),
    onStatus: status => setStatus({ additionalTunnelStatuses: status.connections })
  });
  const activationExecPath = installedWindowsActivationPath({ app });
  // Only the distinct split payload enters this branch. A basename or the
  // extractor environment selects stricter checks, never authorizes a turn.
  const portable = process.platform === 'win32' && app.isPackaged === true
    && path.win32.basename(process.execPath).toLowerCase() === 'rel.ai mcp portable electron.exe';
  if (portable && (!process.env.PORTABLE_EXECUTABLE_DIR || !process.env.PORTABLE_EXECUTABLE_FILE
      || !process.env.PORTABLE_EXECUTABLE_APP_FILENAME)) throw new Error('Portable Windows launch entry is unavailable.');
  const portableEntry = portable ? Object.freeze({
    kind: 'portable',
    isCurrent: () => installedClipboard.isPortableCurrent?.(),
    close: intent => serviceProcessClient.closePortableGeneration(intent)
  }) : null;
  const recheckInstalledActivation = () => {
    if (activationExecPath && installedWindowsActivationPath({ app }) !== activationExecPath) {
      throw new Error('Installed Windows launch entry is unavailable.');
    }
    return portableEntry ?? activationExecPath;
  };
  const lifecycleExecPath = activationExecPath ?? process.execPath;
  const desktopLifecycle = await createDesktopLifecycleManager({
    app,
    execPath: lifecycleExecPath,
    verifyActivation: recheckInstalledActivation,
    onLog: (message, logOptions) => runtimeLogs.append(message, logOptions),
    errorCodes: ERROR_CODES
  });
  const dashboardWindowManager = createDashboardWindowManager({
    BrowserWindow,
    shell,
    app,
    dialog,
    screen,
    nativeTheme,
    iconPath,
    canHideOnClose: () => desktopTray?.isAvailable() === true && desktopLifecycle.getStatus().keepRunningOnClose !== false,
    canUserClose: () => allowUpdaterQuit || appUpdater?.getStatus()?.state !== 'installing',
    getConnection: buildDashboardConnection,
    getConnectionIdentity: () => serviceRuntime.getDashboardConnectionIdentity(),
    isQuitting: () => isQuitting,
    onError: error => setStatus({ error: formatError(error), errorCode: ERROR_CODES.UNKNOWN }),
    onLoadError: error => {
      setStatus({ error: formatError(error), errorCode: ERROR_CODES.DASHBOARD_UNAVAILABLE });
      showStartupProblem('Dashboard unavailable. Retrying automatically…');
      scheduleStartupRetry();
    },
    onRendererGone: (error, details) => runtimeLogs.append(formatError(error), {
      level: 'warning',
      source: 'dashboard-renderer',
      details
    })
  });
  const browserProfileConfig = () => configModule.readConfig({ allowMissing: true });
  const browserSurfaceHost = createBrowserSurfaceHost({
    BrowserWindow,
    WebContentsView,
    session,
    getDashboardWindow: dashboardWindowManager.getWindow,
    openDashboard: route => showDashboardWindow(route),
    goalLoginProfileDirectory: path.join(app.getPath('userData'), 'goal-chatgpt-profile'),
    getGoalConnections: configuredGoalConnections,
    assertGoalCurrent: fence => {
      const current = goalState.loadGoal(browserProfileConfig(), fence.workId);
      if (!current?.active || current.revision !== fence.expectedGoalRevision
        || current.conversationId !== fence.conversationId
        || String(current.tunnelId || '') !== String(fence.tunnelId || '')
        || ['stopped', 'paused', 'blocked', 'needs_user', 'needs_finalization'].includes(current.state)) {
        throw Object.assign(new Error('Goal changed before browser submission.'), {
          code: 'GOAL_REVISION_STALE', stale: true, notSent: true
        });
      }
    },
    clearPersistentData: () => browserProfiles.clearPersistentBrowserProfiles(browserProfileConfig()),
    listPersistentProfiles: () => browserProfiles.persistentBrowserProfileDirectories(browserProfileConfig()),
    readPersistentSites: profileDirectory => browserProfiles.readPersistentBrowserSites(profileDirectory),
    recordPersistentSite: (profileDirectory, url) => browserProfiles.recordPersistentBrowserSite(profileDirectory, url),
    flushPersistentSites: profileDirectory => browserProfiles.waitPersistentBrowserSiteWrites(profileDirectory),
    forgetPersistentSite: (profileDirectory, origin) => browserProfiles.forgetPersistentBrowserSite(profileDirectory, origin),
    onEvent: event => serviceProcessClient?.sendNativeEvent(event),
    onError: error => runtimeLogs.append(formatError(error), { level: 'warning', source: 'embedded-browser' })
  });
  const taskbarCompletionBadge = createTaskbarCompletionBadge({
    app,
    nativeImage,
    platform: process.platform,
    getWindow: () => dashboardWindowManager.getWindow()
      || startupSplash.getWindow()
      || setupWindowManager.getWindow()
      || null,
    isApplicationOpen: () => BrowserWindow.getAllWindows().some(win => !win.isDestroyed() && win.isVisible() && win.isFocused())
  });
  const serviceCwd = path.dirname(electronRoot);
  const utilityConfigPath = path.resolve(serviceCwd, configModule.getConfigPath());
  const observeClipboardPreAccept = process.platform === 'win32' && app.isPackaged === true
    && activationExecPath && !portable
    && process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1'
    && process.env.REL_AI_RELEASE_INSTALL_TEST === '1'
    && process.env.REL_AI_INSTALLER_TEST_ISOLATED === '1'
    && process.env.REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST === '1'
    && process.env.GITHUB_ACTIONS === 'true' && process.env.RUNNER_ENVIRONMENT === 'github-hosted'
    && process.env.GITHUB_REF === 'refs/heads/rust-port'
    && process.env.GITHUB_REPOSITORY === 'Kyne0328/rel-ai-chatgpt-web-harness';
  const installedClipboard = createInstalledClipboardOwner({
    app, activationExecPath, utilityConfigPath, portable,
    onPreAcceptFailure: observeClipboardPreAccept ? ({ stage, reason }) => {
      runtimeLogs.append('Installed Clipboard carrier refused before acceptance.', {
        source: 'desktop-clipboard', level: 'warning', code: 'installed_clipboard_pre_accept_refusal',
        details: { stage, reason }
      });
    } : undefined
  });
  // Only the unselected roles have an Electron MCP Clipboard effect. The
  // null-pin packaged Windows development copy has its own adjacent file.
  let legacyClipboard;
  if (installedClipboard === null) {
    const legacy = process.platform === 'win32' && app.isPackaged === true
      ? await import('./build/legacy-desktop-clipboard.js')
      : await import('./legacy-desktop-clipboard.js');
    const { assertDesktopClipboardSize } = await importResourceModule('src/contracts/desktopValidation.js');
    legacyClipboard = legacy.createLegacyDesktopClipboard(clipboard, assertDesktopClipboardSize, process.platform);
  }
  const desktopOsOperations = createDesktopOsOperations({ shell, legacyClipboard, platform: process.platform });
  serviceProcessClient = createServiceProcessClient({
    utilityProcess,
    modulePath: path.join(electronRoot, 'service-process.js'),
    isAdmissionPaused: () => installedActivationDrainPending || installedLogoutPending(),
    cwd: serviceCwd,
    env: makeServiceProcessEnvironment({
      REL_AI_OFFICIAL_BUILD: app.isPackaged === true ? '1' : '0',
      REL_AI_MCP_CONFIG: utilityConfigPath
    }, { allow: configuredProcessEnvironmentAllow() }),
    installedClipboard,
    nativeHandlers: {
      pickFolder: () => dashboardWindowManager.pickFolder(),
      clearRuntimeLogs: () => runtimeLogs.clear(),
      desktopOperation: (payload, options) => desktopOsOperations.run(payload, options),
      browserPreview: async (_payload, operationOptions) => {
        const state = browserSurfaceHost.getState();
        if (!state.active || !state.nativeSessionId || !state.nativePageId) {
          return { ok: true, available: true, active: false };
        }
        const preview = await browserSurfaceHost.run({
          action: 'screenshot',
          nativeSessionId: state.nativeSessionId,
          nativePageId: state.nativePageId,
          timeoutMs: 5_000
        }, operationOptions);
        return {
          ok: true,
          available: true,
          active: true,
          control: state.control,
          url: state.url,
          title: state.title,
          loading: state.loading,
          viewport: preview.viewport,
          image: preview.image
        };
      },
      browserOperation: (payload, operationOptions) => browserSurfaceHost.run(payload, operationOptions),
      goalProtocol: (payload, operationOptions) => browserSurfaceHost.goalProtocolRequest(payload, operationOptions)
    },
    onLog: (message, logOptions) => publicConnectionLog(logOptions.source || 'local-service', message, logOptions),
    onExit: ({ code }) => {
      if (isQuitting || !currentStatus.serverRunning) return;
      setStatus(desktopStatusFailure(
        ERROR_CODES.LOCAL_SERVICE_START_FAILED,
        `Local service process exited unexpectedly with code ${code}. Rel.AI is restarting the connection.`,
        { serverRunning: false, tunnelStatus: 'failed' }
      ));
      void launchConfiguredDesktop({ restart: true, background: true });
    }
  });
  runtimeLogs.onChange(change => serviceProcessClient.updateContext({ runtimeLogChange: change }));

  desktopTray = createDesktopTray({
    Tray,
    Menu,
    nativeImage,
    clipboard,
    iconPath,
    getStatus: () => currentStatus,
    openDashboard: openDashboardWindow,
    focusPrimaryWindow: focusActiveWindow,
    openDiagnostics: openDashboardDiagnostics,
    openSettings: openDashboardSettings,
    startServer,
    stopServer,
    retryLogout: (activationExecPath || portableEntry) ? restartConnection : null,
    canRetryLogout: () => !installedActivationDrainPending,
    getUpdateStatus: combinedUpdateStatus,
    checkForUpdates: checkApplicationUpdates,
    downloadUpdate: downloadApplicationUpdate,
    installUpdate: installApplicationUpdate,
    quit: quitApplication,
    onError: error => setStatus({ error: formatError(error), errorCode: ERROR_CODES.UNKNOWN })
  });
  const desktopPower = createDesktopPowerIntegration({
    powerMonitor,
    powerSaveBlocker,
    toolActivity: serviceProcessClient.activitySource,
    notify: desktopNotifications.show,
    onTaskCompleted: task => taskbarCompletionBadge.markCompleted(task),
    onStatusChange: setTaskActivityStatus,
    onResume: () => appUpdater?.discoverUpdate?.({ force: true }),
    onError: error => runtimeLogs.append(`Power resume handling failed: ${formatError(error)}`, {
      source: 'desktop-power',
      level: 'warning'
    })
  });
  serviceRuntime = createDesktopServiceRuntime({
    app,
    connection,
    configModule,
    serviceProcessClient,
    dashboardWindowManager,
    runtimeLogs,
    secureTunnelRuntime,
    additionalTunnelRuntime,
    tunnelConnections,
    tunnelCredentials,
    buildStatus,
    errorCodes: ERROR_CODES,
    getCurrentStatus: () => currentStatus,
    setStatus,
    replaceCurrentStatus,
    pushStatus
  });
  tunnelRecoverySupervisor = createTunnelRecoverySupervisor({
    restartConnection: () => installedActivationDrainPending
      ? Promise.reject(installedActivationPaused())
      : serviceRuntime.restartConnection(),
    onSchedule: ({ attempt, delayMs, nextRetryAt, lastError }) => {
      runtimeLogs.append('Secure MCP Tunnel reconnect scheduled.', {
        level: 'warning',
        source: 'openai-tunnel',
        code: ERROR_CODES.TUNNEL_CONNECTION_INTERRUPTED,
        details: { retryAttempt: attempt, retryInMs: delayMs, lastError }
      });
      setStatus({
        serverRunning: currentStatus.serverRunning,
        tunnelStatus: 'degraded',
        tunnelRetryAttempt: attempt,
        tunnelNextRetryAt: nextRetryAt,
        error: 'Secure MCP Tunnel is unavailable. Rel.AI is retrying automatically.',
        errorCode: ERROR_CODES.TUNNEL_CONNECTION_INTERRUPTED
      });
    }
  });
  const desktopLocalData = createDesktopLocalDataManager({
    getAdditionalDataRoots: () => [connection.stateDir()],
    getConfig: () => configModule.readConfig(),
    getServiceLogPath: () => diagnosticFiles.serviceLogPath(),
    getTaskActivity: desktopPower.getStatus,
    getUserDataPath: () => app.getPath('userData'),
    openPath: folder => shell.openPath(folder)
  });
  const shutdownCoordinator = createShutdownCoordinator({
    stopService: () => stopServer({ silent: true, terminateUtility: true }),
    stopUpdater: async () => {
      appUpdater?.stop();
      await updateSupportPolicy?.stop();
    },
    stopActivity: () => desktopPower.stop(),
    async closeWindows() {
      pulseWindowManager.stop();
      await browserSurfaceHost.closeAll();
      await dashboardWindowManager.close();
      cancelStartupRetry();
      startupSplash.hide();
      setupWindowManager.close({ returnToFallback: false });
      desktopTray.destroy();
    },
    removeRuntimeMarker: removeControllerRuntimeMarker,
    markCleanShutdown: () => desktopLifecycle.markCleanShutdown(),
    flushLogs: () => runtimeLogs.flush(),
    onLog: (message, logOptions) => runtimeLogs.append(message, logOptions)
  });
  appUpdater = await createAppUpdater({
    app,
    autoUpdater,
    getTaskActivity: desktopPower.getStatus,
    onStatusChange: pushUpdateStatus,
    onLog: (message, logOptions) => runtimeLogs.append(message, logOptions),
    onBeforeInstall: () => {
      if (installedActivationDrainPending) throw installedActivationPaused();
      return prepareApplicationUpdate();
    },
    onInstallCommit: () => {
      if (installedActivationDrainPending) throw installedActivationPaused();
      return commitApplicationUpdate();
    },
    onInstallerLaunch: () => process.platform === 'win32' ? markUpdateInstallPhase(app, 'installing') : null,
    onInstallFailed: (...args) => {
      if (!installedActivationDrainPending) return recoverApplicationUpdate(...args);
    },
    openUpdateFile: file => shell.openPath(file),
    shouldAutoDownload: () => desktopLifecycle.getStatus().autoDownloadUpdates !== false,
    getUpdateChannel: () => desktopLifecycle.getStatus().updateChannel,
    onMacInstallerOpened: closeForManualMacUpdate,
    errorCodes: ERROR_CODES
  });
  updateSupportPolicy = createUpdateSupportPolicy({
    app,
    onStatusChange: () => pushUpdateStatus(appUpdater?.getStatus()),
    onLog: (message, logOptions) => runtimeLogs.append(message, logOptions)
  });

  registerIpcHandlers({
    ipcMain,
    BrowserWindow,
    clipboard,
    shell,
    assertSetupAdmission: assertInstalledLogoutFinished,
    saveLauncherConfig: savePrimaryLauncherConfig,
    getWizardWindow: setupWindowManager.getWindow,
    closeWizard: setupWindowManager.close,
    getSplashWindow: startupSplash.getWindow,
    getDashboardWindow: dashboardWindowManager.getWindow,
    getPulseWindow: pulseWindowManager.getWindow,
    setPulseExpanded: pulseWindowManager.setExpanded,
    getDashboardWindowState: dashboardWindowManager.getState,
    minimizeDashboardWindow: dashboardWindowManager.minimize,
    toggleDashboardMaximize: dashboardWindowManager.toggleMaximize,
    requestDashboardClose: dashboardWindowManager.requestClose,
    getBrowserState: browserSurfaceHost.getState,
    setBrowserSurfaceBounds: browserSurfaceHost.setBounds,
    setBrowserControl: browserSurfaceHost.setControl,
    respondBrowserPermission: browserSurfaceHost.respondPermission,
    listSavedBrowserSites: browserSurfaceHost.listSavedSites,
    clearSavedBrowserSite: browserSurfaceHost.clearSavedSite,
    clearSavedBrowserData: browserSurfaceHost.clearSavedData,
    selectBrowserSession: browserSurfaceHost.selectSession,
    selectBrowserTab: browserSurfaceHost.selectTab,
    closeBrowserTab: browserSurfaceHost.closeTab,
    stopActiveBrowserSession: browserSurfaceHost.stopActiveSession,
    startGoalLogin: browserSurfaceHost.startGoalLogin,
    getGoalLoginStatus: browserSurfaceHost.getGoalLoginStatus,
    signOutGoalLogin: browserSurfaceHost.signOutGoalLogin,
    getRecoveryConfig,
    setTunnelApiKey: tunnelCredentials.setApiKey,
    openRecoverySetup,
    startServer,
    launchConfiguredDesktop,
    restartConnection,
    relaunchApplication,
    logoutApplication,
    quitApplication,
    openDashboardWindow,
    getDesktopSettings: currentDesktopSettings,
    saveDesktopSettings: updateDesktopSettings,
    saveAdditionalTunnel,
    removeAdditionalTunnel,
    getLocalUsage: serviceProcessClient.getLocalUsage,
    getUpdateStatus: combinedUpdateStatus,
    checkForUpdates: checkApplicationUpdates,
    downloadUpdate: downloadApplicationUpdate,
    installUpdate: installApplicationUpdate,
    getLifecycleStatus: desktopLifecycle.getStatus,
    acknowledgeConnectorRefresh: desktopLifecycle.acknowledgeConnectorRefresh,
    setLaunchAtLogin: desktopLifecycle.setLaunchAtLogin,
    setKeepAwake,
    setAppPreferences,
    getLocalDataUsage: desktopLocalData.getUsage,
    clearTemporaryLocalData: desktopLocalData.clearTemporary,
    openLocalDataFolder: desktopLocalData.openDataFolder,
    getCurrentStatus: currentDashboardStatus,
    setNotificationsEnabled: desktopNotifications.setEnabled,
    getNotificationPreferences: desktopNotifications.getPreferences,
    updateNotificationPreferences: desktopNotifications.updatePreferences,
    exportDiagnosticState: diagnosticFiles.exportReport,
    getDiagnosticRuntimeLogs: () => runtimeLogs.snapshot({ limit: 200 }),
    openDiagnosticsFolder: diagnosticFiles.openFolder,
    runTunnelDoctor: () => serviceRuntime.runTunnelDoctor(),
    getTaskCodeWorkspace: serviceProcessClient.getTaskCodeWorkspace,
    readTaskCodeDiff: serviceProcessClient.readTaskCodeDiff,
    listCodeEditors: () => ({ ok: true, editors: taskCodeIde.listEditors() }),
    openTaskCodeIde: async payload => taskCodeIde.open(
      await serviceProcessClient.getTaskCodeWorkspacePath(payload),
      payload.editorId
    ),
    fitWindowToContent
  });

  function start() {
    if (startPromise) return startPromise;
    startPromise = startDesktop();
    return startPromise;
  }

  async function startDesktop() {
    smokeLog('desktop start begin');
    const gotLock = app.requestSingleInstanceLock();
    smokeLog(`desktop instance lock: ${gotLock}`);
    if (!gotLock) {
      app.quit();
      return { ok: false, reason: 'second-instance' };
    }
    bindApplicationEvents();
    await app.whenReady();
    smokeLog('desktop app ready');

    installLocalProtocol(protocol, rendererRoot);
    const launchStarted = performance.now();
    // Do not reveal a window during login/background launches. Normal
    // foreground launches show feedback before lifecycle disk I/O completes.
    let openedAtLogin = process.argv.includes('--background');
    if (!openedAtLogin) {
      try { openedAtLogin = app.getLoginItemSettings({ path: lifecycleExecPath, args: ['--background'] })?.wasOpenedAtLogin === true; }
      catch { /* Unsupported login-item inspection is not a startup failure. */ }
    }
    if (!openedAtLogin) {
      try { startupSplash.show(); startupSplash.update('Loading settings…'); }
      catch (error) { runtimeLogs.append(`Startup splash unavailable: ${formatError(error)}`, { level: 'warning', source: 'startup-splash' }); }
    }
    // The extracted Main must already have its own measured launcher
    // generation. Observe it without making the window wait for the claim.
    const initialViewDiagnostics = portable ? installedClipboard?.portableInitialViewWitness : Boolean(activationExecPath);
    const [controllerLaunch, lifecycleStatus] = await Promise.all([
      writeControllerRuntimeMarker(app, { initialViewDiagnostics }),
      desktopLifecycle.start()
    ]);
    smokeLog('desktop lifecycle ready');
    runtimeLogs.append('Desktop lifecycle ready.', { source: 'desktop-performance', details: { elapsedMs: Math.round(performance.now() - launchStarted) } });
    dashboardWindowManager.setThemePreference(lifecycleStatus.themePreference);
    desktopPower.setKeepAwakeEnabled(lifecycleStatus.keepAwake === true);
    pulseWindowManager.setEnabled(lifecycleStatus.pulseEnabled !== false);
    pulseWindowManager.setThemePreference(lifecycleStatus.themePreference);
    pulseWindowManager.start();
    pulseWindowManager.update(currentStatus);
    serviceProcessClient.updateContext({ reducedBackgroundWork: lifecycleStatus.reducedBackgroundWork === true });
    desktopTray.setup();
    const reportInitialView = initialViewDiagnostics ? (phase, hwnd) => {
      if (isQuitting) return;
      void recordControllerInitialView(controllerLaunch, phase, hwnd).catch(() => {
        runtimeLogs.append('Could not record the initial desktop view.', { level: 'warning', source: 'desktop-lifecycle' });
      });
    } : undefined;
    routeInitialWindow(lifecycleStatus, reportInitialView);
    smokeLog('initial desktop window routed');
    desktopPower.start();
    if (process.platform === 'darwin') {
      app.on('activate', () => {
        if (isQuitting || allowUpdaterQuit || appUpdater?.getStatus()?.state === 'installing') return;
        focusActiveWindow();
      });
    }
    setImmediate(() => {
      appUpdater.start();
      updateSupportPolicy.start();
    });
    return { ok: true };
  }

  function bindApplicationEvents() {
    if (eventsBound) return;
    eventsBound = true;
    app.on('browser-window-created', (_event, win) => taskbarCompletionBadge.apply(win));
    app.on('browser-window-focus', (_event, win) => {
      taskbarCompletionBadge.clear();
      if (win === dashboardWindowManager.getWindow()) pulseWindowManager.setSuppressed(true);
      void appUpdater?.discoverUpdate?.();
    });
    app.on('browser-window-blur', (_event, win) => {
      if (win === dashboardWindowManager.getWindow()) pulseWindowManager.setSuppressed(false);
    });
    app.on('second-instance', () => {
      if (installedLogoutPending()) return;
      const setupWindow = setupWindowManager.getWindow();
      if (setupWindow) {
        setupWindow.show();
        setupWindow.focus();
        return;
      }
      focusActiveWindow();
    });
    app.on('before-quit', event => {
      if (appUpdater?.getStatus()?.installLaunchUncertain === true) {
        event.preventDefault();
        return;
      }
      if (allowUpdaterQuit || shutdownCoordinator.isPrepared()) return;
      event.preventDefault();
      isQuitting = true;
      void quitApplication();
    });
    app.on('window-all-closed', () => {});
    if (process.platform !== 'win32') {
      process.once('SIGTERM', () => { void quitApplication(); });
    }
  }

  function configuredProcessEnvironmentAllow() {
    try {
      return configModule.readConfig({ allowMissing: true }).processEnvironment?.allow || [];
    } catch {
      return [];
    }
  }

  function savePrimaryLauncherConfig(config = {}) {
    const requestedTunnelId = String(config?.tunnelId || '').trim();
    if (requestedTunnelId && tunnelConnections.list().some(connection => connection.tunnelId === requestedTunnelId)) {
      throw new Error('This Tunnel ID is already configured.');
    }
    return options.saveLauncherConfig(config);
  }

  function currentDesktopSettings() {
    const settings = readDesktopSettings({
      tunnelApiKeyConfigured: tunnelCredentials.status().apiKeyConfigured,
      notificationsEnabled: desktopNotifications.getPreferences().enabled,
      tunnelErrorCode: currentStatus.errorCode,
      tunnelError: currentStatus.error
    });
    const additional = readAdditionalTunnelSettings(settings.tunnelId);
    return {
      ...settings,
      tunnelLabel: additional.tunnelLabel,
      additionalTunnels: additional.connections,
      additionalTunnelError: additional.error,
      additionalTunnelStatuses: additionalTunnelRuntime.snapshot().connections
    };
  }

  function updateDesktopSettings(settings, { allowExistingTunnel = false, promotion = null } = {}) {
    const requestedTunnelId = String(settings?.tunnelId || '').trim();
    if (!allowExistingTunnel && requestedTunnelId && requestedTunnelId !== readGuiConfig().tunnelId
      && tunnelConnections.list().some(connection => connection.tunnelId === requestedTunnelId)) {
      throw new Error('This Tunnel ID is already configured.');
    }
    return saveDesktopSettings(settings, {
      setNotificationsEnabled: desktopNotifications.setEnabled,
      getNotificationsEnabled: () => desktopNotifications.getPreferences().enabled,
      setTunnelApiKey: tunnelCredentials.setApiKey,
      getTunnelApiKey: tunnelCredentials.getApiKey,
      clearTunnelApiKey: tunnelCredentials.clear,
      captureTunnelApiKey: tunnelCredentials.capture,
      restoreTunnelApiKey: tunnelCredentials.restore,
      installPromotedKey: promotion ? () => tunnelCredentials.installPromotion(promotion) : undefined,
      canRestart: action => taskActivityBlockReason(desktopPower.getStatus(), action),
      getCurrentStatus: () => currentStatus,
      restartConnection: () => restartConnection({ settingsChanged: true }),
      restartDesktop: () => launchConfiguredDesktop({ restart: true })
    });
  }

  async function saveAdditionalTunnel(input = {}) {
    const primaryTunnelId = currentDesktopSettings().tunnelId;
    if (input.originalTunnelId && input.originalTunnelId !== primaryTunnelId
      && !tunnelConnections.list().some(item => item.tunnelId === input.originalTunnelId)) {
      throw new Error('This tunnel connection no longer exists.');
    }
    if ((input.originalTunnelId && input.originalTunnelId === primaryTunnelId) || (!primaryTunnelId && !input.originalTunnelId)) {
      const label = String(input.label || 'Connection 1').trim();
      if (label.length > 80) throw new Error('Use a connection name of 80 characters or fewer.');
      const settings = await updateDesktopSettings({ tunnelId: input.tunnelId, tunnelApiKey: input.apiKey });
      const additional = readAdditionalTunnelSettings(input.tunnelId);
      if (additional.error) return { ...settings, saved: true, ok: false,
        error: `Primary connection settings were saved. ${additional.error}`,
        connections: [], statuses: additionalTunnelRuntime.snapshot().connections };
      tunnelConnections.setLauncherLabel(input.tunnelId, label);
      return { ...settings, saved: true, connection: { tunnelId: input.tunnelId, label },
        connections: tunnelConnections.list(), statuses: additionalTunnelRuntime.snapshot().connections };
    }
    if (String(input.tunnelId || '').trim() === primaryTunnelId) {
      throw new Error('This Tunnel ID is already configured.');
    }
    const connection = tunnelConnections.upsert(input);
    const runtime = await serviceRuntime.restartAdditionalTunnels();
    const status = runtime.connections?.find(item => item.tunnelId === connection.tunnelId) || null;
    const ok = !runtime.error && (connection.enabled === false || Boolean(status && status.state !== 'failed'));
    return {
      ok,
      saved: true,
      error: ok ? '' : 'Additional Secure MCP Tunnel connections could not be synchronized. Check the connection status and try again.',
      connection,
      status,
      connections: tunnelConnections.list(),
      statuses: runtime.connections || []
    };
  }

  async function removeAdditionalTunnel(tunnelId) {
    if (tunnelId === currentDesktopSettings().tunnelId) return removeLauncherTunnel();
    const removed = tunnelConnections.remove(tunnelId);
    const runtime = serviceRuntime.isListening()
      ? await serviceRuntime.restartAdditionalTunnels()
      : { connections: [] };
    return {
      ...removed,
      ok: !runtime.error,
      ...(runtime.error ? { error: 'The tunnel configuration was removed, but its process could not be stopped. Stop Rel.AI and retry.' } : {}),
      connections: tunnelConnections.list(),
      statuses: runtime.connections || []
    };
  }

  async function removeLauncherTunnel() {
    const next = tunnelConnections.firstForPromotion();
    if (next) {
      const result = await updateDesktopSettings({ tunnelId: next.tunnelId }, { allowExistingTunnel: true, promotion: next.ticket });
      if (result.saved || result.ok) {
        tunnelConnections.setLauncherLabel(next.tunnelId, next.label);
        tunnelConnections.remove(next.tunnelId);
      }
      await serviceRuntime.restartAdditionalTunnels();
      return { ...result, removed: Boolean(result.saved || result.ok), connections: tunnelConnections.list(), statuses: additionalTunnelRuntime.snapshot().connections };
    }
    const previous = readGuiConfig();
    const previousCredential = tunnelCredentials.capture();
    try {
      connection.writeLaunchEnv({ REL_AI_MCP_PORT: String(previous.port), REL_AI_MCP_TOKEN: previous.token,
        REL_AI_MCP_TUNNEL_ID: '', REL_AI_MCP_LOCAL_ONLY: '1' }, { replace: true });
      connection.writeConnectionProfile({ host: '127.0.0.1', port: previous.port, tunnelId: '',
        tunnelProvider: 'openai-secure-mcp', configPath: configModule.getConfigPath() }, { replace: true });
      tunnelCredentials.clear();
      const status = await restartConnection({ settingsChanged: true });
      if (status?.serverRunning !== true || status?.tunnelStatus !== 'disabled') {
        throw new Error('The tunnel could not be disconnected. Previous connection settings will be restored.');
      }
    } catch (error) {
      options.saveLauncherConfig(previous);
      tunnelCredentials.restore(previousCredential);
      await restartConnection({ settingsChanged: true });
      throw error;
    }
    return { ok: true, removed: true, connections: tunnelConnections.list(), statuses: additionalTunnelRuntime.snapshot().connections };
  }

  async function setKeepAwake(enabled) {
    const result = await desktopLifecycle.setKeepAwake(enabled);
    desktopPower.setKeepAwakeEnabled(result?.status?.keepAwake === true);
    return result;
  }

  async function setAppPreferences(patch = {}) {
    const result = await desktopLifecycle.setPreferences(patch);
    if (result?.ok === false) return result;
    if (Object.hasOwn(patch, 'reducedBackgroundWork')) {
      serviceProcessClient.updateContext({ reducedBackgroundWork: result.status?.reducedBackgroundWork === true });
    }
    if (Object.hasOwn(patch, 'pulseEnabled')) {
      pulseWindowManager.setEnabled(result.status?.pulseEnabled !== false);
    }
    if (Object.hasOwn(patch, 'themePreference')) {
      dashboardWindowManager.setThemePreference(result.status?.themePreference);
      pulseWindowManager.setThemePreference(result.status?.themePreference);
    }
    if (patch.autoDownloadUpdates === true && appUpdater?.getStatus()?.state === 'available') {
      void downloadApplicationUpdate();
    }
    if (Object.hasOwn(patch, 'updateChannel')) {
      void checkApplicationUpdates();
    }
    return result;
  }

  function getRecoveryConfig() {
    const settings = currentDesktopSettings();
    return {
      ok: true,
      port: settings.port,
      tunnelId: settings.tunnelId,
      tunnelApiKeyConfigured: settings.tunnelApiKeyConfigured
    };
  }

  function openRecoverySetup() {
    if (pendingLogout) throw new Error('Finish logout with Retry logout, or quit Rel.AI.');
    startupSplash.hide();
    setupWindowManager.create({ recovery: true });
    return { ok: true };
  }

  function hasConfiguredDesktop() {
    // Existing connection configuration is enough to open the local dashboard,
    // where an unavailable primary key can be repaired without disabling peers.
    return hasExistingConfig();
  }

  function focusActiveWindow() {
    if (installedLogoutPending()) return;
    if (dashboardWindowManager.getWindow() && serviceRuntime.isListening()) {
      void openRunningDashboard().catch(() => {}); // The common open path already reports and schedules recovery.
      return;
    }
    taskbarCompletionBadge.clear();
    const setupWindow = setupWindowManager.getWindow();
    if (setupWindow) {
      setupWindow.show();
      setupWindow.focus();
      return;
    }
    const isConfigured = hasConfiguredDesktop();
    if (!isConfigured) {
      setupWindowManager.create();
      return;
    }
    void openDashboardWindow().catch(error => showStartupProblem(formatError(error)));
  }

  function currentDashboardStatus() {
    return normalizeDesktopStatus({ ...currentStatus, buildStatus });
  }

  function pushStatus(statusOptions = {}) {
    const dashboardWindow = dashboardWindowManager.getWindow();
    if (statusOptions.dashboard !== false && dashboardWindow) {
      dashboardWindow.webContents.send('server:status', currentStatus);
    }
    desktopTray.update();
  }

  function setTaskActivityStatus(taskActivity) {
    currentStatus = normalizeDesktopStatus({ ...currentStatus, taskActivity });
    pulseWindowManager.update(currentStatus);
    void appUpdater?.resumeDeferredInstall?.();
  }

  function handleTunnelStatus(status) {
    const common = {
      tunnelStatus: status.state,
      tunnelId: status.tunnelId,
      tunnelHealthUrl: status.healthUrl || '',
      tunnelRecoveryMode: status.recoveryMode || '',
      tunnelHealth: status.tunnelHealth || null
    };
    if (status.state === 'running') {
      setStatus({ ...common, tunnelRetryAttempt: 0, tunnelNextRetryAt: null, error: '', errorCode: '' });
      tunnelRecoverySupervisor?.observe(status);
      return;
    }
    if (['starting', 'locally_ready', 'authenticating'].includes(status.state)) {
      setStatus({ ...common, error: '', errorCode: '' });
      return;
    }
    if (status.state === 'degraded') {
      setStatus({
        ...common,
        ...(status.recoveryMode === 'in_place' ? { tunnelRetryAttempt: 0, tunnelNextRetryAt: null } : {}),
        error: status.error,
        errorCode: status.errorCode || ERROR_CODES.TUNNEL_CONNECTION_INTERRUPTED
      });
      tunnelRecoverySupervisor?.observe(status);
      return;
    }
    if (status.state === 'failed') {
      const recovery = tunnelRecoverySupervisor?.observe(status);
      if (!recovery?.scheduled && !recovery?.inFlight) {
        setStatus({
          ...common,
          tunnelRetryAttempt: 0,
          tunnelNextRetryAt: null,
          error: status.error,
          errorCode: status.errorCode || ERROR_CODES.SECURE_TUNNEL_FAILED
        });
      }
      return;
    }
    if (status.state === 'stopped') {
      setStatus({ ...common, error: '', errorCode: '' });
      tunnelRecoverySupervisor?.observe(status);
    }
  }

  function combinedUpdateStatus(baseStatus = appUpdater?.getStatus()) {
    return { ...(baseStatus || {}), supportPolicy: updateSupportPolicy?.getStatus() || null };
  }

  function combineUpdateActionResult(result) {
    if (!result || typeof result !== 'object') return result;
    return { ...result, status: combinedUpdateStatus(result.status) };
  }

  async function checkApplicationUpdates() {
    return combineUpdateActionResult(await appUpdater?.checkForUpdates());
  }

  async function downloadApplicationUpdate() {
    return combineUpdateActionResult(await appUpdater?.downloadUpdate());
  }

  async function installApplicationUpdate(options = {}) {
    return combineUpdateActionResult(await appUpdater?.installUpdate(options));
  }

  async function closeForManualMacUpdate() {
    isQuitting = true;
    const shutdown = await shutdownCoordinator.prepare('update');
    if (shutdown?.clean === false) {
      await recoverApplicationUpdate();
      throw new Error('Rel.AI could not shut down safely. Review connection errors and retry before replacing the application.');
    }
    app.exit(0);
  }

  async function prepareApplicationUpdate() {
    updateInstallPrepared = false;
    const taskBlock = taskActivityBlockReason(desktopPower.getStatus(), 'installing the update');
    if (taskBlock) throw new Error(taskBlock);
    if (process.platform === 'win32') {
      const marker = await createUpdateInstallMarker(app, { targetVersion: appUpdater?.getStatus()?.availableVersion });
      const helper = await launchUpdateStatusHelper(app, { markerPath: marker.path });
      if (!helper.ok) {
        runtimeLogs.append(helper.error || 'Update status window could not be opened.', {
          level: 'warning',
          source: 'updater',
          code: 'update_status_helper_failed'
        });
      }
      await markUpdateInstallPhase(app, 'stopping');
    }
    const stopped = await stopServer({ silent: true, preserveDashboard: true });
    if (stopped?.cleanup?.clean === false) {
      throw new Error('Rel.AI could not stop its local runtime cleanly for the update.');
    }
    await runtimeLogs.flush();
    updateInstallPrepared = true;
  }

  async function commitApplicationUpdate() {
    if (!updateInstallPrepared) throw new Error('Rel.AI update preparation did not complete.');
    // Close the app first so the installer never fights locked files or visible
    // windows: shut down windows, tray, and background work, record a clean
    // exit, then let electron-updater quit + relaunch into the installer.
    if (process.platform === 'win32') await markUpdateInstallPhase(app, 'closing');
    isQuitting = true;
    const shutdown = await shutdownCoordinator.prepare('update');
    if (shutdown?.clean !== true) {
      allowUpdaterQuit = false;
      const error = new Error('Rel.AI could not confirm a clean final shutdown. The update was not installed; review shutdown diagnostics before retrying.');
      error.code = 'UPDATE_SHUTDOWN_UNCLEAN';
      error.shutdown = shutdown;
      throw error;
    }
    allowUpdaterQuit = true;
  }

  async function recoverApplicationUpdate(_error, { launchUncertain = false } = {}) {
    // Revoke the shutdown allowance before yielding: electron-updater can emit an
    // error just before its already-queued app.quit() callback runs.
    allowUpdaterQuit = false;
    isQuitting = false;
    updateInstallPrepared = false;
    shutdownCoordinator.reset();
    if (process.platform === 'win32') {
      await markUpdateInstallPhase(app, 'failed', {
        message: launchUncertain
          ? 'The installer outcome is uncertain. Verify that it has finished before reopening Rel.AI.'
          : 'The update could not be completed. Rel.AI recovered the current version.'
      }).catch(() => {});
    }
    desktopTray.setup();
    if (launchUncertain) {
      setStatus({ error: 'The installer outcome is uncertain. Local work remains paused; quit Rel.AI and verify that the installer has finished before reopening.', errorCode: ERROR_CODES.UPDATE_FAILED });
      showStartupProblem('Update could not be verified. Check diagnostics.', true);
      return;
    }
    await resumeDesktopAfterShutdown();
  }

  async function resumeDesktopAfterShutdown() {
    appUpdater.start({ preserveState: true });
    updateSupportPolicy.start();
    desktopPower.start();
    pulseWindowManager.start();
    pulseWindowManager.update(currentStatus);
    await Promise.all([
      writeControllerRuntimeMarker(app),
      desktopLifecycle.resumeAfterShutdown()
    ]);
    if (!serviceRuntime.isListening()) await startServer();
    if (!serviceRuntime.isListening()) {
      showStartupProblem('Restoring the local service automatically…');
      scheduleStartupRetry();
      return;
    }
    await showDashboardWindow('', { forceReload: true }).catch(() => {
      showStartupProblem('Dashboard unavailable. Retrying automatically…');
      scheduleStartupRetry();
    });
  }

  function updateRuntimeAccess() {
    if (appUpdater?.getStatus()?.installLaunchUncertain === true) {
      return { blocked: true, errorCode: ERROR_CODES.UPDATE_BUSY,
        message: 'The installer outcome is uncertain. Verify that it has finished before reopening Rel.AI.' };
    }
    if (appUpdater?.getStatus()?.state === 'installing') {
      return {
        blocked: true,
        errorCode: ERROR_CODES.UPDATE_BUSY,
        message: 'Rel.AI is installing an update. New local work is paused until the app restarts.'
      };
    }
    const policy = updateSupportPolicy?.getStatus();
    if (policy?.requiresUpdate !== true) return { blocked: false, errorCode: '', message: '' };
    const minimum = policy.minimumSupportedVersion
      ? ` v${policy.minimumSupportedVersion} or newer`
      : ' a supported version';
    return {
      blocked: true,
      errorCode: ERROR_CODES.UPDATE_REQUIRED,
      message: policy.message || `This Rel.AI MCP version is no longer supported. Update to${minimum} before MCP work can continue.`
    };
  }

  function pushUpdateStatus(status) {
    const merged = combinedUpdateStatus(status);
    desktopNotifications.handleUpdateStatus(merged);
    dashboardWindowManager.getWindow()?.webContents.send('desktop:update-status', merged);
    desktopTray.update();
    syncServiceContext();
  }

  function setStatus(next, statusOptions = {}) {
    const previous = currentStatus;
    currentStatus = normalizeDesktopStatus({ ...currentStatus, ...next });
    pulseWindowManager.update(currentStatus);
    desktopNotifications.handleDesktopStatusChange(previous, currentStatus);
    runtimeLogs.recordStatusTransition(previous, currentStatus);
    syncServiceContext();
    pushStatus(statusOptions);
  }

  function replaceCurrentStatus(next, statusOptions = {}) {
    const previous = currentStatus;
    currentStatus = normalizeDesktopStatus(next);
    pulseWindowManager.update(currentStatus);
    if (!statusOptions.silent) desktopNotifications.handleDesktopStatusChange(previous, currentStatus);
    runtimeLogs.recordStatusTransition(previous, currentStatus);
    syncServiceContext();
    if (!statusOptions.silent) pushStatus();
    else desktopTray.update();
  }

  function publicConnectionLog(source, value, logOptions = {}) {
    const payload = value && typeof value === 'object' ? value : { message: value };
    runtimeLogs.append(payload.message, {
      ...payload,
      ...logOptions,
      source: payload.source || source
    });
  }

  function syncServiceContext() {
    // Logout can remove connection files before a later cleanup step fails.
    // Recovery stays local and must not reread partial state or wake the service.
    if (pendingLogout || installedActivationDrainPending) return false;
    // The updater publishes before Setup has saved a connection. Keep the
    // access policy current without admitting any leftover tunnel identities.
    const config = readGuiConfig({ allowUnconfigured: true });
    const additional = config && readAdditionalTunnelSettings(config.tunnelId);
    currentStatus = { ...currentStatus, additionalTunnelError: additional?.error || '' };
    const { taskActivity: _taskActivity, ...status } = currentStatus;
    const context = {
      status, runtimeAccess: updateRuntimeAccess(),
      tunnelConnections: config ? configuredGoalConnections(additional.connections, config.tunnelId) : []
    };
    const key = JSON.stringify(context);
    if (key === lastServiceContextKey) return false;
    lastServiceContextKey = key;
    serviceProcessClient.updateContext(context);
    return true;
  }

  function readAdditionalTunnelSettings(primary) {
    try {
      return { connections: tunnelConnections.list(), tunnelLabel: tunnelConnections.launcherLabel?.(primary) || 'Connection 1', error: '' };
    } catch {
      return { connections: [], tunnelLabel: 'Connection 1',
        error: 'Additional tunnel settings could not be read. The saved file was preserved; restore it before reconnecting those tunnels.' };
    }
  }

  function configuredGoalConnections(connections, primary = readGuiConfig().tunnelId) {
    const additional = connections || readAdditionalTunnelSettings(primary).connections;
    return [
      ...(primary ? [{ tunnelId: primary, label: readAdditionalTunnelSettings(primary).tunnelLabel, enabled: true }] : []),
      ...additional.filter(item => item.tunnelId !== primary)
    ].map(({ tunnelId, label, enabled }) => ({ tunnelId, label, enabled }));
  }

  function installedActivationPaused() {
    return new Error('The previous Windows runtime has not confirmed a clean shutdown. Connections remain paused.');
  }

  function installedLogoutPending() {
    return Boolean((activationExecPath || pendingLogout?.portable) && pendingLogout);
  }

  function assertInstalledLogoutFinished() {
    if (installedLogoutPending()) throw new Error('Finish logout with Retry logout, or quit Rel.AI.');
  }

  function assertInstallerSettled() {
    if (installedActivationDrainPending) throw installedActivationPaused();
    if (appUpdater?.getStatus()?.installLaunchUncertain === true) {
      throw new Error('The installer outcome is uncertain. Verify that it has finished before reopening Rel.AI.');
    }
  }

  function startServer() {
    if (installedActivationDrainPending) return Promise.reject(installedActivationPaused());
    assertInstallerSettled();
    if (pendingLogout) throw new Error('Finish logout with Retry logout, or quit Rel.AI. Connections remain paused.');
    syncServiceContext();
    return serviceRuntime.startServer();
  }

  function restartConnection({ settingsChanged = false } = {}) {
    assertInstallerSettled();
    if (pendingLogout) return logoutApplication({ clearData: pendingLogout.clearData });
    if (settingsChanged) tunnelRecoverySupervisor?.cancel();
    const primary = settingsChanged
      ? serviceRuntime.restartConnection({ afterPending: true })
      : tunnelRecoverySupervisor?.retryNow() || serviceRuntime.restartConnection();
    return Promise.resolve(primary).then(async status => {
      if (settingsChanged) tunnelRecoverySupervisor?.observe(status);
      if (status?.serverRunning && serviceRuntime.isListening()) await serviceRuntime.restartAdditionalTunnels();
      return currentStatus;
    });
  }

  function stopServer(stopOptions = {}) {
    cancelStartupRetry();
    tunnelRecoverySupervisor?.cancel();
    return serviceRuntime.stopServer(stopOptions);
  }

  async function buildDashboardConnection() {
    if (installedActivationDrainPending) throw installedActivationPaused();
    assertInstalledLogoutFinished();
    const connection = await serviceRuntime.buildDashboardConnection();
    const url = new URL(connection.url);
    url.searchParams.set('theme', desktopLifecycle.getStatus().themePreference || 'system');
    return { ...connection, url: url.href };
  }

  async function showDashboardWindow(routeHash = '', windowOptions = {}) {
    await dashboardWindowManager.open(routeHash, windowOptions);
    startupSplash.hide();
    taskbarCompletionBadge.clear();
  }

  async function openDashboardWindow(routeHash = '', windowOptions = {}) {
    if (installedLogoutPending()) return { ok: false, reason: 'logout-pending' };
    if (installedActivationDrainPending) return { ok: false, reason: 'activation-drain-unconfirmed' };
    const isConfigured = hasConfiguredDesktop();
    if (!isConfigured) {
      setupWindowManager.create();
      return { ok: false, reason: 'unconfigured' };
    }
    if (!serviceRuntime.isListening()) {
      const status = await launchConfiguredDesktop({ routeHash });
      return { ok: status?.serverRunning === true };
    }
    return openRunningDashboard(routeHash, windowOptions);
  }

  async function openRunningDashboard(routeHash = '', windowOptions = {}) {
    try {
      await showDashboardWindow(routeHash, windowOptions);
      return { ok: true };
    } catch (error) {
      setStatus(desktopStatusFailure(
        ERROR_CODES.DASHBOARD_UNAVAILABLE,
        `Dashboard failed to open: ${formatError(error)}`
      ));
      showStartupProblem('Dashboard unavailable. Retrying automatically…');
      scheduleStartupRetry();
      throw error;
    }
  }

  function openDashboardSettings() {
    return openDashboardWindow('#settings');
  }

  function openDashboardDiagnostics() {
    return openDashboardWindow('#diagnostics');
  }

  function routeInitialWindow(lifecycleStatus = {}, reportInitialView) {
    const hasConfig = hasConfiguredDesktop();
    if (hasConfig) {
      if (lifecycleStatus.updated === true && lifecycleStatus.previousVersion) {
        runtimeLogs.append(`Rel.AI MCP updated from ${lifecycleStatus.previousVersion} to ${lifecycleStatus.currentVersion}. Existing connection restored.`, { source: 'desktop-lifecycle' });
      }
      reportInitialView?.('configured');
      void launchConfiguredDesktop({ background: lifecycleStatus.openedAtLogin === true && lifecycleStatus.firstLaunch !== true });
      return { mode: 'configured', hasConfig: true };
    }
    if (isManualUpdateInstall({ lifecycleStatus, hasConfig })) {
      const previousVersion = String(lifecycleStatus.previousVersion || '');
      const currentVersion = String(lifecycleStatus.currentVersion || app.getVersion() || '');
      runtimeLogs.append(`Rel.AI MCP full-installer update detected${previousVersion ? ` from ${previousVersion}` : ''}${currentVersion ? ` to ${currentVersion}` : ''}. Previous connection was not found, showing update reconnect instead of a fresh install.`, {
        level: 'warning',
        source: 'desktop-lifecycle'
      });
      startupSplash.hide();
      reportInitialView?.('update');
      setupWindowManager.create({ update: true, previousVersion, currentVersion });
      return { mode: 'update', hasConfig: false };
    }
    startupSplash.hide();
    reportInitialView?.('normal-loading');
    setupWindowManager.create(reportInitialView ? { reportInitialView } : undefined);
    return { mode: 'fresh', hasConfig: false };
  }

  function cancelStartupRetry() {
    if (startupRetryTimer) clearTimeout(startupRetryTimer);
    startupRetryTimer = null;
  }

  function showStartupProblem(message, blocked = false, background = false) {
    if (background || isQuitting || setupWindowManager.getWindow() || dashboardWindowManager.getWindow()?.isVisible?.()) return;
    try {
      startupSplash.show();
      startupSplash.update(message, { blocked, phase: blocked ? 'working' : 'recovering' });
    } catch (error) {
      runtimeLogs.append(`Startup splash unavailable: ${formatError(error)}`, { level: 'warning', source: 'startup-splash' });
    }
  }

  function scheduleStartupRetry(options = {}) {
    if (startupRetryTimer || isQuitting || pendingLogout || installedActivationDrainPending || appUpdater?.getStatus()?.state === 'installing') return;
    const delayMs = Math.min(60_000, 2_000 * 2 ** Math.min(startupRetryAttempt++, 5));
    runtimeLogs.append('Local desktop startup retry scheduled.', {
      level: 'warning',
      source: 'desktop-lifecycle',
      details: { retryInMs: delayMs }
    });
    startupRetryTimer = setTimeout(() => {
      startupRetryTimer = null;
      void launchConfiguredDesktop({ ...options, autoRetry: true });
    }, delayMs);
    startupRetryTimer.unref?.();
  }

  async function launchConfiguredDesktop(launchOptions = {}) {
    if (installedActivationDrainPending || installedLogoutPending()) return currentStatus;
    if (launchOptions.restart) {
      const restartBlock = taskActivityBlockReason(desktopPower.getStatus(), 'restarting the connection');
      if (restartBlock) throw new Error(restartBlock);
    }
    try {
      cancelStartupRetry();
      const stageStarted = performance.now();
      if (!launchOptions.background && !launchOptions.firstRun && !setupWindowManager.getWindow()) {
        try {
          startupSplash.show();
          startupSplash.update('Starting local service…');
        } catch (error) {
          startupSplash.hide();
          runtimeLogs.append(`Startup splash unavailable: ${formatError(error)}`, { level: 'warning', source: 'startup-splash' });
        }
      }
      if (launchOptions.restart) await stopServer({ silent: true, preserveDashboard: true });
      const pendingStart = startServer();
      const status = launchOptions.background
        ? await pendingStart
        : await serviceRuntime.waitUntilListening(0);
      if (!serviceRuntime.isListening()) {
        const needsSettings = currentStatus.errorCode === ERROR_CODES.CONFIGURATION_INVALID;
        const installerUncertain = appUpdater?.getStatus()?.installLaunchUncertain === true;
        if (needsSettings || installerUncertain || pendingLogout) {
          const message = needsSettings ? 'Connection settings need attention.'
            : pendingLogout ? 'Logout needs attention. See diagnostics.'
              : 'Update could not be verified. Check diagnostics.';
          showStartupProblem(message, needsSettings, launchOptions.background);
        } else {
          showStartupProblem('Local service unavailable. Retrying automatically…', false, launchOptions.background);
          scheduleStartupRetry({ background: launchOptions.background === true, routeHash: launchOptions.routeHash });
        }
        return status;
      }
      const localReadyMs = Math.round(performance.now() - stageStarted);
      if (!launchOptions.background) {
        if (launchOptions.firstRun) {
          try { await serviceProcessClient.markOnboardingHandoff(); }
          catch (error) {
            // The handoff records UI metadata, not local service health. A late
            // acknowledgment must not turn a listening service into a failure.
            runtimeLogs.append(`Onboarding handoff could not be confirmed: ${formatError(error)}`, {
              level: 'warning', source: 'desktop-lifecycle'
            });
          }
        }
        startupSplash.update('Opening dashboard…');
        await showDashboardWindow(launchOptions.routeHash || '');
      }
      runtimeLogs.append('Desktop startup stages completed.', { source: 'desktop-performance', details: {
        localReadyMs, dashboardOpenMs: Math.round(performance.now() - stageStarted) - localReadyMs,
        totalMs: Math.round(performance.now() - stageStarted), background: launchOptions.background === true
      } });
      startupRetryAttempt = 0;
      return currentStatus;
    } catch (error) {
      const needsSettings = currentStatus.errorCode === ERROR_CODES.CONFIGURATION_INVALID;
      const installerUncertain = appUpdater?.getStatus()?.installLaunchUncertain === true;
      if (needsSettings || installerUncertain || pendingLogout) {
        const message = needsSettings ? 'Connection settings need attention.'
          : pendingLogout ? 'Logout needs attention. See diagnostics.'
            : 'Update could not be verified. Check diagnostics.';
        showStartupProblem(message, needsSettings, launchOptions.background);
        return currentStatus;
      }
      const localRunning = serviceRuntime.isListening();
      if (currentStatus.errorCode !== ERROR_CODES.DASHBOARD_UNAVAILABLE) {
        setStatus(desktopStatusFailure(
          localRunning ? ERROR_CODES.DASHBOARD_UNAVAILABLE : ERROR_CODES.LOCAL_SERVICE_START_FAILED,
          error,
          localRunning ? { serverRunning: true } : { serverRunning: false, tunnelStatus: 'failed' }
        ));
      }
      showStartupProblem(localRunning ? 'Dashboard unavailable. Retrying automatically…' : 'Rel.AI could not start. Retrying automatically…', false, launchOptions.background);
      scheduleStartupRetry({ background: launchOptions.background === true, routeHash: launchOptions.routeHash });
      return currentStatus;
    }
  }

  async function relaunchApplication() {
    assertInstallerSettled();
    if (pendingLogout) throw new Error('Finish logout with Retry logout, or quit Rel.AI.');
    const restartBlock = taskActivityBlockReason(desktopPower.getStatus(), 'restarting Rel.AI');
    if (restartBlock) throw new Error(restartBlock);
    const launcher = recheckInstalledActivation();
    if (!launcher) {
      // Older/portable/non-Windows Electron uses its original relaunch
      // contract. Some POSIX refusals occur after spawning the helper.
      isQuitting = true;
      const shutdown = await shutdownCoordinator.prepare('relaunch');
      app.relaunch();
      app.exit(0);
      return { ok: true, clean: shutdown.clean !== false };
    }
    if (isQuitting || appUpdater?.getStatus()?.state === 'installing') {
      throw new Error('Rel.AI is already shutting down.');
    }
    const extracted = launcher.kind === 'portable';
    const args = extracted ? null : installedWindowsRelaunchArgs(process.argv);
    installedActivationDrainPending = true;
    isQuitting = true;
    let shutdown;
    try {
      shutdown = await shutdownCoordinator.prepare('relaunch');
      if (shutdown?.clean !== true) throw installedActivationPaused();
      if (extracted) {
        // The wrapper's ExecWait must not finish between Main generations.
        // No app.relaunch() into a temporary directory, no detached restart.
        if (shutdown.serviceResult?.cleanup?.clean !== true) throw installedActivationPaused();
        if (await launcher.close('restart') !== true) throw installedActivationPaused();
      } else if (app.relaunch({ execPath: recheckInstalledActivation(), args }) !== true) {
        throw new Error('Rel.AI could not schedule its restart.');
      }
    } catch (cause) {
      isQuitting = false;
      if (!extracted && shutdown?.clean === true) {
        installedActivationDrainPending = false;
        shutdownCoordinator.reset();
        desktopTray.setup();
        try {
          await resumeDesktopAfterShutdown();
        } catch (recoveryError) {
          showStartupProblem('Restart failed and the local service could not resume. See diagnostics.', true);
          throw new AggregateError([cause, recoveryError], 'Rel.AI could not restart or restore the current session.', { cause: recoveryError });
        }
      } else {
        // Keep the original unconfirmed result. A retry must not infer
        // a clean drain after the previous child handle was invalidated.
        desktopTray.setup();
        showStartupProblem('Restart stopped before a clean shutdown. Connections remain paused.', true);
      }
      throw cause;
    }
    app.exit(extracted ? 118 : 0);
    return { ok: true, clean: true };
  }

  async function logoutApplication({ clearData = false } = {}) {
    assertInstallerSettled();
    if (isQuitting && pendingLogout) throw new Error('Logout is already in progress.');
    const action = clearData ? 'logging out and clearing local data' : 'logging out';
    const block = taskActivityBlockReason(desktopPower.getStatus(), action);
    if (block) throw new Error(block);

    const launcher = recheckInstalledActivation();
    if (launcher && (isQuitting || appUpdater?.getStatus()?.state === 'installing')) {
      throw new Error('Rel.AI is already shutting down.');
    }
    const extracted = launcher?.kind === 'portable';
    const launcherArgs = launcher && !extracted ? installedWindowsRelaunchArgs(process.argv, true) : null;
    if (pendingLogout) clearData = pendingLogout.clearData;
    const clearPlan = pendingLogout?.clearPlan || (clearData ? desktopLocalData.prepareClearAll() : null);
    if (clearPlan?.ok === false) throw new Error(clearPlan.error || 'Rel.AI local data cannot be cleared safely.');
    const disableLaunchAtLogin = () => {
      if (clearData && desktopLifecycle.getStatus().launchAtLogin?.enabled === true) {
        const launchResult = desktopLifecycle.setLaunchAtLogin(false);
        if (launchResult?.ok === false) throw new Error(launchResult.error || 'Launch at sign-in could not be disabled before clearing local data.');
      }
    };
    if (!launcher) disableLaunchAtLogin();

    const cleanupComplete = launcher && pendingLogout?.cleanupComplete === true;
    pendingLogout = launcher ? { clearData, clearPlan, cleanupComplete } : { clearData, clearPlan };
    if (extracted) pendingLogout.portable = true;
    if (launcher) installedActivationDrainPending = true;
    // Only a local cleanup refusal can be retried for this portable
    // generation. A failed terminal request consumes the original actor.
    let mayRetry = !extracted;
    isQuitting = true;
    let shutdown;
    try {
      shutdown = await shutdownCoordinator.prepare(clearData ? 'logout_clear_data' : 'logout');
      if (shutdown?.clean !== true) throw new Error('Shutdown could not confirm that local work stopped safely. No saved data was cleared.');
      // Do not clear anything if activation was lost during the drain.
      if (launcher) recheckInstalledActivation();
      if (extracted && (shutdown.serviceResult?.cleanup?.clean !== true || await launcher.isCurrent() !== true)) {
        throw installedActivationPaused();
      }
      if (!cleanupComplete) {
        mayRetry = true;
        if (launcher) disableLaunchAtLogin();
        if (clearData) {
          const cleared = await desktopLocalData.clearAll(clearPlan);
          if (!cleared?.ok) throw new Error(cleared?.error || 'Rel.AI local data could not be cleared.');
        } else {
          await tunnelCredentials.clear();
          await tunnelConnections.clear();
          const cleared = await connection.clearConnectionState();
          if (cleared?.ok !== true) throw new Error(cleared?.error || 'Some saved connection data could not be cleared. Try again.');
        }
        // Retry only the failed scheduling step after this exact cleanup.
        if (launcher) pendingLogout.cleanupComplete = true;
      }
      if (extracted) {
        mayRetry = false;
        if (await launcher.close('logout') !== true) throw installedActivationPaused();
        app.exit(119);
      } else {
        const cleanArgs = process.argv.slice(1).filter(arg => arg !== '--background' && arg !== '--hidden');
        const scheduled = launcher
          ? app.relaunch({ execPath: recheckInstalledActivation(), args: launcherArgs })
          : app.relaunch({ args: cleanArgs });
        if (launcher && scheduled !== true) throw new Error('Rel.AI could not schedule its post-logout restart.');
        app.exit(0);
      }
      pendingLogout = null;
      return { ok: true, clearData, clean: true };
    } catch (cause) {
      const recovery = mayRetry ? 'Use Retry logout, or quit Rel.AI.' : 'Quit Rel.AI before reopening the portable app.';
      const error = new Error(`Logout did not finish. ${cause?.message || cause} ${recovery} Connections remain paused.`, { cause });
      isQuitting = false;
      if (!launcher || (mayRetry && shutdown?.clean === true)) {
        if (launcher) installedActivationDrainPending = false;
        shutdownCoordinator.reset();
      }
      desktopTray.setup();
      setStatus({
        error: error.message,
        errorCode: shutdown?.clean !== true ? 'logout_shutdown_failed' : clearData ? 'local_data_clear_failed' : 'connection_state_clear_failed',
        logoutPending: true
      });
      showStartupProblem('Logout could not finish. See diagnostics.', true);
      throw error;
    }
  }

  async function quitApplication() {
    allowUpdaterQuit = false;
    isQuitting = true;
    await shutdownCoordinator.prepare('quit');
    app.exit(0);
  }

  async function completeApplicationUpdate(marker) {
    if (process.platform !== 'win32' || !marker) return { ok: true, skipped: true };
    const { targetVersion, timing } = await completeUpdateInstallMarker(app, marker);
    const version = (targetVersion ?? marker.targetVersion) || app.getVersion();
    runtimeLogs.append(`Application update ${version || 'completed'} finished in ${Math.round(timing.totalMs / 100) / 10}s.`, {
      source: 'updater',
      details: { targetVersion: version, updateTiming: timing }
    });
    desktopNotifications.show('applicationUpdates', {
      title: 'Rel.AI MCP updated',
      body: version ? `Updated successfully to v${version}.` : 'The application update completed successfully.'
    }, { version });
    await runtimeLogs.flush();
    const cleanupTimer = setTimeout(() => {
      void clearUpdateInstallMarker(app).catch(() => {});
    }, 5_000);
    cleanupTimer.unref?.();
    return { ok: true, timing };
  }

  return Object.freeze({ start, completeApplicationUpdate, openDashboardWindow });
}

function requireDesktopDependencies(options) {
  const required = [
    'app',
    'BrowserWindow',
    'WebContentsView',
    'ipcMain',
    'Tray',
    'Menu',
    'clipboard',
    'shell',
    'nativeImage',
    'powerMonitor',
    'powerSaveBlocker',
    'Notification',
    'dialog',
    'screen',
    'protocol',
    'session',
    'safeStorage',
    'utilityProcess',
    'autoUpdater',
    'saveLauncherConfig'
  ];
  for (const name of required) {
    if (options[name] == null) throw new TypeError(`Desktop host requires ${name}.`);
  }
}

function formatError(error) {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}

export { createDesktopHost };

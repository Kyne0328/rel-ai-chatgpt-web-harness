

function createDesktopTray(deps) {
  const {
    Tray, Menu, nativeImage, clipboard, iconPath, getStatus,
    platform = process.platform,
    openDashboard, focusPrimaryWindow, openDiagnostics, openSettings,
    startServer, stopServer, getUpdateStatus = () => null,
    checkForUpdates, downloadUpdate, installUpdate,
    retryLogout, canRetryLogout = () => false,
    quit, onError = () => {}
  } = deps;
  let tray = null;

  function setup() {
    if (tray) return tray;
    const raw = nativeImage.createFromPath(iconPath);
    if (raw.isEmpty()) {
      onError(new Error(`Tray icon could not be loaded: ${iconPath}`));
      return null;
    }
    const image = raw.resize({ width: 32, height: 32 });
    if (image.isEmpty()) {
      onError(new Error(`Tray icon could not be prepared: ${iconPath}`));
      return null;
    }
    try {
      tray = new Tray(image);
      tray.setToolTip('Rel.AI MCP');
      tray.on(platform === 'linux' ? 'click' : 'double-click', focusPrimaryWindow);
      if (platform === 'win32') tray.on('balloon-click', focusPrimaryWindow);
      update();
      return tray;
    } catch (error) {
      tray?.destroy?.();
      tray = null;
      onError(error);
      return null;
    }
  }

  function update() {
    if (!tray) return false;
    const status = getStatus();
    const updateInstalling = getUpdateStatus()?.state === 'installing';
    const logoutPending = typeof retryLogout === 'function' && status.logoutPending === true;
    const logoutRetryReady = logoutPending && canRetryLogout();
    const menu = Menu.buildFromTemplate([
      { label: status.serverRunning ? 'Rel.AI: running' : 'Rel.AI: stopped', enabled: false },
      { label: `Connection: ${status.tunnelStatus || 'stopped'}`, enabled: false },
      { type: 'separator' },
      { label: 'Open Dashboard', enabled: !logoutPending, click: () => void openDashboard().catch(onError) },
      {
        label: 'Copy local MCP address',
        enabled: Boolean(status.localMcpUrl) && !updateInstalling,
        click: () => { if (status.localMcpUrl) clipboard.writeText(status.localMcpUrl); }
      },
      {
        label: logoutPending ? (logoutRetryReady ? 'Retry logout' : 'Logout paused') : status.serverRunning ? 'Stop Rel.AI' : 'Start Rel.AI',
        enabled: !updateInstalling && (!logoutPending || logoutRetryReady),
        click: () => logoutPending
          ? (logoutRetryReady ? void Promise.resolve().then(retryLogout).catch(onError) : undefined)
          : status.serverRunning
            ? void Promise.resolve(stopServer()).catch(onError)
            : void startServer().catch(onError)
      },
      { type: 'separator' },
      updateMenuItem(),
      { label: 'Troubleshooting', enabled: !updateInstalling, click: () => void openDiagnostics().catch(onError) },
      { label: 'Settings', enabled: !updateInstalling, click: () => void openSettings().catch(onError) },
      { type: 'separator' },
      { label: 'Quit Rel.AI MCP', enabled: !updateInstalling, click: quit }
    ]);
    tray.setContextMenu(menu);
    return true;
  }

  function updateMenuItem() {
    const status = getUpdateStatus() || {};
    const version = status.availableVersion ? ` v${status.availableVersion}` : '';
    if (status.state === 'checking') return { label: 'Checking for updates…', enabled: false };
    if (status.state === 'downloading') return { label: `Downloading update… ${Math.round(status.progress?.percent || 0)}%`, enabled: false };
    if (status.state === 'installing') return { label: 'Installing update…', enabled: false };
    if (status.state === 'downloaded') {
      const label = status.installMode === 'open_dmg' ? `Open update DMG${version}` : `Install update${version}`;
      return { label, click: () => runUpdateAction(installUpdate) };
    }
    if (status.state === 'available') return { label: `Download update${version}`, click: () => runUpdateAction(downloadUpdate) };
    if (status.state === 'unsupported') return { label: 'Updates require the installed app', enabled: false };
    return { label: 'Check for updates', click: () => runUpdateAction(checkForUpdates) };
  }

  function runUpdateAction(action) {
    if (typeof action !== 'function') return;
    Promise.resolve(action()).then(result => {
      if (result?.ok === false) return openSettings().catch(onError);
      update();
    }).catch(onError);
  }

  function showBalloon(content = {}) {
    if (platform !== 'win32' || !tray || typeof tray.displayBalloon !== 'function') return false;
    const title = String(content.title || '').trim();
    const body = String(content.body || '').trim();
    if (!title) return false;
    try {
      tray.displayBalloon({
        title,
        content: body,
        iconType: content.category === 'errors' ? 'error' : 'info',
        noSound: content.silent === true,
        respectQuietTime: true
      });
      return true;
    } catch (error) {
      onError(error);
      return false;
    }
  }

  function destroy() {
    if (!tray) return false;
    const current = tray;
    tray = null;
    try {
      current.destroy?.();
      return true;
    } catch (error) {
      onError(error);
      return false;
    }
  }

  return { setup, update, showBalloon, destroy, isAvailable: () => Boolean(tray) };
}

export { createDesktopTray };

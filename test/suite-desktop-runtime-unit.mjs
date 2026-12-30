// Consolidated desktop runtime coverage.
// Pure and self-contained checks share one process; tests requiring process/global isolation remain standalone.
// Add related regression checks here instead of creating another one-off test file.

// Formerly desktop-lifecycle-unit.mjs
async function case_desktop_lifecycle_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("../electron/desktop-lifecycle.js");
    const { createDesktopLifecycleManager, detectStartupSupport, installedWindowsActivationPath } = __m4;
  
  const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-lifecycle-'));
  const manifest = JSON.parse(fs.readFileSync(new URL('../release-manifest.json', import.meta.url), 'utf8'));
  const revision = [manifest.protocolVersion, manifest.toolSurfaceVersion, manifest.toolCount,
    manifest.manifestHash, manifest.schemaVersion].join(':');
  let loginEnabled = false;
  let loginSettings = null;
  let loginReadSettings = null;
  let clock = 0;
  const logs = [];
  const app = {
    isPackaged: true,
    getVersion: () => manifest.applicationVersion,
    getPath: () => stateDir,
    getLoginItemSettings: settings => {
      loginReadSettings = settings ? { ...settings, args: [...(settings.args || [])] } : settings;
      return { openAtLogin: loginEnabled };
    },
    setLoginItemSettings: settings => {
      loginSettings = { ...settings };
      loginEnabled = settings.openAtLogin === true;
    }
  };
  const now = () => new Date(Date.parse('2026-07-25T06:00:00.000Z') + (clock++ * 1000)).toISOString();
  
  assert.equal(detectStartupSupport({ app, platform: 'win32', env: {} }).supported, true);
  assert.match(detectStartupSupport({ app: { ...app, isPackaged: false }, platform: 'win32', env: {} }).reason, /installed Windows app/);
  assert.match(detectStartupSupport({ app, platform: 'win32', env: { PORTABLE_EXECUTABLE_DIR: 'C:\\RelAI' } }).reason, /Portable builds/);
  
  const first = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, now, onLog: (message, options) => logs.push({ message, options }) });
  const firstStatus = await first.start();
  assert.equal(firstStatus.firstLaunch, true);
  assert.equal(firstStatus.updated, false);
  assert.equal(firstStatus.connectorRefreshRequired, false);
  assert.equal(firstStatus.connectorRevision, revision);
  assert.equal(firstStatus.recoveredAfterUncleanShutdown, false);
  assert.equal(firstStatus.launchCount, 1);
  assert.equal(firstStatus.launchAtLogin.supported, true);
  assert.equal(firstStatus.launchAtLogin.enabled, false);
  assert.equal(firstStatus.keepAwake, false);
  assert.equal(firstStatus.keepRunningOnClose, true, 'closing the dashboard must keep tray mode by default');
  assert.equal(firstStatus.pulseEnabled, true, 'ambient Pulse status must be enabled by default');
  assert.equal(firstStatus.themePreference, 'system', 'Pulse follows system appearance until the dashboard theme is explicitly selected');
  assert.equal(firstStatus.autoDownloadUpdates, true, 'verified update downloads must be automatic by default');
  assert.equal(firstStatus.updateChannel, 'stable', 'stable releases must remain the default update channel');
  assert.equal(firstStatus.reducedBackgroundWork, false, 'normal background preparation must remain the default');
  assert.equal(first.setLaunchAtLogin(true).ok, true);
  assert.equal(first.getStatus().launchAtLogin.enabled, true);
  assert.deepEqual(loginReadSettings, { path: process.execPath, args: ['--background'] }, 'login-item readback must identify the same executable and background args used during registration');
  assert.deepEqual(loginSettings, {
    openAtLogin: true,
    openAsHidden: true,
    path: process.execPath,
    args: ['--background']
  });
  {
    const root = 'C:\\Installed\\Rel.AI MCP';
    const resourcesPath = path.win32.join(root, 'resources');
    const execPath = path.win32.join(root, 'Rel.AI MCP Electron.exe');
    const launcher = path.win32.join(root, 'Rel.AI MCP.exe');
    const bootApp = { ...app, getAppPath: () => path.win32.join(resourcesPath, 'app.asar') };
    let launcherMissing = false;
    let redirected = false;
    const files = {
      lstatSync(entry) {
        if (entry === launcher && launcherMissing) throw new Error('fixture absent');
        return { isFile: () => true, nlink: 1 };
      },
      realpathSync: { native: entry => redirected && entry === launcher ? 'C:\\Unrelated\\Rel.AI MCP.exe' : entry }
    };
    const options = { app: bootApp, env: {}, platform: 'win32', execPath, resourcesPath, files };
    assert.equal(installedWindowsActivationPath(options), launcher);
    assert.equal(installedWindowsActivationPath({ ...options, platform: 'linux' }), null);
    assert.equal(installedWindowsActivationPath({ ...options, execPath: launcher }), null);
    assert.equal(installedWindowsActivationPath({ ...options, execPath: launcher, env: { PORTABLE_EXECUTABLE_FILE: 'portable.exe' } }), null);
    assert.throws(() => installedWindowsActivationPath({ ...options, env: { PORTABLE_EXECUTABLE_DIR: root } }), /launch entry is unavailable/);
    assert.throws(() => installedWindowsActivationPath({ ...options, resourcesPath: 'C:\\Unrelated' }), /launch entry is unavailable/);
    launcherMissing = true;
    assert.throws(() => installedWindowsActivationPath(options), /launch entry is unavailable/);
    launcherMissing = false;
    redirected = true;
    assert.throws(() => installedWindowsActivationPath(options), /launch entry is unavailable/);
    const registrar = await createDesktopLifecycleManager({
      ...options,
      execPath: launcher,
      verifyActivation: () => installedWindowsActivationPath(options)
    });
    assert.equal(registrar.setLaunchAtLogin(true).ok, false, 'an incomplete split cannot schedule a dead startup command');
    redirected = false;
    assert.equal(registrar.setLaunchAtLogin(true).ok, true);
    assert.deepEqual(loginReadSettings, { path: launcher, args: ['--background'] });
    assert.equal(loginSettings.path, launcher);
  }
  // Native registration is synchronous but the void setter can silently fail.
  {
    let readback = 'unchanged';
    const registrar = await createDesktopLifecycleManager({ app: { ...app,
      setLoginItemSettings() {},
      getLoginItemSettings() {
        if (readback === 'unavailable') throw new Error('fixture registry unavailable');
        return { openAtLogin: readback === 'unchanged' };
      }
    }, platform: 'win32', env: {} });
    const ignored = registrar.setLaunchAtLogin(false);
    assert.equal(ignored.ok, false, 'a still-enabled registration must block callers such as logout-and-clear');
    assert.equal(ignored.status.launchAtLogin.enabled, true);
    readback = 'unavailable';
    assert.equal(registrar.setLaunchAtLogin(false).errorCode, 'startup_setting_failed',
      'an unavailable readback is not proof of disabled startup');
    readback = 'disabled';
    assert.equal(registrar.setLaunchAtLogin(false).ok, true, 'retry succeeds once the requested state is confirmed');
  }
  assert.equal((await first.setKeepAwake(true)).status.keepAwake, true);
  const preferenceUpdate = await first.setPreferences({
    keepRunningOnClose: false,
    pulseEnabled: false,
    themePreference: 'dark',
    autoDownloadUpdates: false,
    updateChannel: 'beta',
    reducedBackgroundWork: true
  });
  assert.equal(preferenceUpdate.ok, true);
  assert.equal(preferenceUpdate.status.keepRunningOnClose, false);
  assert.equal(preferenceUpdate.status.pulseEnabled, false);
  assert.equal(preferenceUpdate.status.themePreference, 'dark');
  assert.equal(preferenceUpdate.status.autoDownloadUpdates, false);
  assert.equal(preferenceUpdate.status.updateChannel, 'beta');
  assert.equal(preferenceUpdate.status.reducedBackgroundWork, true);
  assert.equal((await first.setPreferences({ autoDownloadUpdates: 'yes' })).ok, false, 'app preferences must reject non-boolean values');
  assert.equal((await first.setPreferences({ themePreference: 'sepia' })).ok, false, 'app preferences must reject unknown themes');
  assert.equal((await first.setPreferences({ updateChannel: 'nightly' })).ok, false, 'app preferences must reject unknown update channels');
  const cleanStatus = await first.markCleanShutdown();
  assert.equal((await first.markCleanShutdown()).lastCleanExitAt, cleanStatus.lastCleanExitAt);
  const resumed = await first.resumeAfterShutdown();
  assert.equal(resumed.launchCount, firstStatus.launchCount, 'aborted update recovery must not count as another process launch');
  assert.equal(resumed.launchedAt, firstStatus.launchedAt, 'recovery preserves the running process launch identity');
  assert.equal(resumed.keepAwake, true, 'recovery preserves desktop preferences');
  const resumedState = JSON.parse(fs.readFileSync(path.join(stateDir, 'desktop-lifecycle.json'), 'utf8'));
  assert.equal(resumedState.running, true, 'recovery must replace the clean shutdown marker with a running marker');
  assert.ok(resumedState.launchId, 'recovered process remains eligible to record its eventual clean shutdown');
  await first.resumeAfterShutdown();
  assert.equal(first.getStatus().launchCount, firstStatus.launchCount, 'repeated recovery must be idempotent');
  await first.markCleanShutdown();
  assert.equal(JSON.parse(fs.readFileSync(path.join(stateDir, 'desktop-lifecycle.json'), 'utf8')).running, false);

  
  const second = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, now, onLog: (message, options) => logs.push({ message, options }) });
  const secondStatus = await second.start();
  assert.equal(secondStatus.firstLaunch, false);
  assert.equal(secondStatus.updated, false);
  assert.equal(secondStatus.connectorRefreshRequired, false);
  assert.equal(secondStatus.recoveredAfterUncleanShutdown, false);
  assert.equal(secondStatus.launchCount, 2);
  assert.equal(secondStatus.keepAwake, true, 'keep-awake preference must persist across desktop restarts');
  assert.equal(secondStatus.keepRunningOnClose, false, 'close behavior must persist across desktop restarts');
  assert.equal(secondStatus.pulseEnabled, false, 'Pulse preference must persist across desktop restarts');
  assert.equal(secondStatus.themePreference, 'dark', 'Pulse theme preference must persist across desktop restarts');
  assert.equal(secondStatus.autoDownloadUpdates, false, 'automatic download preference must persist across desktop restarts');
  assert.equal(secondStatus.updateChannel, 'beta', 'update channel preference must persist across desktop restarts');
  assert.equal(secondStatus.reducedBackgroundWork, true, 'reduced background work must persist across desktop restarts');
  assert.equal((await second.setKeepAwake(false)).status.keepAwake, false);
  await second.markCleanShutdown();
  
  const statePath = path.join(stateDir, 'desktop-lifecycle.json');
  const preDurableState = JSON.parse(fs.readFileSync(statePath, 'utf8'));
  delete preDurableState.pendingConnectorRefreshRevision;
  fs.writeFileSync(statePath, `${JSON.stringify(preDurableState, null, 2)}\n`);
  const migrated = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, now, onLog: (message, options) => logs.push({ message, options }) });
  assert.equal((await migrated.start()).connectorRefreshRequired, true, 'existing lifecycle state from before durable refresh tracking must recover a potentially missed notice');
  assert.equal((await migrated.acknowledgeConnectorRefresh()).ok, true);
  await migrated.markCleanShutdown();
  
  const previousState = JSON.parse(fs.readFileSync(statePath, 'utf8'));
  const { connectorRevision: _legacyConnectorRevision, ...legacyState } = previousState;
  fs.writeFileSync(statePath, `${JSON.stringify({ ...legacyState, version: '0.20.7', running: true }, null, 2)}\n`);
  const updated = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, now, onLog: (message, options) => logs.push({ message, options }) });
  const updatedStatus = await updated.start();
  assert.equal(updatedStatus.updated, true);
  assert.equal(updatedStatus.previousVersion, '0.20.7');
  assert.equal(updatedStatus.connectorRefreshRequired, true, 'the first upgrade from lifecycle state without a connector revision must request a refresh');
  assert.equal(updatedStatus.recoveredAfterUncleanShutdown, false, 'a version-changing updater restart must not be reported as an unexpected crash');
  await updated.markCleanShutdown();
  
  // Keep the current binary and manifest paired; only simulate a previous
  // installation's persisted revision, not an injected present-day identity.
  const seedPriorSurface = () => {
    const prior = JSON.parse(fs.readFileSync(statePath, 'utf8'));
    fs.writeFileSync(statePath, JSON.stringify({ ...prior, connectorRevision:'prior', pendingConnectorRefreshRevision:'' }));
  };
  seedPriorSurface();
  const changedSurface = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, now, onLog: (message, options) => logs.push({ message, options }) });
  const changedSurfaceStatus = await changedSurface.start();
  assert.equal(changedSurfaceStatus.updated, false);
  assert.equal(changedSurfaceStatus.connectorRefreshRequired, true, 'a changed connector revision must request refresh even without an app-version change');
  assert.equal(changedSurfaceStatus.pendingConnectorRefreshRevision, revision);
  await changedSurface.markCleanShutdown();
  
  const interruptedState = JSON.parse(fs.readFileSync(statePath, 'utf8'));
  fs.writeFileSync(statePath, `${JSON.stringify({ ...interruptedState, running: true }, null, 2)}\n`);
  const recovered = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, now, onLog: (message, options) => logs.push({ message, options }) });
  assert.equal((await recovered.start()).recoveredAfterUncleanShutdown, true);
  assert.equal(recovered.getStatus().connectorRefreshRequired, true, 'an unacknowledged connector refresh must survive a restart');
  assert.equal((await recovered.acknowledgeConnectorRefresh()).ok, true);
  assert.equal(recovered.getStatus().connectorRefreshRequired, false, 'acknowledging the notice must clear the durable refresh requirement');
  assert.ok(logs.some(entry => entry.options.code === 'unclean_shutdown_detected'));
  await recovered.markCleanShutdown();
  
  const acknowledgedRestart = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, now, onLog: (message, options) => logs.push({ message, options }) });
  assert.equal((await acknowledgedRestart.start()).connectorRefreshRequired, false, 'an acknowledged connector revision must stay cleared on the next launch');
  await acknowledgedRestart.markCleanShutdown();
  
  seedPriorSurface();
  const background = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, argv: ['RelAI.exe', '--background'], now });
  const backgroundStatus = await background.start();
  assert.equal(backgroundStatus.openedAtLogin, true);
  assert.equal(backgroundStatus.connectorRefreshRequired, true, 'a connector change detected during a background launch must remain pending');
  await background.markCleanShutdown();
  
  const afterBackground = await createDesktopLifecycleManager({ app, platform: 'win32', env: {}, now });
  assert.equal((await afterBackground.start()).connectorRefreshRequired, true, 'background startup must not consume the connector refresh notice');
  assert.equal((await afterBackground.acknowledgeConnectorRefresh()).ok, true);
  await afterBackground.markCleanShutdown();
  
  const portable = await createDesktopLifecycleManager({ app, platform: 'win32', env: { PORTABLE_EXECUTABLE_FILE: 'RelAI.exe' }, now });
  assert.equal((await portable.start()).launchAtLogin.supported, false);
  assert.equal(portable.setLaunchAtLogin(true).errorCode, 'startup_setting_not_supported');
  
  fs.rmSync(stateDir, { recursive: true, force: true });

  // Only injected state writes: no live Electron recovery file is used.
  let durable = {};
  let failWrite = false;
  let holdWrite = null;
  let writesInFlight = 0;
  let maxWritesInFlight = 0;
  const isolated = await createDesktopLifecycleManager({
    app: { ...app, isPackaged: false }, platform: 'win32', env: {}, now, connectorRevision: 'fixture',
    readStateFile: async () => durable,
    writeStateFile: async (_path, value) => {
      writesInFlight += 1;
      maxWritesInFlight = Math.max(maxWritesInFlight, writesInFlight);
      try {
        if (holdWrite) await holdWrite;
        if (failWrite) { failWrite = false; throw new Error('fixture write failure'); }
        durable = structuredClone(value);
      } finally { writesInFlight -= 1; }
    }
  });
  await isolated.start();
  const originalLaunchId = durable.launchId;
  failWrite = true;
  await assert.rejects(() => isolated.markCleanShutdown(), /clean shutdown state could not be saved/);
  assert.equal(durable.running, true, 'failed clean marker must preserve durable recovery evidence');
  assert.equal(durable.launchId, originalLaunchId);
  assert.equal(isolated.getStatus().lastCleanExitAt, '');
  let releaseWrite;
  holdWrite = new Promise(resolve => { releaseWrite = resolve; });
  const firstPreference = isolated.setPreferences({ themePreference: 'dark' });
  const secondPreference = isolated.setPreferences({ pulseEnabled: false });
  const cleanShutdown = isolated.markCleanShutdown();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(writesInFlight, 1, 'async lifecycle changes must not race whole-state writes');
  holdWrite = null;
  releaseWrite();
  await Promise.all([firstPreference, secondPreference, cleanShutdown]);
  assert.equal(maxWritesInFlight, 1);
  assert.equal(durable.themePreference, 'dark');
  assert.equal(durable.pulseEnabled, false);
  assert.equal(durable.running, false, 'queued preferences must not restore an unclean marker after shutdown');
  assert.ok(isolated.getStatus().lastCleanExitAt);

  console.log('Desktop lifecycle unit tests passed.');
}
// On Windows run the production storage branch with the existing prebuilt
// backend. The fixture still supplies only temporary profiles and fake OS APIs.
{
  const previous = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
  let cleanup;
  try {
    if (process.platform === 'win32') {
      const { default:assert } = await import('node:assert/strict');
      const { default:fs } = await import('node:fs');
      const { default:path } = await import('node:path');
      assert.equal(process.versions.electron, undefined);
      const { default:os } = await import('node:os');
      const source = fs.realpathSync(path.join(import.meta.dirname, '..'));
      const exe = 'bin/relai-native/desktop-backend/relai-mcp.exe';
      assert.ok(fs.lstatSync(path.join(source, exe)).isFile());
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-lifecycle-release-'));
      cleanup = () => fs.rmSync(dir, { recursive:true, force:true });
      const resources = path.join(dir, 'resources');
      fs.mkdirSync(path.dirname(path.join(resources, exe)), { recursive:true });
      for (const name of [exe, 'release-manifest.json']) {
        fs.copyFileSync(path.join(source, name), path.join(resources, name));
      }
      Object.defineProperty(process, 'resourcesPath', { value:resources, configurable:true });
    }
    await case_desktop_lifecycle_unit();
  } finally {
    if (process.platform === 'win32') {
      if (previous) Object.defineProperty(process, 'resourcesPath', previous);
      else delete process.resourcesPath;
      cleanup?.();
    }
  }
}

// Formerly desktop-local-data-unit.mjs
async function case_desktop_local_data_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("../electron/desktop-local-data.js");
    const { createDesktopLocalDataManager } = __m4;
  
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-local-data-'));
  const stateDir = path.join(root, 'state');
  const connectionStateDir = path.join(root, 'connection-state');
  const userDataDir = path.join(root, 'electron-user-data');
  const projectDir = path.join(root, 'project');
  const logPath = path.join(root, 'service.log');
  const auditPath = path.join(stateDir, 'audit.jsonl');
  let activeTaskCount = 0;
  let openedPath = '';
  
  function write(relative, bytes) {
    const target = path.join(stateDir, relative);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, 'x'.repeat(bytes));
  }
  
  try {
    write('sessions/task.json', 11);
    write('audit.jsonl', 13);
    write('audit.jsonl.1', 17);
    write('output-spills/task/output.log', 19);
    write('repository-intelligence/repo/graph.db', 23);
    write('browser/profiles/principal/default/profile-state.bin', 7);
    const persistentBrowserProfileFile = path.join(stateDir, 'browser', 'profiles', 'principal', 'default', 'profile-state.bin');
    fs.writeFileSync(logPath, 'x'.repeat(29));
    fs.mkdirSync(connectionStateDir, { recursive: true });
    fs.writeFileSync(path.join(connectionStateDir, 'connection.json'), '{}');
    fs.mkdirSync(userDataDir, { recursive: true });
    fs.writeFileSync(path.join(userDataDir, 'desktop-lifecycle.json'), '{}');
    fs.mkdirSync(projectDir, { recursive: true });
    fs.writeFileSync(path.join(projectDir, 'keep.txt'), 'project data');
  
    const manager = createDesktopLocalDataManager({
      getAdditionalDataRoots: () => [connectionStateDir],
      getConfig: () => ({ stateDir, auditLogPath: auditPath, workspaces: { app: { path: projectDir } } }),
      getServiceLogPath: () => logPath,
      getTaskActivity: () => ({ activeTaskCount }),
      getUserDataPath: () => userDataDir,
      openPath: async target => { openedPath = target; return ''; }
    });
  
    const usage = await manager.getUsage();
    assert.equal(usage.ok, true);
    assert.equal(usage.categories.history.bytes, 41);
    assert.equal(usage.categories.logs.bytes, 29);
    assert.equal(usage.categories.temporary.bytes, 19);
    assert.equal(usage.categories.indexes.bytes, 23);
    assert.equal(usage.categories.other.bytes, 11, 'uncategorized Rel.AI-owned state must still be included in local storage usage');
    assert.equal(usage.totalBytes, 123, 'local storage total must include every Rel.AI-owned data root, not only managed history and caches');
  
    activeTaskCount = 1;
    const blocked = await manager.clearTemporary();
    assert.equal(blocked.ok, false);
    assert.match(blocked.error, /task is still active/i);
    assert.equal(fs.existsSync(path.join(stateDir, 'output-spills')), true);
  
    activeTaskCount = 0;
    const cleared = await manager.clearTemporary();
    assert.equal(cleared.ok, true);
    assert.equal(cleared.categories.temporary.bytes, 0);
    assert.equal(fs.existsSync(path.join(stateDir, 'output-spills')), false);
  
    assert.equal((await manager.openDataFolder()).ok, true);
    assert.equal(openedPath, path.resolve(stateDir));
  
    const plan = manager.prepareClearAll();
    assert.equal(plan.ok, true);
    assert.deepEqual(new Set(plan.roots), new Set([path.resolve(stateDir), path.resolve(connectionStateDir), path.resolve(userDataDir), path.resolve(logPath)]));
    const allCleared = await manager.clearAll(plan);
    assert.equal(allCleared.ok, true);
    assert.equal(fs.existsSync(stateDir), false);
    assert.equal(fs.existsSync(connectionStateDir), false);
    assert.equal(fs.existsSync(userDataDir), false);
    assert.equal(fs.existsSync(logPath), false, 'clear all data must remove an external Rel.AI service log included in the reported total');
    assert.equal(fs.existsSync(persistentBrowserProfileFile), false, 'clear all data must remove persistent local browser profile state');
    assert.equal(fs.readFileSync(path.join(projectDir, 'keep.txt'), 'utf8'), 'project data');
  
    const unsafe = createDesktopLocalDataManager({
      getConfig: () => ({ stateDir: root, workspaces: { app: { path: projectDir } } }),
      getTaskActivity: () => ({ activeTaskCount: 0 }),
      getUserDataPath: () => path.join(root, 'other-user-data')
    });
    assert.throws(() => unsafe.prepareClearAll(), /contains project files/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
  
  console.log('Desktop local data controls unit tests passed.');
}
await case_desktop_local_data_unit();

// Formerly desktop-manager-unit.mjs
async function case_desktop_manager_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("../src/desktopManager.ts");
    const { configureDesktopNativeBridge,
    runDesktopAction } = __m4;
    const { MAX_DESKTOP_CLIPBOARD_BYTES } = await import("../src/contracts/desktopValidation.js");
  
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-desktop-manager-'));
  const outside = path.join(path.dirname(root), `outside-${path.basename(root)}.txt`);
  const proposal = path.join(root, 'proposal.docx');
  const secret = path.join(root, '.env');
  fs.writeFileSync(proposal, 'proposal');
  fs.writeFileSync(secret, 'API_KEY=secret-value');
  fs.writeFileSync(outside, 'outside');
  
  const workspace = { alias: 'fixture', path: root };
  const enabledConfig = { computerControl: { enabled: true } };
  const calls = [];
  let clipboardReadText = 'clipboard value';
  configureDesktopNativeBridge(async payload => {
    calls.push(payload);
    if (payload.action === 'clipboard_read') return { ok: true, platform: 'win32', text: clipboardReadText };
    if (payload.action === 'launch_application' && payload.application === 'missing-app') {
      throw new Error("Application 'missing-app' could not be launched.");
    }
    return { ok: true, platform: 'win32' };
  });
  
  try {
    const callsBeforeDisabled = calls.length;
    await assert.rejects(
      () => runDesktopAction(workspace, {}, { action: 'clipboard_read' }),
      error => error?.code === 'COMPUTER_CONTROL_DISABLED'
    );
    assert.equal(calls.length, callsBeforeDisabled, 'disabled Computer Control must block structured desktop access before the native bridge');
  
    const opened = await runDesktopAction(workspace, enabledConfig, { action: 'open_path', path: 'proposal.docx' });
    assert.deepEqual(opened, {
      ok: true,
      workspace: 'fixture',
      action: 'open_path',
      platform: 'win32',
      path: 'proposal.docx',
      kind: 'file'
    });
    assert.equal(calls.at(-1).path, proposal);
  
    const revealed = await runDesktopAction(workspace, enabledConfig, { action: 'reveal_path', path: 'proposal.docx' });
    assert.equal(revealed.path, 'proposal.docx');
    assert.equal(calls.at(-1).action, 'reveal_path');
  
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'open_path', path: `../${path.basename(outside)}` }),
      /traversal|escapes workspace/i
    );
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'open_path', path: '.env' }),
      /blocked sensitive path/i
    );
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'open_path', path: 'missing.docx' }),
      /does not exist/i
    );
  
    const uri = await runDesktopAction(workspace, enabledConfig, { action: 'open_uri', uri: 'https://example.com/docs' });
    assert.equal(uri.uri, 'https://example.com/docs');
    assert.deepEqual(calls.at(-1), { action: 'open_uri', uri: 'https://example.com/docs' });
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'open_uri', uri: 'not a uri' }),
      /absolute valid URI/i
    );
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'open_uri', uri: 'file:///tmp/secret.txt' }),
      /protocol is not allowed/i
    );
  
    const launched = await runDesktopAction(workspace, enabledConfig, { action: 'launch_application', application: 'notepad.exe' });
    assert.equal(launched.application, 'notepad.exe');
    assert.deepEqual(calls.at(-1), { action: 'launch_application', application: 'notepad.exe' });
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'launch_application', application: '../notepad.exe' }),
      /not a path or command/i
    );
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'launch_application', application: 'missing-app' }),
      /could not be launched/i
    );
  
    const read = await runDesktopAction(workspace, enabledConfig, { action: 'clipboard_read' });
    assert.equal(read.text, 'clipboard value');
    assert.equal(read.textLength, 'clipboard value'.length);
  
    const written = await runDesktopAction(workspace, enabledConfig, { action: 'clipboard_write', text: 'a\u0000b' });
    assert.equal(written.textLength, 2);
    assert.deepEqual(calls.at(-1), { action: 'clipboard_write', text: 'ab' });
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'clipboard_write', text: 'x'.repeat(MAX_DESKTOP_CLIPBOARD_BYTES + 1) }),
      /64 KiB/i
    );
    clipboardReadText = 'x'.repeat(MAX_DESKTOP_CLIPBOARD_BYTES + 1);
    await assert.rejects(() => runDesktopAction(workspace, enabledConfig, { action: 'clipboard_read' }), /64 KiB/i);
    clipboardReadText = 'clipboard value';
  
    const controller = new AbortController();
    controller.abort();
    const callsBeforeCancellation = calls.length;
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'clipboard_read' }, { signal: controller.signal }),
      error => error?.name === 'AbortError'
    );
    assert.equal(calls.length, callsBeforeCancellation, 'pre-cancelled structured actions must not reach the native bridge');
  
    let markBridgeStarted;
    let releaseBridge;
    const bridgeStarted = new Promise(resolve => { markBridgeStarted = resolve; });
    const bridgeRelease = new Promise(resolve => { releaseBridge = resolve; });
    configureDesktopNativeBridge(async payload => {
      calls.push(payload);
      markBridgeStarted();
      await bridgeRelease;
      return { ok: true, platform: 'win32' };
    });
    const midflightController = new AbortController();
    const dispatched = runDesktopAction(
      workspace,
      enabledConfig,
      { action: 'open_uri', uri: 'https://example.com/dispatched' },
      { signal: midflightController.signal }
    );
    await bridgeStarted;
    midflightController.abort();
    releaseBridge();
    const dispatchedResult = await dispatched;
    assert.equal(dispatchedResult.uri, 'https://example.com/dispatched');
    assert.deepEqual(calls.at(-1), { action: 'open_uri', uri: 'https://example.com/dispatched' },
      'a native side effect already dispatched before cancellation must report its completed result');
  
    configureDesktopNativeBridge(null);
    await assert.rejects(
      () => runDesktopAction(workspace, enabledConfig, { action: 'clipboard_read' }),
      /desktop launcher/i
    );
  } finally {
    configureDesktopNativeBridge(null);
    fs.rmSync(root, { recursive: true, force: true });
    fs.rmSync(outside, { force: true });
  }
  
  console.log('Structured desktop manager preserves Computer Control permission and enforces workspace paths, bounded clipboard data, URI/app validation, native routing, and cancellation.');
}
await case_desktop_manager_unit();

async function case_native_desktop_effect_frames() {
  const { default: assert } = await import('node:assert/strict');
  const { EventEmitter } = await import('node:events');
  const { default: net } = await import('node:net');
  const { runComputerAction } = await import('../src/computerManager.ts');
  const { invokeNativeWindowsEffect } = await import('../src/desktop/nativeEffectChannel.ts');
  const { default: sharp } = await import('sharp');
  const png = await sharp({create:{width:2560,height:1440,channels:3,background:'#123456'}}).png().toBuffer();

  // The socket is inert: this exercises the real client codec without a
  // Windows pipe, a desktop session, or the operating system clipboard.
  class InertEffectSocket extends EventEmitter {
    messages = [];
    write(line, callback) {
      const frame = JSON.parse(line);
      this.messages.push(frame);
      callback?.();
      if (frame.phase === 'received') queueMicrotask(() => this.emit('end'));
      return true;
    }
    setTimeout() {}
    end() {}
    destroy() { this.emit('close'); }
  }

  const connection = net.createConnection;
  const platform = Object.getOwnPropertyDescriptor(process, 'platform');
  const ownerVariables = {
    REL_AI_MCP_PARENT_CONTROL: '1',
    REL_AI_MCP_NATIVE_DESKTOP_PIPE: '\\\\.\\pipe\\relai-native-01234567-' + '0'.repeat(64)
  };
  const savedVariables = Object.fromEntries(
    Object.keys(ownerVariables).map(key => [key, process.env[key]])
  );
  const frame = value => Buffer.from(JSON.stringify(value) + '\n');
  let socket;
  try {
    Object.defineProperty(process, 'platform', { ...platform, value: 'win32' });
    Object.assign(process.env, ownerVariables);
    net.createConnection = name => {
      assert.equal(name, ownerVariables.REL_AI_MCP_NATIVE_DESKTOP_PIPE);
      socket = new InertEffectSocket();
      return socket;
    };

    async function exercise(action, chunks, errorCode, eof = false) {
      const result = invokeNativeWindowsEffect(
        { workspace: 'inert', action, arguments: {} },
        { check: () => {} }
      );
      // Attach rejection handling before sending malformed controls.
      const rejected = errorCode ? assert.rejects(result, { code: errorCode }) : undefined;
      socket.emit('connect');
      const [{ requestId }] = socket.messages;
      socket.emit('data', frame({ requestId, phase: 'started' }));
      await new Promise(resolve => setImmediate(resolve));
      assert.deepEqual(socket.messages[1], { requestId, phase: 'started', ok: true });
      for (const chunk of chunks(requestId)) socket.emit('data', chunk);
      if (eof) socket.emit('end');
      if (rejected) await rejected;
      const value = rejected ? undefined : await result;
      assert.deepEqual(socket.messages.slice(2), rejected ? [] : [{ requestId, phase: 'received' }]);
      return value;
    }

    const text = 'café 漢字 😀';
    const read = await exercise('clipboard_read', requestId => Array.from(
      frame({ requestId, phase: 'result', ok: true, result: { text } }),
      byte => Buffer.from([byte])
    ));
    assert.deepEqual(read, { text });

    const badFrame = requestId => {
      const reply = frame({ requestId, phase: 'result', ok: true, result: { text: 'x' } });
      reply[reply.lastIndexOf(0x78)] = 0xff;
      return [reply];
    };
    await exercise('clipboard_read', badFrame, 'NATIVE_DESKTOP_TURN_UNAVAILABLE');
    await exercise('clipboard_write', badFrame, 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN');

    const incomplete = requestId => {
      const reply = frame({ requestId, phase: 'result', ok: true, result: { text: '😀' } });
      return [reply.subarray(0, reply.indexOf(0xf0) + 1)];
    };
    await exercise('clipboard_read', incomplete, 'NATIVE_DESKTOP_TURN_UNAVAILABLE', true);

    // Exercise the actual manager and private client, never the live desktop.
    // An unapproved name cannot start even discovery if the set is empty;
    // configured aliases still require the existing identity-aware selector.
    const workspace = { alias: 'inert' };
    const config = { computerControl: { enabled: true } };
    const candidate = {
      windowId:'41',processId:123,processStartedAt:'100000',
      executablePath:'C:\\Fixture\\notes.exe',processName:'notes',title:'Owned form',displayId:'SCREEN'
    };
    const context = {
      conversationId:'private-native-fixture',
      semanticAdapter:{
        supported:() => true, warmup:() => assert.fail('PowerShell warmup'),
        resolveAppTarget:() => assert.fail('PowerShell discovery'), observe:() => assert.fail('legacy observation')
      }
    };
    const app = candidate.executablePath;
    const args = { action:'observe', app, windowId:'41', windowTitle:candidate.title, perception:'hybrid' };
    const call = (params, ctx = context) => runComputerAction(workspace, config, params, ctx);
    const approve = () => call({action:'approve_app',app});
    const revoke = () => call({action:'revoke_app',app});
    const phases = [];
    let captureId = '41', failTargets = false, regrant = false;
    let pointer;
    net.createConnection = name => {
      assert.equal(name, ownerVariables.REL_AI_MCP_NATIVE_DESKTOP_PIPE);
      const peer = new InertEffectSocket();
      const send = value => peer.emit('data',frame(value));
      const write = peer.write.bind(peer);
      peer.write = (line, cb) => {
        write(line,cb);
        const [{ requestId, action, arguments: input, target, workspace: alias }] = peer.messages;
        const last = peer.messages.at(-1);
        if (last.phase === 'received') return true;
        assert.equal(alias,workspace.alias);
        if (last.version === 1) {
          phases.push(action);
          send({requestId,phase:'recheck'});
        } else if (last.phase === 'recheck') {
          assert.equal(last.ok,true);
          if (pointer?.refused && action === pointer.action) {
            send({requestId,phase:'result',ok:false,error:'COMPUTER_INPUT_TARGET_UNVERIFIED'});
          } else send({requestId,phase:'started'});
        } else {
          assert.deepEqual(last,{requestId,phase:'started',ok:true});
          if (action === 'app_targets') {
            assert.deepEqual(input,{windowId:'41'});
            assert.equal(peer.messages[0].timeoutMs,5000);
            if (pointer?.disconnect) delete process.env.REL_AI_MCP_NATIVE_DESKTOP_PIPE;
            if (failTargets) send({requestId,phase:'result',ok:false,error:'NATIVE_DESKTOP_TURN_UNAVAILABLE'});
            else if (regrant) revoke().then(approve).then(() => {
              send({requestId,phase:'result',ok:true,result:{candidates:[candidate],truncated:false}});
            }).catch(error => peer.emit('error',error));
            else send({requestId,phase:'result',ok:true,result:{candidates:[candidate],truncated:false}});
          } else {
            assert.deepEqual(target,{windowId:'41',process:{
              processId:123,processStartedAt:'100000',executablePath:app,packageFamily:'',applicationId:''
            }});
            if (pointer) {
              assert.equal(action,pointer.action);
              if (pointer.observed) {
                pointer.observed.push(peer.messages[0]);
                send({requestId,phase:'result',ok:true,result:{executed:true,...pointer.fields}});
                return true;
              }
              assert.equal(peer.messages[0].observation,undefined);
              for (const [key,value] of Object.entries(pointer.fields)) assert.equal(input[key],value);
              send({requestId,phase:'result',ok:true,result:{executed:true,...pointer.fields}});
              return true;
            }
            if (action === 'screenshot') {
              send({requestId,phase:'result',ok:true,result:{image:{
                mimeType:'image/png',data:png.toString('base64'),bytes:png.length,width:2560,height:1440,
                provenance:{
                  scope:'app-window',method:'win32-print-window',app:peer.messages[0].app,displayId:'SCREEN',
                  windowId:captureId,processId:123,processStartedAt:'100000',capturedAt:Date.now(),
                  coordinateSpace:'window-local-pixels',originX:50,originY:70,windowWidth:2560,windowHeight:1440,
                  inputMappingReliable:true,boundsSource:'get-window-rect',freshness:'owner-rendered-request'
                }
              }}});
              return true;
            }
            assert.equal(action,'observe');
            const capture = {scope:'app-window',method:'win32-print-window',app,
              windowId:captureId,processId:123,processStartedAt:'100000',displayId:'SCREEN',
              coordinateSpace:'window-local-pixels',originX:0,originY:0,capturedAt:Date.now()};
            send({requestId,phase:'result',ok:true,result:{
              semanticAvailable:true,elements:[{targetId:'e1',source:'ocr',name:'fixture'}],capture
            }});
          }
        }
        return true;
      };
      queueMicrotask(() => peer.emit('connect'));
      return peer;
    };
    const approvalRequired = {code:'COMPUTER_APP_APPROVAL_REQUIRED'};
    await assert.rejects(call(args),approvalRequired);
    await approve();
    try {
      await assert.rejects(call(args,{...context,conversationId:'other-native-fixture'}),approvalRequired);
      assert.deepEqual(phases,[]);
      const observed = await call(args);
      assert.equal(observed.capture.targetIdentity.executablePath,app);
      assert.equal(observed.capture.targetIdentity.title,candidate.title);
      assert.deepEqual(phases.splice(0),['app_targets','observe']);
      await assert.rejects(call({...args,windowTitle:'wrong title'}),{code:'COMPUTER_APP_TARGET_STALE'});
      assert.deepEqual(phases.splice(0),['app_targets']);
      captureId = '42';
      await assert.rejects(call(args),{code:'COMPUTER_INPUT_TARGET_UNVERIFIED'});
      assert.deepEqual(phases.splice(0),['app_targets','observe']);
      failTargets = true;
      await assert.rejects(call(args),{code:'NATIVE_DESKTOP_TURN_UNAVAILABLE'});
      assert.deepEqual(phases.splice(0),['app_targets']);
      failTargets = false;
      regrant = true;
      await assert.rejects(call(args),{code:'NATIVE_DESKTOP_TURN_UNAVAILABLE'});
      assert.deepEqual(phases.splice(0),['app_targets']);
      regrant = false;
      captureId = '41';
      assert.equal((await call(args)).capture.targetIdentity.executablePath,app);
      assert.deepEqual(phases.splice(0),['app_targets','observe']);

      // An adapter size probe can initialize a legacy desktop driver, capture
      // the entire screen and move the cursor before the Rust turn starts.
      const legacy = () => assert.fail('native pointer touched the legacy desktop adapter');
      const scoped = {app,windowId:'41',windowTitle:candidate.title};
      const legacyHits = [];
      const direct = fields => call({...scoped,...fields},{...context,computerAdapter:{
        assertAppInputTarget:async (_app,target) => legacyHits.push(target),
        engine:'forbidden-native-probe',size:legacy,move:legacy,click:legacy,doubleClick:legacy,
        rightClick:legacy,drag:legacy,scroll:legacy
      }});
      try {
        for (const action of ['move','click','double_click','right_click','drag','scroll']) {
          const extra = action === 'drag' ? {toX:170,toY:240,displayId:'SCREEN'}
            : action === 'scroll' ? {direction:'down',distance:200} : {};
          pointer = {action,fields:{x:90,y:112,...extra}};
          const reply = await direct({action,x:89.5,y:112.4,...extra});
          assert.equal(reply.executed,true);
          for (const [key,value] of Object.entries(pointer.fields)) assert.equal(reply[key],value);
          assert.deepEqual(phases.splice(0),['app_targets',action]);
        }
        await assert.rejects(direct({action:'move',x:-1,y:112}),/between 0 and 100000/);
        assert.deepEqual(phases.splice(0),['app_targets']);
        await assert.rejects(direct({action:'move',x:90,y:112,displayId:'wrong'}),{code:'COMPUTER_APP_TARGET_STALE'});
        assert.deepEqual(phases.splice(0),['app_targets']);
        // Numeric bounds alone never admit a point. The owner must still
        // accept its current display, held window and exact physical hit.
        pointer = {action:'move',fields:{x:9000,y:9000},refused:true};
        await assert.rejects(direct({action:'move',...pointer.fields}),{code:'COMPUTER_INPUT_TARGET_UNVERIFIED'});
        assert.deepEqual(phases.splice(0),['app_targets','move']);
        // Window origin (50,70), 2:1 fast profile. The Rust mouse planner
        // takes image pixels, *not* the display pixels it returns after a hit.
        pointer = undefined;
        const photo = await direct({action:'screenshot',profile:'fast',forceImage:true});
        const {observationId} = photo;
        assert(observationId);
        assert.deepEqual([photo.image.width,photo.image.height],[1280,720]);
        assert.deepEqual(phases.splice(0),['app_targets','screenshot']);
        for (const action of ['move','click','double_click','right_click','drag','scroll']) {
          const wheel = action==='scroll' ? {direction:'down',distance:200} : {};
          const end = action==='drag' ? {toX:1279,toY:719} : {};
          const mappedEnd = action==='drag' ? {toX:2608,toY:1508} : {};
          pointer = {action,observed:[],fields:{displayId:'SCREEN',x:252,y:190,...mappedEnd,...wheel}};
          const reply = await direct({action,observationId,x:100.5,y:60.4,...end,...wheel});
          assert.deepEqual(phases.splice(0),[action]);
          const [turn] = pointer.observed;
          assert.deepEqual([turn.arguments.x,turn.arguments.y],[101,60]);
          assert.equal(turn.arguments.observationId,observationId);
          assert.equal(turn.arguments.displayId,'SCREEN');
          assert.equal(turn.observation.id,observationId);
          assert.deepEqual([turn.observation.imageWidth,turn.observation.imageHeight,
            turn.observation.sourceWidth,turn.observation.sourceHeight,turn.observation.originX,
            turn.observation.originY],[1280,720,2560,1440,50,70]);
          for (const [key,value] of Object.entries({...end,...wheel})) assert.equal(turn.arguments[key],value);
          assert.equal(reply.observationId,observationId);
          assert.equal(reply.executed,true);
          for (const [key,value] of Object.entries(pointer.fields)) assert.equal(reply[key],value);
        }
        assert.deepEqual(legacyHits,[],'observed native input must not start the legacy verifier');
        await assert.rejects(direct({action:'move',observationId,x:1280,y:0}),/must be inside/);
        await assert.rejects(direct({action:'drag',observationId,x:0,y:0,toX:0,toY:720}),/must be inside/);
        await assert.rejects(direct({action:'move',observationId,x:1,y:1,displayId:'wrong'}),/does not belong/);
        await assert.rejects(direct({action:'scroll',observationId,direction:'down'}),
          {code:'COMPUTER_INPUT_TARGET_UNVERIFIED'});
        assert.deepEqual(phases,[]);
        pointer = {action:'move',refused:true};
        await assert.rejects(direct({action:'move',observationId,x:12,y:24}),{code:'COMPUTER_INPUT_TARGET_UNVERIFIED'});
        assert.deepEqual(phases.splice(0),['move']);
        pointer = {action:'move',observed:[],fields:{displayId:'other',x:74,y:118}};
        await assert.rejects(direct({action:'move',observationId,x:12,y:24}),
          {code:'COMPUTER_INPUT_OUTCOME_UNKNOWN',retryable:false});
        assert.deepEqual(phases.splice(0),['move'],'no retry on a mismatched native result');
        assert.deepEqual(legacyHits,[]);
        pointer = {action:'move',disconnect:true};
        await assert.rejects(direct({action:'move',x:90,y:112}),{code:'NATIVE_DESKTOP_TURN_UNAVAILABLE'});
        assert.deepEqual(phases.splice(0),['app_targets']);
      } finally {
        Object.assign(process.env,ownerVariables);
        await call({action:'stop'});
      }
    } finally {
      await revoke();
    }
    await assert.rejects(call(args),approvalRequired);
    assert.deepEqual(phases,[]);
  } finally {
    net.createConnection = connection;
    Object.defineProperty(process, 'platform', platform);
    for (const [key, value] of Object.entries(savedVariables)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
}
await case_native_desktop_effect_frames();

// Formerly desktop-updates-policy-unit.mjs
async function case_desktop_updates_policy_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("../src/ui/features/settings/desktop-update-policy.js");
    const { supportPolicyView } = __m1;
  
    const __m2 = await import("../src/ui/features/settings/react.js");
    const { normalizeReleaseNoteText, updateView } = __m2;
  
  assert.equal(supportPolicyView({ state: 'current', currentVersion: '0.25.0', minimumSupportedVersion: '0.25.0' }).label, 'Supported');
  assert.equal(supportPolicyView({ state: 'required', currentVersion: '0.24.9', minimumSupportedVersion: '0.25.0' }).tone, 'bad');
  assert.match(supportPolicyView({ state: 'required', currentVersion: '0.24.9', minimumSupportedVersion: '0.25.0' }).description, /v0\.25\.0/);
  assert.match(supportPolicyView({ state: 'deprecated', currentVersion: '0.24.9', minimumSupportedVersion: '0.25.0', enforceAfter: '2026-09-01T00:00:00.000Z' }).description, /2026|September|Sep/);
  assert.match(supportPolicyView({ state: 'unavailable' }).description, /keep using the app/i);
  
  const available = updateView({ state: 'available', availableVersion: '0.25.3', currentVersion: '0.25.2' }, false);
  assert.equal(available.label, 'Update available');
  assert.equal(available.action.id, 'download');
  assert.match(available.action.label, /0\.25\.3/);
  
  const autoDownload = updateView({ state: 'available', availableVersion: '0.25.3' }, true);
  assert.match(autoDownload.description, /download it automatically/i);
  
  const downloaded = updateView({ state: 'downloaded', availableVersion: '0.25.3', installMode: 'open_dmg' }, false);
  assert.equal(downloaded.action.id, 'install');
  assert.equal(downloaded.action.label, 'Open DMG and close Rel.AI');
  const deferred = updateView({ state: 'downloaded', availableVersion: '0.25.3', canDeferInstall: true }, false);
  assert.equal(deferred.action.id, 'defer');
  assert.match(deferred.action.label, /task finishes/i);
  
  const htmlNote = normalizeReleaseNoteText('<h3>Linux desktop and update reliability</h3><ul><li><strong>Restore close-to-tray behavior</strong></li><li>Fix &amp; verify updates</li></ul>');
  assert.match(htmlNote, /Linux desktop and update reliability/);
  assert.match(htmlNote, /Restore close-to-tray behavior/);
  assert.match(htmlNote, /Fix & verify updates/);
  assert.doesNotMatch(htmlNote, /<\/?(?:h3|ul|li|strong)>/i, 'updater HTML must not be injected into the dashboard');
  
  console.log('Desktop update support policy and React update-view tests passed.');
}
await case_desktop_updates_policy_unit();

// Formerly electron-dynamic-resource-contract-unit.mjs
async function case_electron_dynamic_resource_contract_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
  const contracts = [
    ['../src/connectionProfile.js', {
      generateToken: 'function', readLaunchEnv: 'function', writeLaunchEnv: 'function',
      readConnectionProfile: 'function', writeConnectionProfile: 'function'
    }],
    ['../src/config.js', { ensureConfig: 'function', getConfigPath: 'function', readConfig: 'function' }],
    ['../src/toolActivity.js', { onToolActivity: 'function', getToolActivity: 'function', resetToolActivity: 'function' }],
    ['../src/http/dashboardSessions.ts', { clearDashboardSessions: 'function', createDashboardBootstrap: 'function' }],
    ['../src/durableState.ts', { readJsonFile: 'function', writeJsonAtomic: 'function' }],
    ['../src/desktopUxContracts.js', { deriveConnectionState: 'function', ERROR_CODES: 'object' }],
    ['../src/desktopManager.ts', { configureDesktopNativeBridge: 'function', runDesktopAction: 'function' }],
    ['../src/diagnostics.js', { sanitizeDiagnosticValue: 'function' }],
    ['../src/httpServer.ts', { startHttpServer: 'function' }],
    ['../src/process.js', { terminateProcessTree: 'function' }],
    ['../src/processManager.js', { stopAllManagedProcesses: 'function' }],
    ['../src/telemetry.js', { shutdownTelemetry: 'function' }]
  ];
  
  for (const [specifier, expected] of contracts) {
    const module = await import(specifier);
    for (const [name, type] of Object.entries(expected)) {
      assert.equal(typeof module[name], type, `${specifier} must export ${name} for Electron importResourceModule consumers`);
    }
  }
  
  console.log('Electron dynamic resource-module export contracts passed.');
}
await case_electron_dynamic_resource_contract_unit();

// Formerly electron-product-path-unit.mjs
async function case_electron_product_path_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:path");
    const path = __m2.default;
  
    const __m3 = await import("node:url");
    const { fileURLToPath } = __m3;
  
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const read = relative => fs.readFileSync(path.join(root, relative), 'utf8');
  
  const publicDocuments = [
    'README.md',
    'docs/ONE_CLICK_SETUP.md',
    'docs/CONNECTING_TO_CHATGPT.md'
  ];
  const documentOnlyPatterns = [
    /\bterminal\b/i,
    /\bPowerShell\b/i,
    /command prompt/i,
    /\bNode\.js\b/i,
    /\bnpm\b/i,
    /`?\.env`?/i,
    /\blocalhost\b/i,
    /127\.0\.0\.1/,
    /\bloopback\b/i,
    /\/health\b/i,
    /\bconfig\.json\b/i,
    /JSON configuration/i,
    /manual(?:ly)? (?:start|server|setup|install)/i,
    /install (?:the )?ngrok/i,
    /separate ngrok download/i
  ];
  const sharedPublicPatterns = [
    /\bpublic endpoint\b/i,
    /\bbrowser dashboard\b/i
  ];
  
  for (const relative of publicDocuments) {
    const source = read(relative);
    const setupFacingSource = relative === 'README.md'
      ? (source.match(/^## (?:Start using Rel\.AI|Quick start)[\s\S]*?(?=^## )/m)?.[0] || source)
      : source;
    for (const pattern of [...documentOnlyPatterns, ...sharedPublicPatterns]) {
      assert.doesNotMatch(setupFacingSource, pattern, `${relative} exposes developer-only setup language: ${pattern}`);
    }
  }
  for (const relative of publicDocuments) {
    const directory = path.dirname(path.join(root, relative));
    for (const match of read(relative).matchAll(/!?\[[^\]]*\]\(([^)]+)\)/g)) {
      const target = String(match[1] || '').trim().replace(/^<|>$/g, '');
      if (!target || /^(?:https?:|mailto:|#)/i.test(target)) continue;
      const localPath = decodeURIComponent(target.split('#')[0].split('?')[0]);
      assert.equal(fs.existsSync(path.resolve(directory, localPath)), true, `${relative} contains a missing local link: ${target}`);
    }
  }
  assert.match(read('README.md'), /docs\/DEVELOPMENT\.md/, 'README must route source development into the developer guide');
  assert.equal(fs.existsSync(path.join(root, 'docs/DEVELOPMENT.md')), true, 'technical development instructions need a dedicated document');
  const publicJourney = publicDocuments.map(read).join('\n');
  for (const outcome of [
    /(?:Download|Install) Rel\.AI MCP/i,
    /create an OpenAI Secure MCP Tunnel/i,
    /Tunnel[\s\S]{0,40}connection option/i,
    /add (?:a|your first) workspace/i,
    /OpenAI Secure MCP Tunnel/i,
    /runtime API key/i,
    /(?:troubleshoot|diagnostics).*(?:in Rel\.AI|Connection|Diagnostics)/is
  ]) {
    assert.match(publicJourney, outcome, `public documentation must cover the Electron user outcome: ${outcome}`);
  }
  
  const publicCopyFiles = [
    'electron/renderer/wizard.html',
    'electron/renderer/wizard.js',
    'src/ui/features/settings/react.js',
    'src/ui/features/settings/connection-guidance.js',
    'src/ui/features/settings/diagnostics-react.js',
    'src/ui/api.js',
    'src/desktopUxContracts.js'
  ];
  for (const relative of publicCopyFiles) {
    const source = read(relative);
    for (const pattern of sharedPublicPatterns) {
      assert.doesNotMatch(source, pattern, `${relative} exposes internal connection terminology: ${pattern}`);
    }
  }
  
  console.log('Electron-first product path scanner passed.');
}
await case_electron_product_path_unit();

// Formerly electron-service-activity-bridge-unit.mjs
async function case_electron_service_activity_bridge_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:events");
    const { EventEmitter } = __m1;
  
    const __m2 = await import("../electron/service-process-client.js");
    const { createServiceProcessClient } = __m2;
  
  class FakeUtilityProcess extends EventEmitter {
    constructor() {
      super();
      this.pid = 4321;
      this.sent = [];
      queueMicrotask(() => this.emit('spawn'));
    }
  
    postMessage(message) {
      this.sent.push(message);
      if (message.type !== 'request' || message.method !== 'start') return;
      queueMicrotask(() => this.emit('message', {
        type: 'response',
        id: message.id,
        ok: true,
        result: { ok: true, port: 3333 }
      }));
    }
  
    kill() {}
  }
  
  let child = null;
  const client = createServiceProcessClient({
    utilityProcess: {
      fork() {
        child = new FakeUtilityProcess();
        return child;
      }
    },
    modulePath: '/app/electron/service-process.js'
  });
  
  await client.start({ host: '127.0.0.1', port: 3333 });
  const phases = [];
  const unsubscribe = client.activitySource.onToolActivity(event => phases.push(event.phase));
  const task = {
    id: 'task-1',
    taskId: 'task-1',
    workspace: 'repo',
    state: 'working',
    status: 'running',
    activeCalls: 1,
    startedAt: 1,
    lastTool: 'relai_edit',
    operation: 'Editing files'
  };
  
  child.emit('message', {
    type: 'activity',
    event: { phase: 'snapshot', snapshot: { state: 'idle', activeConnectorCalls: 0, activeCalls: 0, activeTaskCount: 0, tasks: [] } }
  });
  child.emit('message', {
    type: 'activity',
    event: { phase: 'started', activeConnectorCalls: 1, activeCalls: 1, activeTaskCount: 1, taskId: 'task-1', task }
  });
  for (let index = 0; index < 500; index += 1) {
    child.emit('message', {
      type: 'activity',
      event: {
        phase: 'progress',
        activeConnectorCalls: 1,
        activeCalls: 1,
        activeTaskCount: 1,
        taskId: 'task-1',
        task: { ...task, operation: `Editing file ${index + 1}` }
      }
    });
  }
  child.emit('message', {
    type: 'activity',
    event: {
      phase: 'finished',
      activeConnectorCalls: 0,
      activeCalls: 0,
      activeTaskCount: 1,
      taskId: 'task-1',
      ok: true,
      task: { ...task, state: 'waiting', status: 'waiting', activeCalls: 0 }
    }
  });
  
  assert.deepEqual(phases, ['snapshot', 'started', 'finished'], 'high-frequency tool progress must not churn Electron main-process activity subscribers');
  assert.equal(client.isListening(), true, 'dropping progress delivery must not affect service liveness');
  unsubscribe();
  await client.dispose({ stop: false });
  
  console.log('Electron service activity bridge keeps main-process updates lifecycle-driven.');
}
await case_electron_service_activity_bridge_unit();

// Formerly electron-updater-config-unit.mjs
async function case_electron_updater_config_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("node:url");
    const { fileURLToPath, pathToFileURL } = __m4;
  
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const helperPath = path.join(root, 'scripts', 'electron-updater-config.mjs');
  assert.equal(fs.existsSync(helperPath), true,
    'Windows release packaging must provide a dedicated updater-config helper');
  
  const { stageLinuxUpdaterConfig, stageWindowsUpdaterConfig } = await import(pathToFileURL(helperPath));
  const { verifyWindowsUpdaterConfig } = await import('../electron/scripts/resolve-updater-feed.js');
  const { writeBuildProvenance } = await import('../electron/build/after-pack.js');
  const { readBuildStatus } = await import('../electron/build-provenance.js');
  const { createRuntimeBuildIdentityReader } = await import('../src/runtimeBuildIdentity.js');
  const manifest = JSON.parse(fs.readFileSync(path.join(root, 'electron', 'package.json'), 'utf8'));
  const expected = {
    provider: 'github',
    owner: 'Kyne0328',
    repo: 'rel-ai-chatgpt-web-harness',
    releaseType: 'prerelease',
    updaterCacheDirName: 'rel-ai-mcp-launcher-updater'
  };
  const expectedBytes = [
    'provider: github',
    'owner: Kyne0328',
    'repo: rel-ai-chatgpt-web-harness',
    'releaseType: prerelease',
    'updaterCacheDirName: rel-ai-mcp-launcher-updater',
    ''
  ].join('\n');
  const temporaryRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-updater-config-'));
  try {
    const targetDirectory = process.env.CARGO_TARGET_DIR || path.join(temporaryRoot, 'feed-target');
    const releaseStage = path.join(temporaryRoot, 'release');
    const portable = path.join(releaseStage, '.artifact-targets', 'portable-win-unpacked');
    const version = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version;
    for (const mode of ['unpacked', 'release']) {
      const appDirectory = path.join(temporaryRoot, mode, 'win-unpacked');
      const resources = path.join(appDirectory, 'resources');
      fs.mkdirSync(resources, { recursive: true });
      const context = { electronPlatformName: 'win32', appOutDir: appDirectory, packager: { appInfo: { version } } };
      const manifestPath = path.join(resources, 'package.json');
      const receiptPath = path.join(resources, 'build-provenance.json');
      const source = { version, sourceRevision: 'a'.repeat(mode === 'release' ? 40 : 64),
        sourceFingerprint: 'b'.repeat(64), dirty: mode === 'unpacked' };
      const stage = (patch = {}, env = process.env) => writeBuildProvenance(context, {
        ...env, REL_AI_WINDOWS_BUILD_TARGET: targetDirectory, REL_AI_BUILD_PROVENANCE: JSON.stringify({ ...source, ...patch })
      });
      fs.writeFileSync(manifestPath, JSON.stringify({ name: 'rel-ai-mcp', version: '0.0.0-wrong' }));
      assert.throws(() => stage(), /Windows build package identity changed/);
      fs.writeFileSync(manifestPath, JSON.stringify({ name: 'rel-ai-mcp', version }));
      if (mode === 'unpacked') {
        assert.throws(() => stage({ version: '0.0.0-wrong' }), /does not match the packaged version/);
        assert.throws(() => stage({ sourceRevision: 'x'.repeat(40) }), /invalid source digest/);
        assert.throws(() => stage({ sourceFingerprint: '0'.repeat(63) }), /invalid source digest/);
        assert.throws(() => stage({ dirty: 'false' }), /missing checkout state/);
        assert.throws(() => stage({ builtAt: '2026-01-01T00:00:00.000Z' }), /does not match the packaged version/);
        assert.throws(() => stage({}, { PATH: path.join(temporaryRoot, 'missing-cargo') }), /ENOENT/);
      }
      assert.equal(fs.existsSync(receiptPath), false, 'no JS provenance may appear after a rejected or missing owner');
      stage();
      const bytes = fs.readFileSync(receiptPath, 'utf8');
      const { builtAt } = JSON.parse(bytes);
      assert.equal(new Date(builtAt).toISOString(), builtAt);
      const record = { schemaVersion: 1, version, builtAt, ...source };
      assert.equal(bytes, JSON.stringify(record, null, 2) + '\n');
      assert.throws(() => stage(), 'an existing receipt must never be overwritten');
      assert.equal(fs.readFileSync(receiptPath, 'utf8'), bytes);
      const build = readBuildStatus({ app: { isPackaged: true, getVersion: () => version }, resourcesPath: resources });
      const launched = createRuntimeBuildIdentityReader({ packageRoot: resources, expectedVersion: version })();
      assert.equal(build.buildId, source.sourceFingerprint.slice(0, 12));
      assert.equal(launched.buildId, build.buildId);
      assert.equal(launched.sourceRevision, source.sourceRevision);
      assert.equal(build.sourceDirty, source.dirty);
      assert.equal(launched.dirty, source.dirty);
      if (mode === 'release') {
        const { execFileSync } = await import('node:child_process');
        const executable = path.resolve(targetDirectory, 'release', 'relai-appimage-feed' + (process.platform === 'win32' ? '.exe' : ''));
        const copy = () => execFileSync(executable, ['--windows-portable-input', fs.realpathSync(releaseStage)],
          { encoding: 'utf8', stdio: 'pipe', windowsHide: true });
        const targets = path.dirname(portable);
        fs.mkdirSync(targets);
        const config = path.join(resources, 'app-update.yml');
        fs.writeFileSync(config, 'stale');
        assert.throws(copy, /unexpected portable updater configuration/);
        assert.equal(fs.existsSync(portable), false);
        fs.unlinkSync(config);
        fs.mkdirSync(portable);
        const occupied = path.join(portable, 'keep.txt');
        fs.writeFileSync(occupied, 'unrelated');
        assert.throws(copy);
        assert.equal(fs.readFileSync(occupied, 'utf8'), 'unrelated');
        fs.unlinkSync(occupied);
        fs.rmdirSync(portable);

        // Exercise the same producer on inert files only. Windows junctions
        // do not require developer mode; Unix also probes relative file links.
        const link = path.join(resources, 'alias');
        const junction = destination => fs.symlinkSync(fs.realpathSync(destination), link,
          process.platform === 'win32' ? 'junction' : 'dir');
        for (const [destination, reason] of [[targets, /escapes/], [appDirectory, /cyclic/]]) {
          junction(destination);
          assert.throws(copy, reason);
          fs.unlinkSync(link);
          fs.rmSync(portable, { recursive: true, force: true });
        }
        const nested = path.join(resources, 'binary Ω');
        fs.mkdirSync(path.join(nested, 'empty'), { recursive: true });
        const blob = Buffer.from([0, 255, 13, 10, 127]);
        const input = path.join(nested, 'payload');
        fs.writeFileSync(input, blob);
        fs.linkSync(input, path.join(nested, 'same-bytes'));
        fs.writeFileSync(path.join(nested, 'zero'), '');
        junction(nested);
        if (process.platform !== 'win32') fs.symlinkSync('binary Ω/payload', path.join(resources, 'file-link'));
        assert.match(copy(), /^RELAI_WINDOWS_PORTABLE_INPUT=rust updater=false\r?\n$/);
        const destination = path.join(portable, 'resources');
        for (const name of ['binary Ω', 'alias']) {
          const directory = path.join(destination, name);
          assert.ok(fs.lstatSync(directory).isDirectory());
          assert.deepEqual(fs.readdirSync(path.join(directory, 'empty')), []);
          assert.equal(fs.statSync(path.join(directory, 'zero')).size, 0);
          for (const file of ['payload', 'same-bytes']) {
            assert.equal(fs.lstatSync(path.join(directory, file)).nlink, 1);
            assert.deepEqual(fs.readFileSync(path.join(directory, file)), blob);
          }
        }
        if (process.platform !== 'win32') {
          assert.ok(fs.lstatSync(path.join(destination, 'file-link')).isFile());
          assert.deepEqual(fs.readFileSync(path.join(destination, 'file-link')), blob);
        }
        fs.writeFileSync(input, 'changed after clone');
        assert.deepEqual(fs.readFileSync(path.join(destination, 'alias', 'payload')), blob);
        assert.equal(fs.readFileSync(path.join(destination, 'build-provenance.json'), 'utf8'), bytes);
      }
      const result = stageWindowsUpdaterConfig({ appDirectory, targetDirectory, version });
      assert.equal(result, path.join(resources, 'app-update.yml'));
      assert.equal(fs.readFileSync(result, 'utf8'), expectedBytes);
      assert.deepEqual(verifyWindowsUpdaterConfig({ resources, manifest }), expected);
      assert.equal(fs.existsSync(path.join(portable, 'resources', 'app-update.yml')), false);
      if (mode === 'release') {
        // Inert payload bytes only. Use the shipping producer and updater
        // parser without launching a setup, a portable app or a downloader.
        const { execFileSync } = await import('node:child_process');
        const { gzipSync } = await import('node:zlib');
        const { createRequire } = await import('node:module');
        const { blake2b } = createRequire(path.join(root, 'electron', 'package.json'))('@noble/hashes/blake2.js');
        const { releaseArtifactNames } = await import('../scripts/release-artifacts.mjs');
        const { verifyWindowsFeedConsumer } = await import('../scripts/verify-updater-artifacts.mjs');
        const executable = path.resolve(targetDirectory, 'release', 'relai-appimage-feed' + (process.platform === 'win32' ? '.exe' : ''));
        const run = (directory, flag) => execFileSync(executable, [fs.realpathSync(directory), version, flag],
          { encoding: 'utf8', stdio: 'pipe', windowsHide: true });
        const nsis = path.join(releaseStage, '.artifact-targets', 'nsis-output');
        const standalone = path.join(releaseStage, '.artifact-targets', 'portable-output');
        fs.mkdirSync(nsis);
        fs.mkdirSync(standalone);
        const names = releaseArtifactNames(version);
        const setup = Buffer.alloc(512);
        setup.write('MZ'); setup.writeUInt32LE(128, 60); setup.write('PE', 128); setup.writeUInt16LE(0x014c, 132);
        const checksum = Buffer.from(blake2b(setup, { dkLen: 18 })).toString('base64');
        const blockmap = gzipSync(JSON.stringify({ version: '2', files: [
          { name: 'file', offset: 0, sizes: [setup.length], checksums: [checksum] }
        ] }));
        fs.writeFileSync(path.join(nsis, names.installer), setup);
        fs.writeFileSync(path.join(nsis, names.blockmap), blockmap);
        fs.writeFileSync(path.join(nsis, 'builder-debug.yml'), 'not a release artifact');
        assert.match(run(nsis, '--windows-nsis'), /RELAI_WINDOWS_UPDATER_FEED=rust/);
        const collect = () => run(releaseStage, '--windows-collect');
        const fromPortable = path.join(standalone, names.portable);
        const toSetup = path.join(releaseStage, names.installer);
        const toMetadata = path.join(releaseStage, names.metadata);
        assert.throws(collect, 'the portable is required before installing any staging output');
        fs.writeFileSync(fromPortable, '');
        assert.throws(collect, /nonempty/);
        fs.writeFileSync(fromPortable, 'distinct portable bytes');
        const extraLink = path.join(standalone, 'alias');
        fs.linkSync(fromPortable, extraLink);
        assert.throws(collect, /single-link/);
        fs.unlinkSync(extraLink);
        fs.writeFileSync(toMetadata, 'occupied');
        assert.throws(collect, /occupied Windows staging output/);
        assert.equal(fs.readFileSync(toMetadata, 'utf8'), 'occupied');
        assert.equal(fs.existsSync(toSetup), false);
        fs.unlinkSync(toMetadata);
        assert.match(collect(), /RELAI_WINDOWS_COLLECTION=rust files=4/);
        for (const name of [names.installer, names.portable, names.blockmap, names.metadata]) {
          const output = path.join(releaseStage, name);
          assert.equal(fs.lstatSync(output).nlink, 1);
          assert.deepEqual(fs.readFileSync(output), fs.readFileSync(path.join(name === names.portable ? standalone : nsis, name)));
        }
        assert.equal(fs.existsSync(path.join(releaseStage, 'builder-debug.yml')), false);
        const verify = () => verifyWindowsFeedConsumer({ directory: releaseStage, resources, version, manifest });
        await verify();
        fs.writeFileSync(toSetup, Buffer.alloc(setup.length, 1));
        await assert.rejects(verify, /block map does not describe/);
        assert.deepEqual(fs.readFileSync(path.join(nsis, names.installer)), setup);
      }
      fs.writeFileSync(result, expectedBytes.replace('prerelease', 'draft'));
      assert.throws(() => verifyWindowsUpdaterConfig({ resources, manifest }), /configuration changed/);
    }

    // The Linux producer only reads the fixed private Cargo output. Inert
    // ELF fixtures exercise staging and the package's independent verifier.
    if (process.platform === 'linux' && process.arch === 'x64') {
      const { execFileSync } = await import('node:child_process');
      const { createHash } = await import('node:crypto');
      const { verifyDesktopBackend } = await import('../scripts/build-desktop-backend.mjs');
      const executable = path.resolve(targetDirectory, 'release', 'relai-appimage-feed');
      const work = fs.realpathSync(temporaryRoot);
      const output = path.join(work, 'Linux desktop output Ω');
      const release = path.join(work, 'x86_64-unknown-linux-gnu', 'release');
      const cargoOutput = path.join(release, 'relai-mcp');
      const assetPath = 'bin/relai-native/desktop-backend/relai-mcp';
      const installed = path.join(output, assetPath);
      const elf = Buffer.alloc(512);
      elf.write('\x7fELF\x02\x01'); elf.writeUInt16LE(62, 18);
      const receipt = () => ({ assetPath, size: elf.length, sha256: createHash('sha256').update(elf).digest('hex') });
      const stage = (root = output, sha = receipt().sha256) => JSON.parse(execFileSync(executable,
        ['--linux-desktop-backend', root, sha], { cwd: work, encoding: 'utf8', stdio: 'pipe' }));
      fs.mkdirSync(release, { recursive: true });
      fs.mkdirSync(output);
      fs.writeFileSync(cargoOutput, elf, { mode: 0o600 });
      assert.throws(() => stage(), /missing Linux backend execute permission/);
      fs.chmodSync(cargoOutput, 0o700);
      const alias = path.join(release, 'cargo-deps-alias');
      fs.linkSync(cargoOutput, alias);
      assert.throws(() => stage(output, '0'.repeat(64)), /does not match the measured Cargo output/);
      assert.equal(fs.existsSync(path.join(output, 'bin')), false, 'reject stale input before creating output');
      assert.deepEqual(stage(), receipt());
      verifyDesktopBackend(output, receipt());
      assert.equal(fs.statSync(cargoOutput).mode & 0o777, 0o700, 'Cargo alias permissions must not change');
      assert.equal(fs.statSync(installed).mode & 0o777, 0o755);
      assert.equal(fs.statSync(installed).nlink, 1);
      const before = fs.statSync(installed, { bigint: true });
      assert.deepEqual(stage(), receipt());
      assert.equal(fs.statSync(installed, { bigint: true }).ino, before.ino, 'preserve identical output');
      const previous = Buffer.from(elf);
      elf[256] = 1;
      fs.writeFileSync(cargoOutput, elf);
      const link = path.join(work, 'linked-linux-output');
      fs.linkSync(installed, link);
      assert.throws(() => stage(), /linked Linux backend slot/);
      fs.unlinkSync(link);
      const extra = path.join(path.dirname(installed), '.build-1.tmp');
      fs.writeFileSync(extra, 'unrelated');
      assert.throws(() => stage(), /unexpected Linux desktop backend resource/);
      assert.equal(fs.readFileSync(extra, 'utf8'), 'unrelated');
      fs.unlinkSync(extra);
      const other = path.join(work, 'linked-linux-parents');
      fs.mkdirSync(other);
      fs.symlinkSync(path.join(output, 'bin'), path.join(other, 'bin'));
      assert.throws(() => stage(other));
      fs.renameSync(installed, link);
      fs.symlinkSync(link, installed);
      assert.throws(() => stage(), /invalid Linux backend slot/);
      assert.deepEqual(fs.readFileSync(link), previous);
      fs.unlinkSync(installed);
      fs.renameSync(link, installed);
      fs.unlinkSync(cargoOutput);
      fs.symlinkSync(alias, cargoOutput);
      assert.throws(() => stage());
      fs.unlinkSync(cargoOutput);
      fs.linkSync(alias, cargoOutput);
      elf.writeUInt16LE(183, 18);
      fs.writeFileSync(cargoOutput, elf);
      assert.throws(() => stage(), /expected Linux x64/);
      fs.truncateSync(cargoOutput, 64 * 1024 * 1024 + 1);
      assert.throws(() => stage(), /invalid Linux backend size/);
      elf.writeUInt16LE(62, 18);
      fs.writeFileSync(cargoOutput, elf);
      assert.deepEqual(fs.readFileSync(installed), previous);
      const original = fs.openSync(installed, 'r');
      try {
        assert.deepEqual(stage(), receipt());
        assert.deepEqual(fs.readFileSync(original), previous, 'replace the old file rather than modifying it');
      } finally { fs.closeSync(original); }
      verifyDesktopBackend(output, receipt());
      assert.deepEqual(fs.readFileSync(installed), elf);
      assert.deepEqual(fs.readdirSync(path.dirname(installed)), ['relai-mcp']);
      console.log('Linux desktop backend staging: Cargo aliases, ELF, unchanged, replacement and output custody passed.');
    }

    // Ordinary Linux release stages the probe and build receipt together.
    // Never execute these inert ELF bytes or touch the checkout's bin/.
    if (process.platform === 'linux' && process.arch === 'x64') {
      const { execFileSync } = await import('node:child_process');
      const { createHash } = await import('node:crypto');
      const { SYSTEM_GIT_PROBE_BINARY_PATH, SYSTEM_GIT_PROBE_MANIFEST_PATH, verifySystemGitProbe } =
        await import('../scripts/build-system-git-probe.mjs');
      const executable = path.resolve(targetDirectory, 'release', 'relai-appimage-feed');
      const stage = path.join(fs.realpathSync(temporaryRoot), 'Linux probe Ω');
      const source = path.join(stage, '.system-git-probe');
      const resources = path.join(stage, 'linux-unpacked', 'resources');
      const binary = path.join(source, SYSTEM_GIT_PROBE_BINARY_PATH);
      const receiptFile = path.join(source, SYSTEM_GIT_PROBE_MANIFEST_PATH);
      const output = path.join(resources, SYSTEM_GIT_PROBE_BINARY_PATH);
      const leaf = path.dirname(output), parent = path.dirname(leaf);
      const elf = Buffer.alloc(256);
      elf.write('\x7fELF\x02\x01\x01'); elf.writeUInt16LE(3, 16); elf.writeUInt16LE(62, 18);
      const receipt = () => ({ schemaVersion: 1, platform: 'linux', arch: 'x64', binary: path.basename(binary),
        sha256: createHash('sha256').update(elf).digest('hex'), size: elf.length });
      const place = (sha = receipt().sha256) => execFileSync(executable, ['--linux-system-git-probe', stage, sha],
        { encoding: 'utf8', stdio: 'pipe' });
      const seed = () => {
        fs.writeFileSync(binary, elf); fs.chmodSync(binary, 0o755);
        fs.writeFileSync(receiptFile, JSON.stringify(receipt()) + '\n'); fs.chmodSync(receiptFile, 0o644);
      };
      fs.mkdirSync(path.dirname(binary), { recursive: true, mode: 0o755 });
      fs.mkdirSync(parent, { recursive: true, mode: 0o755 });
      fs.mkdirSync(path.join(parent, 'desktop-backend'));
      seed();
      verifySystemGitProbe(source, receipt());
      assert.throws(() => place('0'.repeat(64)), /Linux probe digest mismatch/);
      fs.appendFileSync(receiptFile, '\n');
      assert.throws(() => place(), /Linux probe manifest mismatch/);
      seed();
      fs.chmodSync(receiptFile, 0o666);
      assert.throws(() => place(), /invalid Linux probe file/);
      fs.chmodSync(receiptFile, 0o644);
      const link = path.join(stage, 'linked-probe');
      fs.linkSync(binary, link);
      assert.throws(() => place(), /invalid Linux probe file/);
      fs.unlinkSync(link);
      fs.renameSync(receiptFile, link);
      fs.symlinkSync(link, receiptFile);
      assert.throws(() => place());
      fs.unlinkSync(receiptFile);
      fs.renameSync(link, receiptFile);
      elf.writeUInt16LE(183, 18);
      seed();
      assert.throws(() => place(), /expected Linux x64 probe/);
      elf.writeUInt16LE(62, 18);
      seed();
      fs.renameSync(parent, link);
      fs.symlinkSync(link, parent);
      assert.throws(() => place());
      fs.unlinkSync(parent);
      fs.renameSync(link, parent);
      assert.deepEqual(fs.readdirSync(parent), ['desktop-backend'], 'no partial probe directory on failed preflight');
      fs.mkdirSync(leaf);
      assert.throws(() => place(), /occupied Linux probe directory/);
      assert.deepEqual(fs.readdirSync(leaf), []);
      fs.rmdirSync(leaf);
      assert.match(place(), /RELAI_LINUX_SYSTEM_GIT_PROBE=rust/);
      verifySystemGitProbe(resources, receipt());
      verifySystemGitProbe(source, receipt());
      assert.deepEqual(fs.readdirSync(leaf).sort(), [path.basename(receiptFile), path.basename(binary)]);
      assert.deepEqual(fs.readdirSync(parent).sort(), ['desktop-backend', 'linux-x64']);
      assert.throws(() => place(), /occupied Linux probe directory/);
      fs.writeFileSync(output, Buffer.alloc(elf.length));
      assert.throws(() => verifySystemGitProbe(resources, receipt()), /differs from build receipt/);
      verifySystemGitProbe(source, receipt());
      console.log('Linux system Git probe verified: exact receipt, ELF, modes, links and exclusive pair staging.');
    }

    // The same utility just used for the release configuration also owns
    // Windows desktop-backend staging. Inert PE bytes are never executed.
    {
      const { execFileSync } = await import('node:child_process');
      const { createHash } = await import('node:crypto');
      const executable = path.resolve(targetDirectory, 'release', 'relai-appimage-feed' + (process.platform === 'win32' ? '.exe' : ''));
      const work = fs.realpathSync(temporaryRoot);
      const output = path.join(work, 'desktop output Ω');
      const release = path.join(work, 'x86_64-pc-windows-msvc', 'release');
      const cargoOutput = path.join(release, 'relai-mcp.exe');
      const assetPath = 'bin/relai-native/desktop-backend/relai-mcp.exe';
      const installed = path.join(output, assetPath);
      fs.mkdirSync(release, { recursive: true });
      fs.mkdirSync(output);
      const pe = Buffer.alloc(512);
      pe.write('MZ'); pe.writeUInt32LE(128, 60); pe.write('PE', 128); pe.writeUInt16LE(0x8664, 132);
      const receipt = () => ({ assetPath, size: pe.length, sha256: createHash('sha256').update(pe).digest('hex') });
      const stage = (root = output, sha = receipt().sha256) => JSON.parse(execFileSync(executable,
        ['--windows-desktop-backend', root, sha], { cwd: work, encoding: 'utf8', stdio: 'pipe', windowsHide: true }));
      fs.writeFileSync(cargoOutput, pe);
      fs.linkSync(cargoOutput, path.join(release, 'cargo-deps-alias'));
      assert.throws(() => stage(output, '0'.repeat(64)), /does not match the measured Cargo output/);
      assert.equal(fs.existsSync(path.join(output, 'bin')), false, 'stale source cannot create the destination');
      assert.deepEqual(stage(), receipt());
      assert.deepEqual(fs.readFileSync(installed), pe);
      assert.equal(fs.statSync(installed).nlink, 1);
      const before = fs.statSync(installed, { bigint: true });
      assert.deepEqual(stage(), receipt());
      assert.equal(fs.statSync(installed, { bigint: true }).ino, before.ino, 'identical payload must not be replaced');
      const previous = Buffer.from(pe);
      pe[256] = 1;
      fs.writeFileSync(cargoOutput, pe);
      const link = path.join(work, 'linked-output');
      fs.linkSync(installed, link);
      assert.throws(() => stage(), /linked Windows backend slot|single-link staging artifact/);
      fs.unlinkSync(link);
      const extra = path.join(path.dirname(installed), '.build-1.tmp');
      fs.writeFileSync(extra, 'unrelated temporary');
      assert.throws(() => stage(), /unexpected Windows desktop backend resource/);
      assert.equal(fs.readFileSync(extra, 'utf8'), 'unrelated temporary');
      assert.deepEqual(fs.readFileSync(installed), previous);
      fs.unlinkSync(extra);
      pe.writeUInt16LE(0x014c, 132);
      fs.writeFileSync(cargoOutput, pe);
      assert.throws(() => stage(), /expected Windows x64/);
      fs.truncateSync(cargoOutput, 64 * 1024 * 1024 + 1);
      assert.throws(() => stage(), /invalid Windows backend size/);
      assert.deepEqual(fs.readFileSync(installed), previous);
      pe.writeUInt16LE(0x8664, 132);
      fs.writeFileSync(cargoOutput, pe);
      const other = path.join(work, 'linked-parents');
      fs.mkdirSync(other);
      fs.symlinkSync(path.join(output, 'bin'), path.join(other, 'bin'), 'junction');
      assert.throws(() => stage(other));
      if (process.platform !== 'win32') {
        fs.renameSync(installed, link);
        fs.symlinkSync(link, installed);
        assert.throws(() => stage(), /invalid Windows backend slot/);
        assert.deepEqual(fs.readFileSync(link), previous);
        fs.unlinkSync(installed);
        fs.renameSync(link, installed);
      }
      assert.deepEqual(fs.readdirSync(path.dirname(installed)), ['relai-mcp.exe']);
      assert.deepEqual(fs.readFileSync(installed), previous);
      assert.deepEqual(stage(), receipt());
      assert.deepEqual(fs.readFileSync(installed), pe);
      assert.deepEqual(fs.readdirSync(path.dirname(installed)), ['relai-mcp.exe']);
      console.log('Windows desktop backend staging: Cargo links, unchanged, replacement, invalid input and output custody passed.');
    }

    // electron-updater selects one singleton from process.resourcesPath.
    // Give each installed layout a fresh process. Only Electron's version
    // and packaged flag are supplied; never check, download or install.
    const { execFileSync } = await import('node:child_process');
    const inspectClient = (resources, client) => {
      if (process.platform !== 'linux') return;
      const result = execFileSync(process.execPath, ['--input-type=commonjs', '-e', `
        process.resourcesPath = process.argv[1];
        require.cache[require.resolve('electron')] = { exports: {
          app: { isPackaged: true, getVersion: () => process.argv[2] }
        } };
        const { autoUpdater } = require('electron-updater');
        autoUpdater.configOnDisk.value.then(config =>
          console.log(JSON.stringify({ client: autoUpdater.constructor.name, config })));
      `, resources, version], { cwd: path.join(root, 'electron'), encoding: 'utf8' });
      assert.deepEqual(JSON.parse(result), { client, config: expected });
    };
    const linuxBytes = [
      'owner: Kyne0328',
      'repo: rel-ai-chatgpt-web-harness',
      'provider: github',
      'releaseType: prerelease',
      'updaterCacheDirName: rel-ai-mcp-launcher-updater',
      ''
    ].join('\n');
    for (const mode of ['unpacked', 'appimage-only', 'dual']) {
      const appDirectory = path.join(temporaryRoot, mode, 'linux-unpacked');
      const resources = path.join(appDirectory, 'resources');
      const yaml = path.join(resources, 'app-update.yml');
      const marker = path.join(resources, 'package-type');
      const options = { appDirectory, targetDirectory, version, manifest };
      fs.mkdirSync(resources, { recursive: true });
      // afterPack runs once per Linux build, before the archive targets
      // select their updater client from the same prepackaged resources.
      const context = { electronPlatformName: 'linux', appOutDir: appDirectory, packager: { appInfo: { version } } };
      const manifestPath = path.join(resources, 'package.json');
      const receiptPath = path.join(resources, 'build-provenance.json');
      const source = { version, sourceRevision: 'a'.repeat(mode === 'unpacked' ? 64 : 40),
        sourceFingerprint: 'b'.repeat(64), dirty: mode === 'unpacked' };
      const stage = (patch = {}, env = {}) => writeBuildProvenance(context, {
        ...process.env, REL_AI_LINUX_BUILD_TARGET: targetDirectory,
        REL_AI_BUILD_PROVENANCE: JSON.stringify({ ...source, ...patch }), ...env
      });
      if (mode === 'unpacked') {
        fs.writeFileSync(manifestPath, JSON.stringify({ name: 'other', version }));
        assert.throws(() => stage(), /Linux build package identity changed/);
        fs.writeFileSync(manifestPath, JSON.stringify({ name: 'rel-ai-mcp', version: '0.0.0-wrong' }));
        assert.throws(() => stage(), /Linux build package identity changed/);
        assert.throws(() => stage({ version: '0.0.0-wrong' }), /does not match the packaged version/);
        assert.throws(() => stage({ builtAt: '2026-01-01T00:00:00.000Z' }), /does not match the packaged version/);
        assert.throws(() => stage({ sourceRevision: 'x'.repeat(40) }), /invalid source digest/);
        assert.throws(() => stage({ sourceFingerprint: '0'.repeat(63) }), /invalid source digest/);
        assert.throws(() => stage({ dirty: 'false' }), /missing checkout state/);
        assert.throws(() => stage({}, { REL_AI_LINUX_BUILD_TARGET: '' }), /guarded Rel.AI Linux/);
        assert.throws(() => stage({}, { PATH: path.join(temporaryRoot, 'missing-cargo') }), /ENOENT/);
        if (process.platform === 'linux') {
          fs.renameSync(manifestPath, manifestPath + '.old');
          fs.writeFileSync(manifestPath + '.old', JSON.stringify({ name: 'rel-ai-mcp', version }));
          fs.symlinkSync('package.json.old', manifestPath);
          assert.throws(() => stage(), 'Linux provenance must reject a symlinked package identity');
          fs.unlinkSync(manifestPath);
        }
        assert.equal(fs.existsSync(receiptPath), false, 'no Linux provenance fallback after owner failure');
      }
      fs.writeFileSync(manifestPath, JSON.stringify({ name: 'rel-ai-mcp', version }));
      stage();
      const bytes = fs.readFileSync(receiptPath, 'utf8');
      const { builtAt } = JSON.parse(bytes);
      assert.equal(new Date(builtAt).toISOString(), builtAt);
      assert.equal(bytes, JSON.stringify({ schemaVersion: 1, version, builtAt, ...source }, null, 2) + '\n');
      assert.throws(() => stage(), 'the next seal cannot replace an occupied Linux provenance slot');
      const build = readBuildStatus({ app: { isPackaged: true, getVersion: () => version }, resourcesPath: resources });
      const runtime = createRuntimeBuildIdentityReader({ packageRoot: resources, expectedVersion: version })();
      for (const record of [build, runtime]) {
        assert.equal(record.buildId, source.sourceFingerprint.slice(0, 12));
        assert.equal(record.sourceRevision, source.sourceRevision);
        assert.equal(record.sourceFingerprint, source.sourceFingerprint);
      }
      assert.equal(build.sourceDirty, source.dirty);
      assert.equal(runtime.dirty, source.dirty);
      const verifyAppImage = await stageLinuxUpdaterConfig(options);
      assert.equal(fs.readFileSync(yaml, 'utf8'), linuxBytes);
      assert.equal(fs.existsSync(marker), false);
      inspectClient(resources, 'AppImageUpdater');
      verifyAppImage();
      if (process.platform === 'linux' && mode !== 'unpacked') {
        // Inert Type 2 bytes with the same differential trailer shape as the
        // archive builder. No image is executed or installer launched.
        const { deflateRawSync } = await import('node:zlib');
        const { releaseArtifactNames } = await import('../scripts/release-artifacts.mjs');
        const { verifyLinuxFeedConsumer } = await import('../scripts/verify-updater-artifacts.mjs');
        const executable = path.resolve(targetDirectory, 'release', 'relai-appimage-feed');
        const staging = fs.realpathSync(path.dirname(appDirectory));
        const output = path.join(staging, '.artifact-targets', 'linux-output');
        const names = releaseArtifactNames(version);
        const dual = mode === 'dual', flags = dual ? ['--include-deb'] : [];
        const artifacts = [names.linuxAppImage, ...(dual ? [names.linuxDeb] : []), names.linuxMetadata];
        const image = path.join(output, names.linuxAppImage);
        const installed = path.join(staging, names.linuxAppImage);
        const metadata = path.join(staging, names.linuxMetadata);
        const body = Buffer.alloc(256);
        body.write('\x7fELF\x02\x01\x01\x00AI\x02'); body.writeUInt16LE(62, 18);
        const map = deflateRawSync(JSON.stringify({ version: '2', files: [
          // Independent BLAKE2b-144 vectors for two unequal chunks, in order.
          { name: 'file', offset: 0, sizes: [105, 151], checksums: ['zSlGapbooEKpVSdunyZ4LMRk', 'D0SMfOTfOSHYAczFuZ2pKCJZ'] }
        ] }));
        const trailer = Buffer.alloc(4);
        trailer.writeUInt32BE(map.length);
        fs.mkdirSync(output, { recursive: true });
        fs.writeFileSync(image, Buffer.concat([body, map, trailer]));
        fs.chmodSync(image, 0o751);
        if (dual) fs.writeFileSync(path.join(output, names.linuxDeb), 'Inert stock DEB fixture');
        fs.writeFileSync(path.join(output, 'builder-debug.yml'), 'not a release artifact');
        execFileSync(executable, [output, version, ...flags], { stdio: 'pipe' });
        const collect = (args = flags) => execFileSync(executable, ['--linux-collect', staging, version, ...args],
          { encoding: 'utf8', stdio: 'pipe' });
        const verify = () => verifyLinuxFeedConsumer({
          directory: staging, resources, version, includeDeb: dual, publish: manifest.build.publish[0]
        });
        assert.throws(() => collect(['--other']), /unexpected Linux collection mode/);
        if (!dual) assert.throws(() => collect(['--include-deb']), 'missing DEB must fail before any write');
        fs.writeFileSync(metadata, 'occupied');
        assert.throws(() => collect(), /occupied Linux staging output/);
        assert.equal(fs.readFileSync(metadata, 'utf8'), 'occupied');
        fs.unlinkSync(metadata);
        const alias = path.join(output, 'alias');
        fs.linkSync(image, alias);
        assert.throws(() => collect(), /single-link Linux release artifact/);
        fs.unlinkSync(alias);
        fs.renameSync(image, alias);
        fs.symlinkSync(alias, image);
        assert.throws(() => collect());
        fs.unlinkSync(image);
        fs.renameSync(alias, image);
        fs.renameSync(output, output + '.original');
        fs.symlinkSync(output + '.original', output);
        assert.throws(() => collect());
        fs.unlinkSync(output);
        fs.renameSync(output + '.original', output);
        assert.equal(fs.existsSync(installed), false, 'preflight failures must preserve private input and output');
        assert.match(collect(), /RELAI_LINUX_ARTIFACT_COLLECTION=rust/);
        assert.equal(fs.statSync(installed).mode & 0o777, 0o751);
        assert.equal(fs.existsSync(path.join(staging, names.linuxDeb)), dual);
        assert.equal(fs.existsSync(path.join(staging, 'builder-debug.yml')), false);
        for (const name of artifacts) {
          const collected = path.join(staging, name);
          assert.deepEqual(fs.readFileSync(collected), fs.readFileSync(path.join(output, name)));
          assert.equal(fs.statSync(collected).nlink, 1);
        }
        await verify();
        // Run release.yml's actual post-promotion command, not the native
        // candidate mode. Local stock dual feeds remain valid only above.
        const preflight = (env = {}) => execFileSync(process.execPath, [
          path.join(root, 'scripts', 'verify-updater-artifacts.mjs'), '--platform', 'linux', '--dir', staging
        ], { encoding: 'utf8', stdio: 'pipe', env: { ...process.env, CARGO_TARGET_DIR: targetDirectory, ...env } });
        if (dual) {
          assert.throws(preflight, /feed does not describe the exact artifact/);
        } else {
          assert.equal(preflight().trim(), 'Updater artifact contract verified for ' + names.linuxAppImage + '.');
          assert.throws(() => preflight({ PATH: path.join(temporaryRoot, 'missing-cargo') }), /ENOENT/);
          const emptyOwner = path.join(temporaryRoot, 'empty-owner');
          fs.mkdirSync(emptyOwner);
          fs.writeFileSync(path.join(emptyOwner, 'cargo'), '#!/bin/sh\nexit 0\n', { mode: 0o700 });
          assert.throws(() => preflight({ PATH: emptyOwner }), /invalid Rust Linux updater preflight receipt/);
          const feed = fs.readFileSync(metadata, 'utf8');
          for (const invalid of [
            feed.replace('\nsha512: ', '\nsha512: changed'),
            feed.replace('    size: ', '    size: 9'),
            feed.replace('    blockMapSize: ', '    blockMapSize: 9'),
            feed.replace(/^ +blockMapSize: .+\n/m, ''),
            feed.replace('linux-x64', 'linux-arm64'),
            feed.replace('version: ', 'version: 9'),
            feed + 'unexpected: true\n'
          ]) {
            assert.notEqual(invalid, feed);
            fs.writeFileSync(metadata, invalid);
            assert.throws(preflight, /feed does not describe the exact artifact/);
          }
          fs.writeFileSync(metadata, feed);
        }
        assert.throws(() => collect(), /occupied Linux staging output/);
        const changed = fs.readFileSync(installed);
        changed[body.length - 1] ^= 1;
        fs.writeFileSync(installed, changed);
        await assert.rejects(verify, /Linux updater target or digest mismatch/);
        if (!dual) {
          const staleMap = /AppImage differential block map does not describe the final archive/;
          assert.throws(preflight, staleMap);
          const { createHash } = await import('node:crypto');
          const sha512 = bytes => createHash('sha512').update(bytes).digest('base64');
          const rebound = fs.readFileSync(metadata, 'utf8').replaceAll(sha512(fs.readFileSync(image)), sha512(changed));
          assert.equal(rebound.split(sha512(changed)).length, 3);
          fs.writeFileSync(metadata, rebound);
          assert.throws(preflight, staleMap);
          assert.throws(() => execFileSync(executable, [staging, version, '--verify-native-appimage-feed'],
            { stdio: 'pipe' }), staleMap);
          assert.equal(fs.readFileSync(metadata, 'utf8'), rebound);
          fs.unlinkSync(metadata);
          assert.throws(() => execFileSync(executable, [staging, version], { stdio: 'pipe' }), staleMap);
          assert.equal(fs.existsSync(metadata), false, 'do not write a feed for a stale map');
        }
        assert.notDeepEqual(fs.readFileSync(image), changed);
        console.log('Linux private collection verified: ' + mode + ', exact feed, modes, links, no-clobber and tamper.');
      }
      if (mode === 'dual') {
        const verifyDeb = await stageLinuxUpdaterConfig({ ...options, deb: true });
        assert.equal(fs.readFileSync(yaml, 'utf8'), linuxBytes);
        assert.equal(fs.readFileSync(marker, 'utf8'), 'deb');
        inspectClient(resources, 'DebUpdater');
        verifyDeb();
        assert.throws(verifyAppImage, /package-type/);
        fs.writeFileSync(marker, 'rpm');
        assert.throws(verifyDeb, /package-type/);
      } else if (mode === 'unpacked') {
        fs.writeFileSync(yaml, linuxBytes.replace('prerelease', 'draft'));
        assert.throws(verifyAppImage, /configuration changed/);
      } else {
        fs.renameSync(yaml, yaml + '.previous');
        fs.writeFileSync(yaml, linuxBytes);
        assert.throws(verifyAppImage, /replaced/);
      }
      assert.equal(fs.readFileSync(receiptPath, 'utf8'), bytes, 'target staging must preserve Linux build identity');
    }
    console.log('Linux provenance verified: unpacked, AppImage only, dual target and both installed readers.');
    console.log('Linux updater identity verified: unpacked, AppImage only, AppImage before stock DEB.');
  } finally {
    fs.rmSync(temporaryRoot, { recursive: true, force: true });
  }

  const packageScript = fs.readFileSync(path.join(root, 'scripts', 'electron-package.mjs'), 'utf8');
  const unpacked = packageScript.indexOf('stageWindowsUpdaterConfig({ appDirectory: unpackedDirectory');
  const portableClone = packageScript.indexOf("'--windows-portable-input'");
  assert.ok(!packageScript.includes('fs.cpSync(prepackaged, portablePrepackaged'), 'no Node copy fallback');
  const updaterWrite = packageScript.indexOf('stageWindowsUpdaterConfig({ appDirectory: prepackaged');
  const artifactBuild = packageScript.indexOf("'--windows-archives'");
  assert.ok(!packageScript.includes('runNodeAsync('), 'no JS Windows archive coordinator');
  assert.ok(unpacked >= 0 && unpacked < portableClone,
    'the ordinary unpacked Windows build must use the same Rust producer');
  assert.ok(portableClone >= 0 && updaterWrite > portableClone,
    'the portable working copy must be cloned before app-update.yml is added');
  assert.ok(artifactBuild > updaterWrite,
    'app-update.yml must be written before the NSIS artifact is built');

  console.log('Windows updater configuration packaging tests passed.');
}
await case_electron_updater_config_unit();

// Formerly local-protocol-unit.mjs
async function case_local_protocol_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("../electron/local-protocol.js");
    const { installLocalProtocol, localRendererUrl, resolveLocalRendererPath } = __m4;
  
  const root = path.resolve('electron/renderer');
  
  assert.equal(localRendererUrl('splash.html'), 'relai-app://renderer/splash.html');
  assert.equal(localRendererUrl('wizard.html', { recovery: 1 }), 'relai-app://renderer/wizard.html?recovery=1');
  assert.throws(() => localRendererUrl('../splash.html'), /file name/);
  assert.equal(resolveLocalRendererPath('relai-app://renderer/splash.html?ignored=1', root), path.join(root, 'splash.html'));
  for (const target of [
    'file:///tmp/splash.html',
    'relai-app://other/splash.html',
    'relai-app://renderer/../main.js',
    'relai-app://renderer/%2e%2e/main.js',
    'relai-app://renderer/unknown.json',
    'https://renderer/splash.html'
  ]) assert.equal(resolveLocalRendererPath(target, root), '');
  
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-local-protocol-'));
  try {
    fs.writeFileSync(path.join(temp, 'splash.html'), '<main>ready</main>');
    const fontBytes = Buffer.from([0x77, 0x4f, 0x46, 0x32]);
    fs.writeFileSync(path.join(temp, 'fixture.woff2'), fontBytes);
    let handler = null;
    const protocol = {
      handle(scheme, callback) {
        assert.equal(scheme, 'relai-app');
        handler = callback;
      }
    };
    assert.equal(installLocalProtocol(protocol, temp), true);
    assert.equal(installLocalProtocol(protocol, temp), false, 'the same protocol object must not register twice');
  
    const existing = await handler({ url: 'relai-app://renderer/splash.html' });
    assert.equal(existing.status, 200);
    assert.equal(existing.headers.get('content-type'), 'text/html; charset=utf-8');
    assert.equal(await existing.text(), '<main>ready</main>');

    const font = await handler({ url: 'relai-app://renderer/fixture.woff2' });
    assert.equal(font.status, 200);
    assert.equal(font.headers.get('content-type'), 'font/woff2');
    assert.deepEqual(Buffer.from(await font.arrayBuffer()), fontBytes);
    assert.equal(resolveLocalRendererPath('relai-app://renderer/../fixture.woff2', temp), '', 'font support must retain the renderer-root boundary');
  
    const missing = await handler({ url: 'relai-app://renderer/missing.html' });
    assert.equal(missing.status, 404, 'missing allow-listed renderer files must fail through the async read path');
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
  
  console.log('Local Electron protocol tests passed.');
}
await case_local_protocol_unit();

// Formerly notification-wording-unit.mjs
async function case_notification_wording_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("../electron/tool-sleep-blocker.js");
    const { buildCompletionNotification, buildFailureNotification, cleanNotificationText, truncateNotificationText } = __m1;
  
  assert.equal(cleanNotificationText('  line one\n  line two  '), 'line one line two');
  assert.equal(truncateNotificationText('abcdef', 4), 'abc…');
  
  const failure = buildFailureNotification({
    operation: 'Running release checks',
    workspace: 'rel-ai-mcp',
    error: 'Lint failed\nOpen the dashboard for details.'
  });
  assert.ok(String(failure.title || '').trim(), 'failure notification must have a title');
  assert.match(failure.body, /Running release checks/);
  assert.match(failure.body, /rel-ai-mcp/);
  assert.doesNotMatch(failure.body, /Lint failed|Open the dashboard for details/, 'native alerts should not expose raw technical failure text');
  assert.match(failure.body, /Open Rel\.AI for details and recovery options/);
  assert.doesNotMatch(failure.title, /Rel\.AI MCP|Electron/i, 'the OS already supplies the application identity');
  
  const completion = buildCompletionNotification({
    workspace: 'rel-ai-mcp',
    summary: 'Improved desktop notifications and application identity.',
    validationLevel: 'release',
    validationStatus: 'not_run'
  });
  assert.ok(String(completion.title || '').trim(), 'completion notification must have a title');
  assert.match(completion.body, /Improved desktop notifications and application identity\./);
  assert.match(completion.body, /rel-ai-mcp/);
  assert.doesNotMatch(completion.body, /checks passed/i);
  assert.doesNotMatch(completion.body, /completion reported|ChatGPT explicitly/i);
  
  const longSummary = 'x'.repeat(1000);
  const longCompletion = buildCompletionNotification({
    workspace: 'workspace',
    summary: longSummary,
    validationLevel: 'standard',
    validationStatus: 'passed'
  });
  assert.ok(longCompletion.body.length < longSummary.length, 'notification truncation must reduce an oversized summary');
  assert.match(longCompletion.body, /Final standard checks passed\.$/, 'validation result must remain visible');
  
  console.log('Notification wording tests passed.');
}
await case_notification_wording_unit();

// Formerly tunnel-log-parser-unit.mjs
async function case_tunnel_log_parser_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("../electron/tunnel-log-parser.js");
    const { createTunnelLogParser, normalizeTunnelLogRecord } = __m1;
  
  const entries = [];
  const parser = createTunnelLogParser({
    onEntry: entry => entries.push(entry),
    now: () => '2026-08-16T05:00:00.000Z'
  });
  
  parser.write('{"time":"2026-08-16T12:39:08+08:00","level":"WARN","msg":"poll failed; back');
  parser.write('ing off","component":"controlplane","error":"unexpected EOF","retry_in_ms":10000}');
  parser.write('{"level":"INFO","msg":"provided","component":"mcpclient"}\nplain fallback line\n');
  parser.flush();
  
  assert.equal(entries.length, 3, 'fragmented, concatenated, and plain records must each produce one event');
  assert.equal(entries[0].code, 'tunnel_connection_interrupted');
  assert.equal(entries[0].level, 'warning');
  assert.equal(entries[0].component, 'controlplane');
  assert.equal(entries[0].details.retryInMs, 10000);
  assert.equal(entries[0].details.lastError, 'unexpected EOF');
  assert.equal(entries[1].level, 'debug', 'dependency-injection startup noise must be demoted');
  assert.equal(entries[2].message, 'plain fallback line');
  
  const rejected = normalizeTunnelLogRecord(JSON.stringify({
    time: '2026-08-16T13:17:00.255+08:00',
    level: 'ERROR',
    msg: 'request failed',
    component: 'controlplane',
    status_code: 401,
    error: 'Authorization: Bearer secret-token sk-runtime-secret-123456'
  }));
  assert.equal(rejected.code, 'tunnel_authentication_failed');
  assert.equal(rejected.message, 'OpenAI rejected the tunnel runtime API key.');
  assert.equal(rejected.details.httpStatus, 401);
  assert.doesNotMatch(JSON.stringify(rejected), /secret-token|sk-runtime-secret/);
  
  const denied = normalizeTunnelLogRecord('{"level":"ERROR","msg":"forbidden","component":"controlplane","status_code":403}');
  assert.equal(denied.code, 'tunnel_access_denied');
  const missing = normalizeTunnelLogRecord('{"level":"ERROR","msg":"tunnel lookup failed","component":"controlplane","status_code":404}');
  assert.equal(missing.code, 'tunnel_not_found');
  const deadline = normalizeTunnelLogRecord('{"level":"WARN","msg":"command response deadline reached; dropping without posting a response","component":"dispatcher"}');
  assert.equal(deadline.code, 'tunnel_response_deadline');
  const upstream = normalizeTunnelLogRecord('{"level":"ERROR","msg":"dispatcher received MCP upstream error; posted error response to control plane","component":"dispatcher","status_code":502}');
  assert.equal(upstream.code, 'tunnel_upstream_5xx');
  assert.equal(upstream.details.httpStatus, 502);
  
  console.log('Tunnel log parser normalizes fragmented structured output safely.');
}
await case_tunnel_log_parser_unit();

// Formerly window-chrome-unit.mjs
async function case_window_chrome_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("../electron/window-chrome.js");
    const { dashboardWindowChrome, dashboardWindowChromeState } = __m1;
  
  const windows = dashboardWindowChrome('win32');
  assert.equal(windows.platform, 'win32');
  assert.equal(windows.customTitleBar, true);
  assert.equal(windows.controls, 'native');
  assert.equal(windows.windowOptions.frame, false);
  assert.equal(windows.windowOptions.thickFrame, true);
  assert.equal(windows.windowOptions.titleBarStyle, 'hidden');
  assert.deepEqual(windows.windowOptions.titleBarOverlay, { color: '#111613', symbolColor: '#f2f6f2', height: 40 });
  assert.equal(windows.windowOptions.hasShadow, true);
  assert.equal(windows.windowOptions.roundedCorners, true);
  
  const macos = dashboardWindowChrome('darwin');
  assert.equal(macos.platform, 'darwin');
  assert.equal(macos.customTitleBar, true);
  assert.equal(macos.controls, 'native');
  assert.equal(macos.windowOptions.titleBarStyle, 'hiddenInset');
  assert.deepEqual(macos.windowOptions.trafficLightPosition, { x: 14, y: 13 });
  assert.equal(Object.hasOwn(macos.windowOptions, 'frame'), false);
  
  const linux = dashboardWindowChrome('linux');
  assert.equal(linux.platform, 'linux');
  assert.equal(linux.customTitleBar, false);
  assert.equal(linux.controls, 'native');
  assert.deepEqual(linux.windowOptions, {});
  
  const state = dashboardWindowChromeState({
    isMaximized: () => true,
    isMinimized: () => false,
    isFullScreen: () => true
  }, 'win32');
  assert.deepEqual(state, {
    platform: 'win32',
    customTitleBar: true,
    controls: 'native',
    maximized: true,
    minimized: false,
    fullScreen: true
  });
  
  assert.deepEqual(dashboardWindowChromeState(null, 'linux'), {
    platform: 'linux',
    customTitleBar: false,
    controls: 'native',
    maximized: false,
    minimized: false,
    fullScreen: false
  });
  
  console.log('Window chrome platform policy tests passed.');
}
await case_window_chrome_unit();

// Formerly window-security-unit.mjs
async function case_window_security_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("../electron/window-security.js");
    const { localWindowWebPreferences, secureLocalWindow, isAllowedLocalTarget } = __m1;
  
  const allowedUrl = 'relai-app://renderer/wizard.html?recovery=1';
  const preferences = localWindowWebPreferences('preload.cjs', 'relai-test', 'dashboard');assert.deepEqual(preferences, {
    preload: 'preload.cjs',
    additionalArguments: ['--relai-preload-surface=dashboard'],
    nodeIntegration: false,
    contextIsolation: true,
    sandbox: true,
    webSecurity: true,
    allowRunningInsecureContent: false,
    spellcheck: false,
    webviewTag: false,
    navigateOnDragDrop: false,
    partition: 'relai-test'
  });
  
  const webHandlers = new Map();
  const sessionHandlers = new Map();
  let downloadListenerRegistrations = 0;
  let permissionRequest = null;
  let permissionCheck = null;
  let openHandler = null;
  const errors = [];
  const sharedSession = {
    setPermissionRequestHandler: handler => { permissionRequest = handler; },
    setPermissionCheckHandler: handler => { permissionCheck = handler; },
    on: (name, handler) => {
      if (name === 'will-download') downloadListenerRegistrations += 1;
      sessionHandlers.set(name, handler);
    }
  };
  const window = {
    webContents: {
      session: sharedSession,
      on: (name, handler) => webHandlers.set(name, handler),
      setWindowOpenHandler: handler => { openHandler = handler; }
    }
  };
  
  assert.equal(secureLocalWindow(window, { allowedUrl, onError: error => errors.push(error.message) }), window);
  const recreatedWindow = {
    webContents: {
      session: sharedSession,
      on() {},
      setWindowOpenHandler() {}
    }
  };
  secureLocalWindow(recreatedWindow, { allowedUrl });
  assert.equal(downloadListenerRegistrations, 1, 'recreating a window on the same Electron session must not accumulate will-download listeners');
  let permissionGranted = true;
  permissionRequest(null, 'camera', granted => { permissionGranted = granted; });
  assert.equal(permissionGranted, false);
  assert.equal(permissionCheck(), false);
  
  for (const [name, handlers] of [['will-download', sessionHandlers], ['will-attach-webview', webHandlers]]) {
    let prevented = false;
    handlers.get(name)({ preventDefault: () => { prevented = true; } });
    assert.equal(prevented, true, `${name} must be blocked`);
  }
  
  assert.equal(isAllowedLocalTarget(`${allowedUrl}#step2`, allowedUrl), true);
  let prevented = false;
  webHandlers.get('will-navigate')({ preventDefault: () => { prevented = true; } }, `${allowedUrl}#step2`);
  assert.equal(prevented, false);
  
  for (const target of ['https://example.com/', 'relai-app://renderer/splash.html', 'file:///tmp/wizard.html']) {
    prevented = false;
    webHandlers.get('will-redirect')({ preventDefault: () => { prevented = true; } }, target);
    assert.equal(prevented, true);
  }
  assert.equal(errors.length, 3);
  assert.deepEqual(openHandler({ url: 'https://example.com/' }), { action: 'deny' });
  assert.throws(() => secureLocalWindow(null, { allowedUrl }), /BrowserWindow/);
  
  console.log('Window security unit tests passed.');
}
await case_window_security_unit();

// Formerly windows-uia-adapter-unit.mjs
async function case_windows_uia_adapter_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("../src/computer/windowsUiaAdapter.ts");
    const { createWindowsUiaAdapter } = __m1;
  
  const target = {
    targetId: 'e1', source: 'uia', role: 'Button', name: 'Save', automationId: 'save', className: 'Button', enabled: true,
    displayId: '\\\\.\\DISPLAY1', x: 100, y: 200, width: 80, height: 30, centerX: 140, centerY: 215, patterns: ['invoke']
  };
  const provenance = app => ({ scope: 'app-window', method: 'win32-print-window', app, windowId: '1001', processId: 123, processStartedAt: '100000', displayId: target.displayId, capturedAt: Date.now(), coordinateSpace: 'window-local-pixels', originX: 100, originY: 200 });
  let requests = [];
  const adapter = createWindowsUiaAdapter({
    platform: 'win32',
    request: async payload => {
      requests.push(payload);
      if (payload.action === 'warmup') return { supported: true, available: true, ocrAvailable: true };
      if (payload.action === 'app_targets') return { candidates: [{ windowId: '1001', processId: 123, processStartedAt: '100000', executablePath: 'C:\\Fixture\\notes.exe', processName: 'notes', title: 'Notes', displayId: target.displayId }], truncated: false };
      if (payload.action === 'verify_input_target') return { verified: true, windowId: payload.target.provenance.windowId, processId: payload.target.provenance.processId };
      if (payload.action === 'screenshot_app') return { mimeType: 'image/png', data: Buffer.from('synthetic-window').toString('base64'), bytes: 16, width: 80, height: 30, provenance: provenance(payload.app) };
      if (payload.action === 'activate') {
        return { supported: true, available: true, handled: true, method: 'uia-invoke', target };
      }
      if (payload.action === 'set_value') {
        return { supported: true, available: true, handled: true, method: 'uia-set-value', target: { ...target, role: 'Edit', patterns: ['value'] } };
      }
      return {
        supported: true,
        available: true,
        perception: payload.perception,
        pixelProvenance: provenance(payload.app),
        ocrAvailable: true,
        window: {
          title: 'Notes',
          processName: 'notes',
          processId: 123,
          className: 'NotesWindow',
          displayId: '\\\\.\\DISPLAY1'
        },
        elements: [
          target,
          {
            targetId: 'e2', source: 'ocr', role: 'Text', name: 'Export report', automationId: '', className: 'Windows.Media.Ocr', enabled: true,
            displayId: '\\\\.\\DISPLAY1', x: 200, y: 300, width: 120, height: 30, centerX: 260, centerY: 315
          },
          { targetId: '', role: 'Button', displayId: '', width: 0, height: 0 }
        ],
        count: 3,
        truncated: false
      };
    }
  });
  
  assert.equal(adapter.supported(), true);
  const warm = await adapter.warmup();
  assert.equal(warm.available, true);
  assert.equal(warm.ocrAvailable, true);
  await adapter.warmup();
  assert.deepEqual(requests, [{ action: 'warmup' }], 'warmup must be shared instead of spawning duplicate initialization work');
  
  const observation = await adapter.observe('Notes', 50, 'hybrid');
  assert.deepEqual(requests.at(-1), { action: 'observe', app: 'Notes', maxElements: 50, perception: 'hybrid' });
  assert.equal(observation.available, true);
  assert.equal(observation.perception, 'hybrid');
  assert.equal(observation.ocrAvailable, true);
  assert.equal(observation.count, 2, 'malformed semantic targets must be filtered at the adapter boundary');
  assert.equal(observation.elements[0].targetId, 'e1');
  assert.equal(observation.elements[0].source, 'uia');
  assert.deepEqual(observation.elements[0].patterns, ['invoke']);
  assert.equal(observation.elements[0].centerX, 140);
  assert.equal(observation.elements[1].source, 'ocr');
  assert.equal(observation.window.processName, 'notes');
  
  const activation = await adapter.activate('Notes', observation.elements[0], 50, 'hybrid');
  assert.equal(activation.available, true);
  assert.equal(activation.handled, true);
  assert.equal(activation.method, 'uia-invoke');
  assert.equal(activation.target.source, 'uia');
  assert.equal(requests.at(-1).action, 'activate');
  assert.equal(requests.at(-1).perception, 'hybrid');
  assert.equal(requests.at(-1).target.targetId, 'e1');
  
  const setValue = await adapter.setValue('Notes', observation.elements[0], '', 50);
  assert.equal(setValue.handled, true);
  assert.equal(setValue.method, 'uia-set-value');
  assert.equal(requests.at(-1).action, 'set_value');
  assert.equal(requests.at(-1).text, '', 'native value setting must preserve an intentional empty value');
  
  const unavailable = createWindowsUiaAdapter({ platform: 'linux' });
  assert.equal(unavailable.supported(), false);
  assert.deepEqual(await unavailable.warmup(), { supported: false, available: false, ocrAvailable: false });
  assert.deepEqual(await unavailable.observe('Notes'), {
    supported: false,
    available: false,
    reason: 'Windows UI Automation is available only on Windows.'
  });
  
  const missing = createWindowsUiaAdapter({
    platform: 'win32',
    request: async payload => payload.action === 'warmup'
      ? { supported: true, available: true, ocrAvailable: false }
      : { supported: true, available: false, reason: 'missing' }
  });
  assert.equal((await missing.observe('Notes')).available, false);
  assert.equal((await missing.observe('Notes')).reason, 'missing');
  
  await assert.rejects(() => adapter.observe('Notes', 50, 'invalid'), /auto, semantic, or hybrid/i);
  
  const appImage = await adapter.screenshotApp('Notes', target.displayId);
  assert.equal(appImage.provenance.originX, 100);
  assert.equal(requests.at(-1).action, 'screenshot_app');
  await adapter.assertAppInputTarget('Notes', { provenance: appImage.provenance, width: 80, height: 30, points: [{ x: 110, y: 210 }] });
  assert.equal(requests.at(-1).action, 'verify_input_target');
  await assert.rejects(() => unavailable.assertAppInputTarget('Notes', { provenance: appImage.provenance, width: 80, height: 30, points: [] }), error => error.code === 'COMPUTER_INPUT_TARGET_UNVERIFIED');
  await assert.rejects(() => unavailable.screenshotApp('Notes'), error => error.code === 'COMPUTER_APP_CAPTURE_UNAVAILABLE');
  const unprovenOcr = createWindowsUiaAdapter({ platform: 'win32', request: async payload => payload.action === 'warmup'
    ? { supported: true, available: true, ocrAvailable: true }
    : { supported: true, available: true, elements: [{ ...target, source: 'ocr' }], window: { processName: 'notes', processId: 123, displayId: target.displayId } } });
  await assert.rejects(() => unprovenOcr.observe('Notes', 50, 'hybrid'), error => error.code === 'COMPUTER_APP_CAPTURE_UNAVAILABLE');
  const fs = await import('node:fs');
  const helper = fs.readFileSync(new URL('../src/computer/windows-uia-helper.ps1', import.meta.url), 'utf8');
  const native = fs.readFileSync(new URL('../src/computer/windows-app-capture.ps1', import.meta.url), 'utf8');
  assert.doesNotMatch(helper + native, /CopyFromScreen|GetDesktopWindow|GetDC\s*\(/, 'application pixels must never be derived from the visible desktop');
  assert.match(native, /PrintWindow\(\$hwnd, \$hdc, 0\)/);
  assert.match(native, /GetWindowThreadProcessId/);
  assert.match(native, /StartTime/);
  assert.match(native, /IsIconic/);
  console.log('Windows UI Automation adapter warms once, normalizes hybrid targets, and exposes native semantic actions.');
}
await case_windows_uia_adapter_unit();

// Owned-helper containment and bounded same-target retry; no real processes/input.
async function case_computer_helper_containment() {
  const assert = (await import('node:assert/strict')).default;
  const { EventEmitter } = await import('node:events');
  const { PassThrough, Writable } = await import('node:stream');
  const { createWindowsUiaAdapter } = await import('../src/computer/windowsUiaAdapter.ts');
  const { selectAppTarget } = await import('../src/computer/appTarget.ts');
  const candidate = { windowId: '3001', processId: 300, processStartedAt: '300000', executablePath: 'C:\\Fixture\\notes.exe', processName: 'notes', title: 'Fixture', displayId: 'main' };
  const makeImage = target => ({ mimeType: 'image/png', data: 'eA==', bytes: 1, width: 2, height: 2, provenance: {
    scope: 'app-window', method: 'win32-print-window', app: 'notes', windowId: target.windowId, processId: target.processId, processStartedAt: target.processStartedAt,
    displayId: 'main', capturedAt: Date.now(), coordinateSpace: 'window-local-pixels', originX: 0, originY: 0, targetIdentity: target
  } });
  const initial = selectAppTarget('notes', [candidate]);
  const replacement = { ...candidate, windowId: '3002', processId: 301, processStartedAt: '400000' };
  const calls = [];
  let first = true;
  const retry = createWindowsUiaAdapter({ platform: 'win32', request: async payload => {
    calls.push(payload.action);
    if (payload.action === 'app_targets') return { candidates: [replacement], truncated: false };
    if (first) { first = false; throw new Error('APP_TARGET_STALE: fixture closed'); }
    return makeImage(payload.appTarget);
  } });
  const retried = await retry.screenshotApp('notes', 'main', { target: initial });
  assert.equal(retried.provenance.windowId, '3002');
  assert.deepEqual(calls, ['screenshot_app', 'app_targets', 'screenshot_app']);
  for (const failure of ['APP_CAPTURE_DENIED', 'WGC_TIMEOUT']) {
    let count = 0;
    const denied = createWindowsUiaAdapter({ platform: 'win32', request: async () => { count += 1; throw new Error(failure); } });
    await assert.rejects(() => denied.screenshotApp('notes', 'main', { target: initial }), new RegExp(failure));
    assert.equal(count, 1, 'denial and timeout must not trigger another identity/provider request');
  }

  const children = [];
  function spawnFake({ responds = false, confirms = true, onRequest } = {}) {
    const child = new EventEmitter();
    Object.assign(child, { exitCode: null, signalCode: null, killed: false, kills: 0, stdout: new PassThrough(), stderr: new PassThrough() });
    child.stdin = new Writable({ write(chunk, _encoding, callback) {
      const request = JSON.parse(String(chunk));
      child.lastRequest = request;
      onRequest?.(child, request);
      if (responds) setTimeout(() => child.stdout.write(JSON.stringify({ id: request.id, ok: true, result: { candidates: [candidate], truncated: false } }) + '\n'), 5);
      callback();
    } });
    child.kill = () => {
      child.killed = true; child.kills += 1;
      if (confirms) setTimeout(() => { child.signalCode = 'SIGKILL'; child.emit('exit', null, 'SIGKILL'); }, 15);
      return true;
    };
    children.push(child); return child;
  }
  const adapter = createWindowsUiaAdapter({ platform: 'win32', timeoutMs: 500, spawnProcess: () => spawnFake({ responds: children.length > 0 }) });
  const before = Date.now();
  await assert.rejects(() => adapter.resolveAppTarget('notes'), error => error.code === 'COMPUTER_HELPER_TIMEOUT' && error.terminationConfirmed === true);
  assert.ok(Date.now() - before >= 500);
  assert.equal(children[0].kills, 1);
  const next = await adapter.resolveAppTarget('notes');
  assert.equal(next.windowId, '3001');
  children[0].emit('exit', null, 'late');
  assert.equal((await adapter.resolveAppTarget('notes')).windowId, '3001', 'old exit callback must not kill successor');
  await adapter.shutdown();
  const abort = new AbortController();
  const cancelled = createWindowsUiaAdapter({ platform: 'win32', timeoutMs: 500, spawnProcess: () => spawnFake() });
  const pending = cancelled.resolveAppTarget('notes', {}, abort.signal);
  setTimeout(() => abort.abort(new Error('fixture cancelled')), 10);
  await assert.rejects(() => pending, error => /fixture cancelled/.test(error.message) && error.terminationConfirmed === true);
  assert.equal(children.at(-1).signalCode, 'SIGKILL');
  const warming = createWindowsUiaAdapter({ platform: 'win32', timeoutMs: 500, spawnProcess: () => spawnFake() });
  const backgroundWarmup = warming.warmup().catch(error => error);
  const warmAbort = new AbortController();
  const observing = warming.observe('notes', 10, 'auto', warmAbort.signal);
  setTimeout(() => warmAbort.abort(new Error('warmup cancelled')), 10);
  await assert.rejects(() => observing, error => /warmup cancelled/.test(error.message) && error.terminationConfirmed === true);
  assert.equal((await backgroundWarmup).terminationConfirmed, true, 'foreground cancellation must contain shared background warmup');
  for (const action of ['activate', 'set_value']) {
    const target = { targetId: 'e1', source: 'uia', role: 'Button', name: 'Fixture',
      displayId: 'main', x: 0, y: 0, width: 5, height: 5, centerX: 2, centerY: 2, automationId: 'f', className: 'Button' };
    const posted = Promise.withResolvers();
    const writes = [];
    const instance = createWindowsUiaAdapter({ platform: 'win32', spawnProcess: () => spawnFake({
      confirms: false, onRequest(child, request) {
        writes.push(request.action);
        if (request.action === 'warmup') queueMicrotask(() => child.stdout.write(
          JSON.stringify({ id: request.id, ok: true, result: { supported: true, available: true } }) + '\n'));
        else posted.resolve({ child, request });
      }
    }) });
    const submit = signal => action === 'activate' ? instance.activate('notes', target, 5, 'semantic', signal, initial)
      : instance.setValue('notes', target, 'fixture', 5, signal, initial);
    await assert.rejects(submit(AbortSignal.abort(new Error('before dispatch'))), /before dispatch/);
    assert.deepEqual(writes, [], 'already-cancelled input must never reach the helper');
    const controller = new AbortController();
    const outcome = submit(controller.signal).then(value => ({ value }), error => ({ error }));
    const { child, request } = await posted.promise;
    assert.equal(request.appTarget.windowId, initial.windowId);
    controller.abort(new Error('cancel after dispatch'));
    assert.equal(child.kills, 1, 'abort must contain the owned helper even after an input was sent');
    child.stdout.write(JSON.stringify({ id: request.id, ok: true, result: { handled: true } }) + '\n');
    child.signalCode = 'SIGKILL';
    child.emit('exit', null, 'SIGKILL');
    const { error } = await outcome;
    assert.equal(error?.terminationConfirmed, true);
    assert.equal(error?.outcomeUnknown, true, 'confirmed helper exit does not roll back already-sent input');
    assert.match(error.message, /may already have taken effect/);
    assert.deepEqual(writes, ['warmup', action], 'a lost acknowledgment must not replay input');
  }
  const stuck = createWindowsUiaAdapter({ platform: 'win32', timeoutMs: 500, spawnProcess: () => spawnFake({ confirms: false }) });
  await assert.rejects(() => stuck.resolveAppTarget('notes'), error => error.terminationConfirmed === false);
  const spawned = children.length;
  await assert.rejects(() => stuck.resolveAppTarget('notes'), error => error.code === 'COMPUTER_HELPER_TERMINATION_UNCONFIRMED');
  assert.equal(children.length, spawned, 'unreaped helper must prevent successor spawn');
  console.log('Computer helper deadlines/cancellation await owned exit, quarantine uncertainty, fence late callbacks, and bound same-target retry.');
}
await case_computer_helper_containment();


// Native multi-tunnel connection storage and runtime pooling.
async function case_multi_tunnel_connection_unit() {
  const assert = (await import('node:assert/strict')).default;
  const fs = (await import('node:fs')).default;
  const os = (await import('node:os')).default;
  const path = (await import('node:path')).default;
  const { createTunnelConnectionStore } = await import('../electron/tunnel-connections.js');
  const { createTunnelRuntimePool } = await import('../electron/tunnel-runtime-pool.js');

  const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-multi-tunnel-'));
  const safeStorage = {
    getSelectedStorageBackend: () => 'gnome_libsecret', isEncryptionAvailable: () => true,
    encryptString: value => Buffer.from(`v11encrypted:${value}`, 'utf8'),
    decryptString: value => Buffer.from(value).toString('utf8').replace(/^v11encrypted:/, '')
  };

  try {
    const store = createTunnelConnectionStore({ stateDir, safeStorage });
    assert.deepEqual(store.list(), []);

    const stored = store.upsert({
      label: 'School',
      tunnelId: 'tunnel_school123456',
      apiKey: 'sk-runtime-school-123456'
    });
    assert.deepEqual(stored, {
      tunnelId: 'tunnel_school123456',
      label: 'School',
      enabled: true,
      apiKeyConfigured: true
    });
    assert.doesNotMatch(fs.readFileSync(store.statePath(), 'utf8'), /sk-runtime-school-123456/);
    assert.equal(store.runtimeConnections()[0].apiKey, 'sk-runtime-school-123456');

    store.upsert({ label: 'School account', tunnelId: 'tunnel_school123456' });
    assert.equal(store.list()[0].label, 'School account');
    assert.equal(store.runtimeConnections()[0].apiKey, 'sk-runtime-school-123456', 'updating metadata must preserve the encrypted runtime key');

    const starts = [];
    const stops = [];
    const createRuntime = options => {
      let state = { state: 'stopped', tunnelId: '' };
      return {
        async start(config) {
          starts.push({ ...config, instanceId: options.instanceId });
          state = { state: 'running', tunnelId: config.tunnelId, healthUrl: `http://127.0.0.1/${config.tunnelId}` };
          options.onStatus(state);
          return { ok: true, ...state };
        },
        async stop() {
          stops.push(state.tunnelId);
          state = { ...state, state: 'stopped' };
          options.onStatus(state);
          return { stopped: true, exited: true };
        },
        snapshot() { return { ...state }; }
      };
    };

    const pool = createTunnelRuntimePool({ createRuntime });
    const first = await pool.sync({
      connections: [
        { tunnelId: 'tunnel_accountA123', label: 'Account A', enabled: true, apiKey: 'sk-account-a-123456' },
        { tunnelId: 'tunnel_accountB123', label: 'Account B', enabled: true, apiKey: 'sk-account-b-123456' }
      ],
      port: 3333,
      localToken: 'shared-local-token'
    });
    assert.equal(first.connections.length, 2);
    assert.equal(starts.length, 2);
    assert.deepEqual(new Set(starts.map(start => start.localToken)), new Set(['shared-local-token']));
    assert.deepEqual(new Set(starts.map(start => start.port)), new Set([3333]));
    assert.deepEqual(new Set(starts.map(start => start.apiKey)), new Set(['sk-account-a-123456', 'sk-account-b-123456']));
    assert.deepEqual(new Set(starts.map(start => start.instanceId)), new Set(['tunnel_accountA123', 'tunnel_accountB123']));

    const startsBeforeSecond = starts.length;
    const stopsBeforeSecond = stops.length;
    const second = await pool.sync({
      connections: [
        { tunnelId: 'tunnel_accountB123', label: 'Account B', enabled: true, apiKey: 'sk-account-b-123456' }
      ],
      port: 3333,
      localToken: 'shared-local-token'
    });
    assert.deepEqual(second.connections.map(connection => connection.tunnelId), ['tunnel_accountB123'], 'removed tunnels must disappear from the pool status');
    assert.equal(starts.length, startsBeforeSecond, 'removing one tunnel must not restart an unchanged healthy peer');
    assert.deepEqual(stops.slice(stopsBeforeSecond), ['tunnel_accountA123'], 'removing one tunnel must stop only that tunnel');

    const startsBeforeAdd = starts.length;
    const stopsBeforeAdd = stops.length;
    const added = await pool.sync({
      connections: [
        { tunnelId: 'tunnel_accountB123', label: 'Account B', enabled: true, apiKey: 'sk-account-b-123456' },
        { tunnelId: 'tunnel_accountC123', label: 'Account C', enabled: true, apiKey: 'sk-account-c-123456' }
      ],
      port: 3333,
      localToken: 'shared-local-token'
    });
    assert.deepEqual(new Set(added.connections.map(connection => connection.tunnelId)), new Set(['tunnel_accountB123', 'tunnel_accountC123']));
    assert.equal(starts.length, startsBeforeAdd + 1, 'adding one tunnel must start only the new tunnel');
    assert.equal(starts.at(-1).tunnelId, 'tunnel_accountC123');
    assert.equal(stops.length, stopsBeforeAdd, 'adding one tunnel must not stop an unchanged healthy peer');

    const startsBeforeDisable = starts.length;
    const stopsBeforeDisable = stops.length;
    const disabled = await pool.sync({
      connections: [
        { tunnelId: 'tunnel_accountB123', label: 'Account B', enabled: true, apiKey: 'sk-account-b-123456' },
        { tunnelId: 'tunnel_accountC123', label: 'Account C', enabled: false, apiKey: 'sk-account-c-123456' }
      ],
      port: 3333,
      localToken: 'shared-local-token'
    });
    assert.deepEqual(disabled.connections.map(connection => connection.tunnelId), ['tunnel_accountB123']);
    assert.equal(starts.length, startsBeforeDisable, 'disabling one tunnel must not restart an unchanged healthy peer');
    assert.deepEqual(stops.slice(stopsBeforeDisable), ['tunnel_accountC123'], 'disabling one tunnel must stop only that tunnel');

    const startsBeforeRename = starts.length;
    const stopsBeforeRename = stops.length;
    const renamed = await pool.sync({
      connections: [
        { tunnelId: 'tunnel_accountB123', label: 'Renamed account', enabled: true, apiKey: 'sk-account-b-123456' }
      ],
      port: 3333,
      localToken: 'shared-local-token'
    });
    assert.equal(renamed.connections[0].label, 'Renamed account');
    assert.equal(starts.length, startsBeforeRename, 'metadata-only edits must not restart the tunnel');
    assert.equal(stops.length, stopsBeforeRename, 'metadata-only edits must not stop the tunnel');

    const startsBeforeCredentialChange = starts.length;
    const stopsBeforeCredentialChange = stops.length;
    await pool.sync({
      connections: [
        { tunnelId: 'tunnel_accountB123', label: 'Renamed account', enabled: true, apiKey: 'sk-account-b-rotated123456' }
      ],
      port: 3333,
      localToken: 'shared-local-token'
    });
    assert.equal(starts.length, startsBeforeCredentialChange + 1, 'credential changes must restart only the changed tunnel');
    assert.equal(stops.length, stopsBeforeCredentialChange + 1, 'credential changes must stop only the changed tunnel');
    assert.equal(starts.at(-1).tunnelId, 'tunnel_accountB123');
    assert.equal(starts.at(-1).apiKey, 'sk-account-b-rotated123456');

    await pool.stop();
    assert.equal(pool.snapshot().connections[0].state, 'stopped');

    assert.equal(store.remove('tunnel_school123456').removed, true);
    assert.deepEqual(store.list(), []);
  } finally {
    fs.rmSync(stateDir, { recursive: true, force: true });
  }

  console.log('Additional Secure MCP Tunnel storage and shared-local-service pooling passed.');
}
await case_multi_tunnel_connection_unit();


// Credential preparation must isolate failures without exposing credential material.
async function case_additional_tunnel_failure_isolation() {
  const assert = (await import('node:assert/strict')).default;
  const fs = (await import('node:fs')).default;
  const os = (await import('node:os')).default;
  const path = (await import('node:path')).default;
  const { createTunnelConnectionStore } = await import('../electron/tunnel-connections.js');
  const { createTunnelRuntimePool } = await import('../electron/tunnel-runtime-pool.js');
  const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-tunnel-isolation-'));
  const healthyId = 'tunnel_healthy123456';
  const brokenId = 'tunnel_broken123456';
  const disabledId = 'tunnel_disabled123456';
  const keys = ['sk-healthy-fixture-123456', 'sk-broken-fixture-123456', 'sk-disabled-fixture-123456'];
  const rejected = new Set();
  const decrypted = [];
  const created = [];
  const started = [];
  const stopped = [];
  const observed = [];
  let available = true;
  const store = createTunnelConnectionStore({
    stateDir,
    safeStorage: {
      getSelectedStorageBackend: () => 'gnome_libsecret', isEncryptionAvailable: () => available,
      encryptString: value => Buffer.from('v11encrypted:' + value),
      decryptString: value => {
        const plaintext = Buffer.from(value).toString().replace(/^v11encrypted:/, '');
        decrypted.push(plaintext);
        if (rejected.has(plaintext)) throw new Error('private decrypt cause ' + plaintext);
        return plaintext;
      }
    }
  });
  const pool = createTunnelRuntimePool({
    onLog: entry => observed.push(entry),
    onStatus: status => observed.push(status),
    createRuntime: options => {
      created.push(options.instanceId);
      let state = { state: 'stopped', tunnelId: options.instanceId };
      return {
        async start(config) {
          started.push(config.tunnelId);
          state = { state: 'running', tunnelId: config.tunnelId };
          options.onStatus(state);
          return state;
        },
        async stop() {
          stopped.push(options.instanceId);
          state = { ...state, state: 'stopped' };
          options.onStatus(state);
        },
        snapshot: () => state
      };
    }
  });
  const synchronize = () => pool.sync({ connections: store.runtimeConnections(), port: 3333, localToken: 'isolated-fixture-token' });
  try {
    store.upsert({ tunnelId: healthyId, label: 'Healthy', apiKey: keys[0] });
    store.upsert({ tunnelId: brokenId, label: 'Broken', apiKey: keys[1] });
    await synchronize();
    assert.deepEqual(new Set(started), new Set([healthyId, brokenId]));
    store.upsert({ tunnelId: disabledId, label: 'Disabled', enabled: false, apiKey: keys[2] });
    rejected.add(keys[1]);
    rejected.add(keys[2]);
    decrypted.length = 0;
    created.length = 0;
    started.length = 0;
    const persisted = fs.readFileSync(store.statePath());
    const prepared = store.runtimeConnections();
    assert.deepEqual(decrypted, [keys[0], keys[1]], 'disabled credentials must never be decrypted');
    assert.equal(Object.hasOwn(prepared.find(item => item.tunnelId === disabledId), 'apiKey'), false);
    assert.equal(Object.hasOwn(prepared.find(item => item.tunnelId === brokenId), 'apiKey'), false);
    const result = await pool.sync({ connections: prepared, port: 3333, localToken: 'isolated-fixture-token' });
    assert.deepEqual(created, [], 'credential failure in one tunnel must not recreate a healthy peer');
    assert.deepEqual(started, [], 'credential failure in one tunnel must not restart a healthy peer');
    assert.ok(stopped.includes(brokenId), 'a previously running failed connection must be stopped');
    assert.equal(result.connections.find(item => item.tunnelId === healthyId).state, 'running');
    const failure = result.connections.find(item => item.tunnelId === brokenId);
    assert.equal(failure.state, 'failed');
    assert.equal(failure.errorCode, 'additional_tunnel_credentials_unavailable');
    assert.equal(result.results.find(item => item.tunnelId === brokenId).ok, false);
    assert.equal(result.connections.some(item => item.tunnelId === disabledId), false);
    assert.deepEqual(fs.readFileSync(store.statePath()), persisted, 'preparation and sync must not rewrite credentials');
    const publicOutput = JSON.stringify([result, observed]);
    for (const key of keys) {
      assert.equal(publicOutput.includes(key), false);
      assert.equal(publicOutput.includes(Buffer.from('v11encrypted:' + key).toString('base64')), false);
    }
    assert.equal(publicOutput.includes('private decrypt cause'), false);
    assert.equal(publicOutput.includes('isolated-fixture-token'), false);

    available = false;
    decrypted.length = 0;
    created.length = 0;
    const unavailable = await synchronize();
    assert.deepEqual(decrypted, [], 'unavailable storage must not attempt decryption');
    assert.deepEqual(created, [], 'unavailable credentials must not create runtimes');
    assert.equal(unavailable.connections.length, 2);
    assert.ok(unavailable.connections.every(item => item.state === 'failed'));
    assert.deepEqual(fs.readFileSync(store.statePath()), persisted);
    store.upsert({ tunnelId: healthyId, enabled: false });
    store.upsert({ tunnelId: brokenId, enabled: false });
    assert.equal((await synchronize()).connections.length, 0, 'disabled-only configuration needs no secure storage');

    const valid = fs.readFileSync(store.statePath(), 'utf8');
    const invalid = JSON.parse(valid);
    invalid.connections.push(invalid.connections[0]);
    fs.writeFileSync(store.statePath(), JSON.stringify(invalid));
    assert.throws(() => store.runtimeConnections(), /settings are corrupted/, 'document validation must remain fail-closed');
    fs.writeFileSync(store.statePath(), valid);
  } finally {
    await pool.stop();
    fs.rmSync(stateDir, { recursive: true, force: true });
  }
  console.log('Additional tunnel credential failures are isolated, fail closed, and remain secret-safe.');
}

async function case_additional_tunnel_save_failure() {
  const assert = (await import('node:assert/strict')).default;
  const fs = (await import('node:fs')).default;
  const { runInNewContext } = await import('node:vm');
  const source = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  const start = source.indexOf('  async function saveAdditionalTunnel(input = {}) {');
  const end = source.indexOf('  async function removeAdditionalTunnel(tunnelId) {', start);
  assert.ok(start >= 0 && end > start, 'desktop save handler must be available for behavioral testing');
  const tunnelId = 'tunnel_saved123456';
  const cases = [
    { enabled: true, connections: [], error: 'private-sync-cause', ok: false },
    { enabled: true, connections: [{ tunnelId, state: 'running' }], error: 'private-sync-cause', ok: false },
    { enabled: true, connections: [], ok: false },
    { enabled: true, connections: [{ tunnelId, state: 'failed' }], ok: false },
    { enabled: true, connections: [{ tunnelId, state: 'running' }], ok: true },
    { enabled: true, connections: [{ tunnelId, state: 'degraded' }], ok: true },
    { enabled: false, connections: [], ok: true },
    { enabled: false, connections: [], error: 'private-sync-cause', ok: false }
  ];
  for (const scenario of cases) {
    const connection = { tunnelId, enabled: scenario.enabled };
    const save = runInNewContext(source.slice(start, end) + '\nsaveAdditionalTunnel', {
      currentDesktopSettings: () => ({ tunnelId: 'tunnel_primary123456' }),
      tunnelConnections: { upsert: () => connection, list: () => [connection] },
      serviceRuntime: { restartAdditionalTunnels: async () => scenario }
    });
    const result = await save({ tunnelId });
    assert.equal(result.ok, scenario.ok, 'save success must reflect synchronization and the requested enabled status');
    assert.equal(result.saved, true);
    if (!scenario.ok) assert.ok(result.error, 'failed synchronization must have an observable error');
    assert.equal(JSON.stringify(result).includes('private-sync-cause'), false);
  }
  console.log('Additional tunnel saves report global, missing-status, and per-connection failures accurately.');
}

const additionalTunnelRegressionResults = await Promise.allSettled([
  case_additional_tunnel_failure_isolation(),
  case_additional_tunnel_save_failure()
]);
const additionalTunnelRegressionFailures = additionalTunnelRegressionResults.filter(result => result.status === 'rejected');
if (additionalTunnelRegressionFailures.length) {
  throw new AggregateError(additionalTunnelRegressionFailures.map(result => result.reason), 'Additional tunnel failure-isolation regressions failed.');
}



async function case_additional_tunnel_stop_failure() {
  const assert = (await import('node:assert/strict')).default;
  const { createTunnelRuntimePool } = await import('../electron/tunnel-runtime-pool.js');
  for (const failure of ['result', 'throw']) {
    let allowStop = false;
    let starts = 0;
    let stops = 0;
    const pool = createTunnelRuntimePool({
      createRuntime: options => {
        let state = { state: 'stopped', tunnelId: options.instanceId };
        return {
          async start() { starts += 1; state = { ...state, state: 'running' }; options.onStatus(state); return state; },
          async stop() {
            stops += 1;
            if (!allowStop) {
              if (failure === 'throw') throw new Error('fixture termination failed');
              return { stopped: false, exited: false, error: 'fixture termination failed' };
            }
            state = { ...state, state: 'stopped' }; options.onStatus(state);
            return { stopped: true, exited: true };
          },
          snapshot: () => state
        };
      }
    });
    const config = { connections: [{ tunnelId: 'tunnel_stopfixture123', apiKey: 'fixture-key', label: 'Fixture' }], port: 3333, localToken: 'fixture-token' };
    await pool.sync(config);
    try {
      const failed = await pool.stop();
      assert.equal(failed.stopped, false, `${failure}: aggregate cleanup must not claim a failed stop succeeded`);
      assert.equal(failed.connections[0].state, 'failed');
      await pool.sync({ ...config, retryFailed: true });
      assert.equal(starts, 1, 'explicit retry must not replace a tunnel whose exit remains unconfirmed');
      await pool.sync({ ...config, connections: [] });
      assert.equal(pool.snapshot().connections[0].state, 'failed', 'removed but still live tunnel must remain visible');
      assert.equal(starts, 1, 'failed termination must never create a duplicate tunnel');
      allowStop = true;
      const retried = await pool.stop();
      assert.equal(retried.stopped, true);
      assert.ok(stops >= 3, 'repeat stop must retain and retry failed runtime ownership');
      assert.equal(retried.connections[0].state, 'stopped');
    } finally { allowStop = true; await pool.stop(); }
  }
}
await case_additional_tunnel_stop_failure();

// Explicit recovery retries failed peers without interrupting healthy ones.
{
  const { createTunnelRuntimePool } = await import('../electron/tunnel-runtime-pool.js');
  const assert = (await import('node:assert/strict')).default;
  const starts = [];
  const stops = [];
  let repaired = false;
  const pool = createTunnelRuntimePool({ createRuntime: options => {
    let state = { state: 'stopped' };
    return {
      async start() {
        starts.push(options.instanceId);
        state = options.instanceId === 'tunnel_failedfixture123' && !repaired
          ? { state: 'failed', errorCode: 'tunnel_runtime_unavailable', error: 'fixture binary unavailable' }
          : { state: 'running' };
        options.onStatus(state);
        if (state.state === 'failed') throw Object.assign(new Error(state.error), { code: state.errorCode });
        return state;
      },
      async stop() { stops.push(options.instanceId); state = { state: 'stopped' }; options.onStatus(state); return { stopped: true, exited: true }; },
      snapshot: () => state
    };
  } });
  const config = { connections: ['tunnel_failedfixture123', 'tunnel_healthyfixture123'].map(tunnelId => ({ tunnelId, apiKey: 'fixture-key' })), port: 3333, localToken: 'fixture-token' };
  try {
    await pool.sync(config);
    repaired = true;
    await pool.sync(config);
    assert.equal(starts.length, 2, 'ordinary synchronization must preserve terminal failures and healthy peers');
    const retried = await pool.sync({ ...config, retryFailed: true });
    assert.equal(starts.length, 3, 'explicit retry must restart the failed runtime with unchanged settings');
    assert.deepEqual(stops, ['tunnel_failedfixture123']);
    assert.ok(retried.connections.every(item => item.state === 'running'));
  } finally { await pool.stop(); }
}

async function case_additional_tunnel_remove_failure() {
  const assert = (await import('node:assert/strict')).default;
  const fs = (await import('node:fs')).default;
  const { runInNewContext } = await import('node:vm');
  const source = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  const begin = source.indexOf('  async function removeAdditionalTunnel(tunnelId) {');
  const end = source.indexOf('  async function setKeepAwake(', begin);
  const remove = runInNewContext(source.slice(begin, end) + '\nremoveAdditionalTunnel', {
    currentDesktopSettings: () => ({ tunnelId: 'tunnel_other123456' }),
    tunnelConnections: { remove: () => ({ ok: true, removed: true }), list: () => [] },
    serviceRuntime: { isListening: () => true, restartAdditionalTunnels: async () => ({ error: 'fixture stop failed', connections: [{ tunnelId: 'fixture', state: 'failed' }] }) }
  });
  const result = await remove('fixture');
  assert.equal(result.removed, true, 'completed configuration mutation must remain explicit');
  assert.equal(result.ok, false, 'failed live process termination must not be reported as a successful removal');
  assert.match(result.error, /could not be stopped/i);
}
await case_additional_tunnel_remove_failure();



async function case_mac_manual_update_shutdown_failure() {
  const assert = (await import('node:assert/strict')).default;
  const fs = (await import('node:fs')).default;
  const { runInNewContext } = await import('node:vm');
  const source = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  const begin = source.indexOf('  async function closeForManualMacUpdate() {');
  const end = source.indexOf('  async function prepareApplicationUpdate()', begin);
  for (const clean of [false, true]) {
    let exits = 0;
    let recovered = 0;
    const context = {
      isQuitting: false,
      shutdownCoordinator: { prepare: async () => ({ clean, serviceResult: { cleanup: { clean } } }) },
      recoverApplicationUpdate: async () => { recovered += 1; context.isQuitting = false; },
      app: { exit: () => { exits += 1; } }
    };
    const close = runInNewContext(source.slice(begin, end) + '\ncloseForManualMacUpdate', context);
    if (clean) await close();
    else await assert.rejects(close, /could not shut down safely/);
    assert.equal(exits, clean ? 1 : 0, 'manual macOS update must not exit on unconfirmed shutdown');
    assert.equal(recovered, clean ? 0 : 1, 'unclean shutdown must reopen the existing recovery path for retry');
    assert.equal(context.isQuitting, clean, 'failed shutdown must not leave the desktop permanently quitting');
  }
}
await case_mac_manual_update_shutdown_failure();


async function case_logout_connection_clear_failure() {
  const assert = (await import('node:assert/strict')).default;
  const fs = (await import('node:fs')).default;
  const { runInNewContext } = await import('node:vm');
  const profileSource = fs.readFileSync(new URL('../src/connectionProfile.js', import.meta.url), 'utf8');
  const clearBegin = profileSource.indexOf('function clearConnectionState(');
  const clearEnd = profileSource.indexOf('function localBaseUrl(', clearBegin);
  for (const mode of ['remove', 'truncate', 'partial-failure', 'double-failure']) {
    const removals = [];
    const writes = [];
    const clear = runInNewContext(profileSource.slice(clearBegin, clearEnd) + '\nclearConnectionState', {
      getEnvPath: () => 'fixture.env',
      getConnectionProfilePath: () => 'fixture.json',
      fs: {
        rmSync: target => { removals.push(target); if (mode !== 'remove') throw new Error('fixture locked'); },
        writeFileSync: (target, value) => { writes.push({ target, value }); if (mode === 'double-failure' || (mode === 'partial-failure' && target === 'fixture.env.bak')) throw new Error('fixture denied'); }
      }
    });
    const result = clear();
    assert.equal(result.ok, mode === 'remove' || mode === 'truncate', 'failure to remove and empty any saved state must not report success');
    assert.deepEqual(removals, ['fixture.env', 'fixture.env.bak', 'fixture.json', 'fixture.json.bak'], 'clearing must target only the canonical active files and their backups');
    assert.equal(writes.length, mode === 'remove' ? 0 : 4);
    assert.ok(writes.every(entry => entry.value === ''), 'locked-file fallback must erase content');
    if (!result.ok) assert.match(result.error, /could not be cleared/);
  }
  const hostSource = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  const begin = hostSource.indexOf('  async function logoutApplication(');
  const end = hostSource.indexOf('  async function quitApplication()', begin);
  const guard = hostSource.slice(hostSource.indexOf('  function assertInstallerSettled() {'), hostSource.indexOf('  function startServer() {'));
  for (const cleared of [false, true]) {
    const calls = { exits: 0, relaunches: 0, resets: 0, tray: 0, recovery: 0, networkStarts: 0 };
    const status = { serverRunning: false, tunnelStatus: 'stopped' };
    let installerUncertain = true;
    const context = {
      appUpdater: { getStatus: () => ({ installLaunchUncertain: installerUncertain }) },
      pendingLogout: null,
      isQuitting: false,
      installedActivationDrainPending: false,
      desktopPower: { getStatus: () => ({}) },
      taskActivityBlockReason: () => '',
      shutdownCoordinator: { prepare: async () => ({ clean: true }), reset: () => { calls.resets += 1; } },
      tunnelCredentials: { clear() {} },
      tunnelConnections: { clear() {} },
      connection: { clearConnectionState: () => ({ ok: cleared, error: cleared ? '' : 'Some saved connection data could not be cleared.' }) },
      desktopTray: { setup: () => { calls.tray += 1; } },
      showStartupProblem: () => { calls.recovery += 1; },
      setStatus: update => Object.assign(status, update),
      startServer: () => { calls.networkStarts += 1; },
      process: { argv: ['fixture-node', 'fixture-app'] },
      recheckInstalledActivation: () => null,
      app: { relaunch: () => { calls.relaunches += 1; return true; }, exit: () => { calls.exits += 1; } }
    };
    const logout = runInNewContext(guard + hostSource.slice(begin, end) + '\nlogoutApplication', context);
    await assert.rejects(() => logout(), /installer outcome is uncertain/i, 'logout must not race a potentially running installer');
    assert.equal(context.isQuitting, false, 'uncertain launch must block logout before shutdown starts');
    assert.ok(Object.values(calls).every(value => value === 0), 'blocked logout must not restart or mutate desktop state');
    installerUncertain = false;
    if (cleared) assert.equal((await logout()).ok, true);
    else await assert.rejects(() => logout(), /Logout did not finish.*could not be cleared/);
    assert.equal(calls.relaunches, cleared ? 1 : 0);
    assert.equal(calls.exits, cleared ? 1 : 0, 'failed logout must not exit while saved state remains');
    assert.equal(calls.networkStarts, 0, 'failed logout recovery must not reconnect the service');
    assert.equal(context.isQuitting, cleared);
    assert.equal(calls.resets, cleared ? 0 : 1);
    assert.equal(calls.tray, cleared ? 0 : 1);
    assert.equal(calls.recovery, cleared ? 0 : 1);
    if (!cleared) assert.equal(status.errorCode, 'connection_state_clear_failed');
  }
}
await case_logout_connection_clear_failure();

// Exercise the actual desktop-host activation code, including the same
// normal shutdown and logout barriers used by the registered desktop IPC.
async function case_windows_split_relaunch() {
  const { default: assert } = await import('node:assert/strict');
  const { default: fs } = await import('node:fs');
  const { runInNewContext } = await import('node:vm');
  const { installedWindowsRelaunchArgs } = await import('../electron/desktop-lifecycle.js');
  const source = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  const begin = source.indexOf('  async function relaunchApplication()');
  const end = source.indexOf('  async function quitApplication()', begin);
  const stable = 'C:\\Installed\\Rel.AI MCP\\Rel.AI MCP.exe';
  for (const [mode, roles] of [
    ['legacy', []], ['foreground', []], ['background', ['--background']], ['updated', ['--updated']],
    ['logout', ['--background']], ['logout-updated', ['--updated']],
    ['restart-withheld', []], ['restart-refused', []], ['logout-withheld', []],
    ['logout-refused', []], ['logout-clear-refused', []], ['unknown-role', ['--unknown']], ['unclean', []]
  ]) {
    const calls = [];
    let retryRelaunch = false;
    const saved = { credentials: true, startup: true, data: true };
    const check = () => {
      calls.push('checked');
      if (mode.endsWith('withheld') && calls.includes('shutdown')) throw new Error('fixture launch entry revoked');
      return mode === 'legacy' ? null : stable;
    };
    const context = {
      assertInstallerSettled() {}, pendingLogout: null, isQuitting: false, installedActivationDrainPending: false,
      installedActivationPaused: () => new Error('Shutdown could not confirm a clean drain.'), appUpdater: null,
      recheckInstalledActivation: check, installedWindowsRelaunchArgs, desktopPower: { getStatus: () => ({}) },
      taskActivityBlockReason: () => '',
      shutdownCoordinator: {
        prepare: async () => { calls.push('shutdown'); return { clean: mode !== 'unclean' }; },
        reset: () => { calls.push('reset'); }
      },
      desktopTray: { setup: () => { calls.push('tray'); } },
      resumeDesktopAfterShutdown: async () => { calls.push('resume'); },
      showStartupProblem: () => { calls.push('shown'); },
      setStatus: () => {},
      desktopLifecycle: {
        getStatus: () => ({ launchAtLogin: { enabled: saved.startup } }),
        setLaunchAtLogin: enabled => { saved.startup = enabled; return { ok: true }; }
      },
      desktopLocalData: {
        prepareClearAll: () => ({ ok: true }),
        clearAll: async () => { calls.push('clear-data'); saved.data = false; return { ok: true }; }
      },
      tunnelCredentials: { clear() { calls.push('clear-credentials'); saved.credentials = false; } }, tunnelConnections: { clear() {} },
      connection: { clearConnectionState: () => ({ ok: true }) },
      process: { argv: ['Rel.AI MCP Electron.exe', ...roles] },
      app: {
        relaunch(...options) {
          if (mode === 'legacy') {
            assert.deepEqual(options, []);
            calls.push('legacy-relaunch');
            return false;
          }
          calls.push(JSON.stringify(options[0]));
          return retryRelaunch || !mode.endsWith('refused');
        },
        exit: status => { assert.equal(status, 0); calls.push('exit'); }
      }
    };
    const methods = runInNewContext(source.slice(begin, end) + '\n({ relaunchApplication, logoutApplication })', context);
    const logout = mode.startsWith('logout');
    const clearData = mode === 'logout-withheld' || mode === 'logout-clear-refused';
    const action = logout ? () => methods.logoutApplication({ clearData }) : methods.relaunchApplication;
    if (mode === 'unknown-role') {
      await assert.rejects(action(), /relaunch role is unavailable/);
      assert.deepEqual(calls, ['checked']);
      assert.equal(context.isQuitting, false);
      continue;
    }
    if (/withheld|refused|unclean/.test(mode)) {
      await assert.rejects(action(), /launch entry revoked|could not schedule|could not confirm/);
      assert.equal(context.isQuitting, false);
      assert.equal(calls.includes('exit'), false);
      assert.equal(calls.includes('resume'), mode === 'restart-refused' || mode === 'restart-withheld');
      assert.equal(Boolean(context.pendingLogout), logout);
      if (logout && mode.endsWith('refused')) {
        assert.deepEqual(saved, { credentials: clearData, startup: !clearData, data: !clearData });
        assert.equal(context.pendingLogout.cleanupComplete, true);
        retryRelaunch = true;
        // Even a different retry payload must keep the original choice and
        // must not repeat a destructive phase that already acknowledged.
        const retried = await methods.logoutApplication({ clearData: !clearData });
        assert.equal(retried.clearData, clearData);
        assert.equal(calls.filter(value => value === 'clear-data').length, Number(clearData));
        assert.equal(calls.filter(value => value === 'clear-credentials').length, Number(!clearData));
      } else assert.deepEqual(saved, { credentials: true, startup: true, data: true });
      continue;
    }
    assert.equal((await action()).ok, true);
    if (mode === 'legacy') {
      assert.deepEqual(calls, ['checked', 'shutdown', 'legacy-relaunch', 'exit']);
      continue;
    }
    const scheduled = calls.find(call => call.startsWith('{'));
    assert.deepEqual(JSON.parse(scheduled), { execPath: stable, args: mode === 'background' ? ['--background'] : [] });
    assert.equal(calls.at(-1), 'exit');
  }
  // Use the real role selector, shutdown guards, and terminal callbacks.
  // No wrapper or clipboard is launched here. The installed gate must
  // separately witness the exact parent and the held original child exit.
  const path = await import('node:path');
  const selection = source.slice(source.indexOf('  const activationExecPath = installedWindowsActivationPath'),
    source.indexOf('  const lifecycleExecPath ='));
  const guard = source.slice(source.indexOf('  function installedActivationPaused()'), source.indexOf('  function startServer()'));
  const legacyPath = 'C:\\Extracted\\Rel.AI MCP.exe';
  const splitPath = 'C:\\Extracted\\Rel.AI MCP Portable Electron.exe';
  const portableEnv = { PORTABLE_EXECUTABLE_DIR:'D:\\Moved Folder',
    PORTABLE_EXECUTABLE_FILE:'D:\\Moved Folder\\renamed.exe', PORTABLE_EXECUTABLE_APP_FILENAME:'renamed' };
  const select = (execPath, env) => runInNewContext(selection + '\nrecheckInstalledActivation()', {
    path, process: { platform:'win32', execPath, env }, app:{ isPackaged:true }, installedWindowsActivationPath: () => null
  });
  assert.equal(select(legacyPath, portableEnv), null, 'the original portable image is not the measured split');
  assert.throws(() => select(splitPath, {}), /launch entry is unavailable/);
  for (const mode of ['restart', 'logout', 'restart-unclean', 'restart-missing', 'restart-denied',
    'logout-denied', 'logout-missing', 'logout-revoked', 'logout-retry', 'restart-no-ack', 'logout-no-ack']) {
    const calls = [];
    let clearBlocked = mode === 'logout-retry';
    const context = {
      path, installedWindowsActivationPath: () => null,
      app: {
        isPackaged: true, relaunch() { assert.fail('must not relaunch the temporary executable'); },
        exit(status) { calls.push(status); }
      },
      process: { platform:'win32', execPath:splitPath, env:portableEnv, argv:[splitPath, '--hidden', 'D:\\Moved Folder'] },
      pendingLogout: null, isQuitting: false, installedActivationDrainPending: false, appUpdater: null,
      installedClipboard: { isPortableCurrent: async () => mode !== 'logout-revoked' },
      serviceProcessClient: {
        async closePortableGeneration(intent) {
          assert.equal(context.installedActivationDrainPending, true);
          calls.push(intent);
          if (mode.endsWith('denied')) throw new Error('terminal acknowledgement denied');
          return mode.endsWith('no-ack') ? undefined : true;
        }
      },
      shutdownCoordinator: {
        async prepare() {
          calls.push('drain');
          return { clean: !mode.endsWith('unclean'),
            serviceResult: mode.endsWith('missing') ? null : { cleanup:{ clean:true } } };
        },
        reset() { calls.push('reset'); }
      },
      desktopPower: { getStatus: () => ({}) }, taskActivityBlockReason: () => '',
      desktopTray: { setup() {} }, showStartupProblem() {}, setStatus() {},
      resumeDesktopAfterShutdown() { assert.fail('do not resume an uncertain portable generation'); },
      desktopLifecycle: { getStatus: () => ({ launchAtLogin: { enabled: false } }) },
      desktopLocalData: {
        prepareClearAll: () => ({ ok:true }),
        clearAll() { calls.push('cleanup'); return { ok: !clearBlocked }; }
      }
    };
    const api = runInNewContext(selection + guard + source.slice(begin, end)
      + '\n({ relaunchApplication, logoutApplication, installedLogoutPending })', context);
    const logout = mode.startsWith('logout');
    const run = logout ? () => api.logoutApplication({ clearData:true }) : api.relaunchApplication;
    if (mode === 'logout-retry') {
      await assert.rejects(run(), /Use Retry logout/);
      assert.equal(api.installedLogoutPending(), true);
      assert.deepEqual(calls.splice(0), ['drain','cleanup','reset']);
      clearBlocked = false;
    } else if (mode.includes('-')) {
      await assert.rejects(run(), /acknowledgement denied|clean shutdown/);
      assert.equal(context.installedActivationDrainPending, true);
      await assert.rejects(run(), /clean shutdown/);
      assert.deepEqual(calls, mode.endsWith('denied') || mode.endsWith('no-ack')
        ? (logout ? ['drain','cleanup','logout'] : ['drain','restart']) : ['drain']);
      continue;
    }
    assert.equal((await run()).ok, true);
    assert.deepEqual(calls, logout ? ['drain','cleanup','logout',119] : ['drain','restart',118]);
  }
}
await case_windows_split_relaunch();

// An old utility can disappear without a drain receipt. Drive the actual
// Tray, host guards, shutdown coordinator, and final utility request seam.
async function case_windows_split_uncertain_activation_drain() {
  const { default: assert } = await import('node:assert/strict');
  const { default: fs } = await import('node:fs');
  const { EventEmitter } = await import('node:events');
  const { runInNewContext } = await import('node:vm');
  const { createDesktopTray } = await import('../electron/desktop-tray.js');
  const { createShutdownCoordinator } = await import('../electron/shutdown-coordinator.js');
  const { createServiceProcessClient } = await import('../electron/service-process-client.js');
  const { installedWindowsRelaunchArgs } = await import('../electron/desktop-lifecycle.js');
  const source = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  const slice = (a, b) => source.slice(source.indexOf(a), source.indexOf(b, source.indexOf(a) + a.length));
  for (const reenter of ['relaunchApplication', 'logoutApplication']) {
    let model;
    let forks = 0;
    let kills = 0;
    let trayMenu;
    let trayBlocked;
    const requests = [];
    class Utility extends EventEmitter {
      pid = 1234;
      kill() { kills++; } // absence of a child does not establish that it reaped
      postMessage(message) {
        if (message.type !== 'request') return;
        requests.push(message.method);
        setImmediate(() => this.emit('message', {
          type: 'response',
          id: message.id,
          ok: true,
          result: message.method === 'stop' ? { cleanup: { clean: false } } : { port: 12345 }
        }));
      }
    }
    const utilityProcess = {
      fork() {
        forks++;
        const utility = new Utility();
        queueMicrotask(() => utility.emit('spawn'));
        return utility;
      }
    };
    const client = createServiceProcessClient({
      utilityProcess,
      modulePath: 'synthetic service module',
      isAdmissionPaused: () => model.installedActivationDrainPending
    });
    const coordinator = createShutdownCoordinator({ stopService: () => client.stop() });
    const startup = {
      installedActivationDrainPending: false, isQuitting: false, pendingLogout: null, activationExecPath: 'C:\\RelAI\\Rel.AI MCP.exe',
      currentStatus: { serverRunning: false }, recheckInstalledActivation: () => 'C:\\RelAI\\Rel.AI MCP.exe',
      installedWindowsRelaunchArgs, appUpdater: null, shutdownCoordinator: coordinator,
      desktopPower: { getStatus: () => ({}) }, taskActivityBlockReason: () => '',
      process: { argv: ['Rel.AI MCP Electron.exe', '--background'] },
      resumeDesktopAfterShutdown() { assert.fail('must not resume without the old drain'); },
      showStartupProblem() {}, syncServiceContext() { assert.fail('must not activate context'); },
      tunnelCredentials: { clear() { assert.fail('must not clear credentials'); } }, setStatus() {},
      app: { relaunch() { assert.fail('must not schedule'); }, exit() { assert.fail('must not exit'); } },
      serviceRuntime: { startServer: () => client.start() },
      setTimeout() { assert.fail('must not schedule another startup'); }, startupRetryTimer: null
    };
    model = startup;
    const actions = runInNewContext([
      slice('  function installedActivationPaused()', '  function stopServer('),
      slice('  async function openDashboardWindow(', '  async function openRunningDashboard('),
      slice('  function scheduleStartupRetry(', '  async function quitApplication('),
      '({ startServer, restartConnection, openDashboardWindow, launchConfiguredDesktop, scheduleStartupRetry, relaunchApplication, logoutApplication })'
    ].join('\n'), model);
    const image = { isEmpty: () => false, resize: () => image };
    model.desktopTray = createDesktopTray({
      Tray: class extends EventEmitter { setToolTip() {} setContextMenu(value) { trayMenu = value; } },
      Menu: { buildFromTemplate: value => value },
      nativeImage: { createFromPath: () => image },
      getStatus: () => ({ serverRunning: false }),
      focusPrimaryWindow() {},
      startServer: actions.startServer,
      onError: error => { trayBlocked = error; }
    });
    await client.start();
    await assert.rejects(actions[reenter](), /not confirmed|could not confirm/);
    assert.equal(coordinator.isPrepared(), true, 'the first refusal must not reset the old shutdown');
    assert.equal(model.installedActivationDrainPending, true);
    assert.equal(Boolean(model.pendingLogout), reenter === 'logoutApplication');
    assert.equal(kills, 1);
    assert.equal((await client.stop()).cleanup.clean, true, 'synthetic absent-child reply cannot certify the old drain');
    trayMenu.find(item => item.label === 'Start Rel.AI').click();
    await new Promise(resolve => setImmediate(resolve));
    assert.match(trayBlocked.message, /not confirmed/);
    assert.equal((await actions.openDashboardWindow()).ok, false);
    assert.equal(await actions.launchConfiguredDesktop({ restart: true }), model.currentStatus);
    actions.scheduleStartupRetry();
    assert.throws(actions.restartConnection, /not confirmed/);
    await assert.rejects(actions[reenter](), /not confirmed/);
    await assert.rejects(client.start(), /admission is paused/);
    await assert.rejects(client.getLocalUsage(), /admission is paused/);
    assert.equal((await coordinator.prepare('retry')).clean, false);
    assert.deepEqual(requests, ['start', 'stop']);
    assert.equal(forks, 1);
  }
}
await case_windows_split_uncertain_activation_drain();

async function case_logout_data_failure_recovery() {
  const assert = (await import('node:assert/strict')).default;
  const fs = (await import('node:fs')).default;
  const { runInNewContext } = await import('node:vm');
  const localSource = fs.readFileSync(new URL('../electron/desktop-local-data.js', import.meta.url), 'utf8');
  const start = localSource.indexOf('  async function clearAll(plan) {');
  const finish = localSource.indexOf('  return { getUsage', start);
  for (const failAt of [0, 1]) {
    let attempts = 0;
    const clear = runInNewContext(localSource.slice(start, finish) + '\nclearAll', {
      fs: { promises: { rm: async () => { if (attempts++ === failAt) throw new Error('fixture locked'); } } }
    });
    const result = await clear({ ok: true, roots: ['mock-root-a', 'mock-root-b'] });
    assert.equal(result.ok, false);
    assert.equal(result.clearedRoots, failAt);
    assert.equal(result.remainingRoots, 2 - failAt);
    assert.match(result.error, /Some files may already be removed/);
  }
  const source = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  const begin = source.indexOf('  async function logoutApplication(');
  const end = source.indexOf('  async function quitApplication()', begin);
  for (const failure of ['unclean', 'shutdown-throw', 'first-root', 'partial-root', 'credentials', 'relaunch', 'missing-config', 'corrupt-connections']) {
    const calls = [];
    let failing = true;
    const clearPlan = { ok: true, roots: ['mock-root-a', 'mock-root-b'] };
    const context = {
      pendingLogout: null, isQuitting: false, installedActivationDrainPending: false, currentStatus: {}, lastServiceContextKey: '',
      normalizeDesktopStatus: status => status,
      pulseWindowManager: { update() {} },
      desktopNotifications: { handleDesktopStatusChange() {} },
      runtimeLogs: { recordStatusTransition() {} },
      pushStatus: () => calls.push('publish'),
      updateRuntimeAccess: () => ({}),
      readGuiConfig: () => { calls.push('config-read'); if (failure === 'missing-config') throw new Error('fixture config removed'); return { tunnelId: '' }; },
      serviceProcessClient: { updateContext: () => calls.push('service-context') },
      assertInstallerSettled() {}, taskActivityBlockReason: () => '',
      desktopPower: { getStatus: () => ({}) },
      desktopLifecycle: { getStatus: () => ({}) },
      desktopLocalData: {
        prepareClearAll: () => { calls.push('plan'); return clearPlan; },
        clearAll: async plan => {
          assert.equal(plan, clearPlan);
          calls.push('clear');
          if (failing && failure !== 'relaunch') throw new Error(failure === 'partial-root' ? 'cleared one location; fixture locked' : 'fixture locked');
          return { ok: true };
        }
      },
      shutdownCoordinator: {
        prepare: async () => {
          calls.push('shutdown');
          if (failing && failure === 'shutdown-throw') throw new Error('shutdown threw');
          return { clean: !(failing && failure === 'unclean') };
        },
        reset: () => calls.push('reset')
      },
      tunnelCredentials: { clear: () => { calls.push('credentials'); if (failing) throw new Error('credential store failed'); } },
      tunnelConnections: { clear() {}, list: () => { calls.push('connections-read'); if (failure === 'corrupt-connections') throw new Error('fixture connections corrupt'); return []; } }, connection: { clearConnectionState: () => ({ ok: true }) },
      desktopTray: { setup: () => calls.push('tray') },
      showStartupProblem: () => calls.push('splash'),
      process: { argv: ['fixture', 'fixture-app'] },
      recheckInstalledActivation: () => null,
      app: { relaunch: () => { if (failing && failure === 'relaunch') throw new Error('fixture relaunch unavailable'); calls.push('relaunch'); return true; }, exit: () => calls.push('exit') }
    };
    const publication = source.slice(source.indexOf('  function setStatus('), source.indexOf('  function replaceCurrentStatus('));
    const serviceContext = source.slice(source.indexOf('  function syncServiceContext()'), source.indexOf('  function assertInstallerSettled()'));
    const logout = runInNewContext(publication + serviceContext + source.slice(begin, end) + '\nlogoutApplication', context);
    await assert.rejects(() => logout({ clearData: failure !== 'credentials' }), /Logout did not finish/);
    assert.equal(context.isQuitting, false);
    assert.equal(context.currentStatus.logoutPending, true);
    assert.ok(context.pendingLogout);
    assert.ok(calls.includes('reset') && calls.includes('tray') && calls.includes('splash') && calls.includes('publish'));
    assert.equal(calls.includes('config-read') || calls.includes('connections-read') || calls.includes('service-context'), false, 'logout recovery must publish without reading deleted/corrupt configuration or waking the stopped service');
    assert.equal(calls.includes('relaunch') || calls.includes('exit'), false);
    if (failure === 'unclean' || failure === 'shutdown-throw') assert.equal(calls.includes('clear'), false);
    const starts = source.slice(source.indexOf('  function startServer() {'), source.indexOf('  function stopServer('));
    Object.assign(context, { logoutApplication: logout, syncServiceContext: () => calls.push('network'),
      serviceRuntime: { startServer: () => calls.push('network'), restartConnection: () => calls.push('network') },
      tunnelRecoverySupervisor: { retryNow: () => calls.push('network') } });
    const actions = runInNewContext(starts + '\n({ startServer, restartConnection })', context);
    assert.throws(() => actions.startServer(), /Connections remain paused/);
    failing = false;
    const result = await actions.restartConnection();
    assert.equal(result.ok, true);
    assert.equal(calls.includes('network'), false, 'retry logout must never reconnect the service');
    assert.equal(calls.filter(call => call === 'plan').length, failure === 'credentials' ? 0 : 1);
  }
}
await case_logout_data_failure_recovery();


async function case_uniform_tunnel_management() {
  const assert = (await import('node:assert/strict')).default;
  const fs = (await import('node:fs')).default;
  const os = (await import('node:os')).default;
  const path = (await import('node:path')).default;
  const { runInNewContext } = await import('node:vm');
  const { createTunnelConnectionStore } = await import('../electron/tunnel-connections.js');
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-uniform-tunnels-'));
  const safeStorage = { getSelectedStorageBackend: () => 'gnome_libsecret', isEncryptionAvailable: () => true,
    encryptString: value => Buffer.from('v11' + value), decryptString: value => value.toString().slice(3) };
  const store = createTunnelConnectionStore({ stateDir: directory, safeStorage });
  const original = 'tunnel_first123456';
  const second = 'tunnel_second123456';
  const renamed = 'tunnel_renamed123456';
  let config = { port: 3333, token: 'local-token', tunnelId: original };
  const { createTunnelCredentialStore } = await import('../electron/tunnel-credentials.js');
  const primary = createTunnelCredentialStore({ stateDir:directory, safeStorage });
  primary.setApiKey('runtime-first-123456');
  let reconnects = 0;
  let failReconnect = false;
  const settingsUpdates = [];
  const source = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  const begin = source.indexOf('  async function saveAdditionalTunnel(input = {}) {');
  const end = source.indexOf('  async function setKeepAwake(', begin);
  const additionalSettingsSource = source.slice(source.indexOf('  function readAdditionalTunnelSettings('), source.indexOf('  function configuredGoalConnections('));
  const handlers = runInNewContext(additionalSettingsSource + source.slice(begin, end) + '\n({ saveAdditionalTunnel, removeAdditionalTunnel })', {
    currentDesktopSettings: () => ({ ...config }),
    readGuiConfig: () => ({ ...config }),
    tunnelConnections: store,
    tunnelCredentials: primary,
    updateDesktopSettings: async (settings, options = {}) => {
      if (!options.allowExistingTunnel && store.list().some(item => item.tunnelId === settings.tunnelId)) throw new Error('Already configured');
      settingsUpdates.push(settings);
      config.tunnelId = settings.tunnelId;
      if (options.promotion) primary.installPromotion(options.promotion);
      else if (settings.tunnelApiKey) primary.setApiKey(settings.tunnelApiKey);
      return { ok: true, status: { serverRunning: true } };
    },
    serviceRuntime: { isListening: () => true, restartAdditionalTunnels: async () => ({
      connections: store.list().filter(item => item.tunnelId !== config.tunnelId).map(item => ({ ...item, state: 'running' }))
    }) },
    additionalTunnelRuntime: { snapshot: () => ({ connections: [] }) },
    connection: {
      writeLaunchEnv: value => { config = { port: Number(value.REL_AI_MCP_PORT), token: value.REL_AI_MCP_TOKEN, tunnelId: value.REL_AI_MCP_TUNNEL_ID }; },
      writeConnectionProfile: () => {}
    },
    configModule: { getConfigPath: () => 'fixture' },
    options: { saveLauncherConfig: value => { config = { ...value }; } },
    restartConnection: async () => { reconnects++; if (failReconnect) { failReconnect = false; throw new Error('fixture reconnect failure'); } return { serverRunning: true, tunnelStatus: config.tunnelId ? 'running' : 'disabled' }; }
  });
  try {
    await handlers.saveAdditionalTunnel({ originalTunnelId: original, tunnelId: original, label: 'Personal', apiKey: '' });
    assert.equal(store.launcherLabel(original), 'Personal');
    assert.equal(primary.getApiKey(), 'runtime-first-123456', 'editing the first connection retains its encrypted key');
    await handlers.saveAdditionalTunnel({ tunnelId: second, label: 'School', apiKey: 'runtime-school-123456' });
    const changed = await handlers.saveAdditionalTunnel({ originalTunnelId: second, tunnelId: renamed, label: 'Work', apiKey: '' });
    assert.equal(changed.ok, true);
    assert.equal(store.runtimeConnections()[0].apiKey, 'runtime-school-123456', 'renaming an existing ID retains its stored key');
    assert.equal(store.list()[0].tunnelId, renamed);
    assert.equal(JSON.stringify(changed).includes('runtime-school-123456'), false);
    await assert.rejects(() => handlers.saveAdditionalTunnel({ originalTunnelId: original, tunnelId: renamed, label: 'Duplicate' }), /Already configured/);
    await handlers.removeAdditionalTunnel(original);
    assert.equal(config.tunnelId, renamed, 'removing the first row retains the other connection');
    assert.equal(settingsUpdates.at(-1).tunnelApiKey, undefined, 'promotion transfers a sealed record, not a plaintext replacement');
    assert.equal(primary.getApiKey(), 'runtime-school-123456');
    assert.equal(store.launcherLabel(renamed), 'Work');
    assert.equal(store.list().length, 0, 'promoted connection is not started twice');
    failReconnect = true;
    await assert.rejects(() => handlers.removeAdditionalTunnel(renamed), /fixture reconnect failure/);
    assert.equal(config.tunnelId, renamed, 'failed removal restores the previous connection');
    assert.equal(primary.getApiKey(), 'runtime-school-123456');
    await handlers.removeAdditionalTunnel(renamed);
    assert.equal(config.tunnelId, '', 'the final tunnel can be removed');
    assert.equal(config.port, 3333);
    assert.equal(config.token, 'local-token', 'removal retains local authentication');
    assert.equal(primary.getApiKey(), '', 'removal clears the final runtime key');
    assert.equal(reconnects, 3);
    await assert.rejects(() => handlers.saveAdditionalTunnel({ originalTunnelId: renamed, tunnelId: renamed, apiKey: 'runtime-old-123456' }), /no longer exists/);
    store.upsert({ tunnelId: renamed, label: 'Remaining connection', apiKey: 'runtime-remaining-123456' });
    const remaining = await handlers.saveAdditionalTunnel({ originalTunnelId: renamed, tunnelId: renamed, label: 'Edited without a launcher tunnel' });
    assert.equal(remaining.ok, true, 'remaining rows stay editable after removing the launcher connection');
    assert.equal(config.tunnelId, '');
    await handlers.removeAdditionalTunnel(renamed);
    const added = await handlers.saveAdditionalTunnel({ tunnelId: second, label: 'New connection', apiKey: 'runtime-new-123456' });
    assert.equal(added.ok, true, 'a tunnel can be added again after the final removal');
    assert.equal(config.tunnelId, second);
  } finally { fs.rmSync(directory, { recursive: true, force: true }); }
}
await case_uniform_tunnel_management();

{
  const { deriveConnectionState } = await import('../src/contracts/connection.ts');
  const assert = (await import('node:assert/strict')).default;
  for (const tunnelStatus of ['failed', 'stopped']) {
    const connected = deriveConnectionState({ serverRunning: true, tunnelStatus,
      error: 'One tunnel is offline', errorCode: 'tunnel_authentication_failed',
      additionalTunnelStatuses: [{ tunnelId: 'tunnel_peer123456', state: 'running' }] });
    assert.equal(connected.publicEndpoint.status, 'available', 'any healthy tunnel establishes overall connectivity');
    assert.equal(connected.chatgptReadiness.status, 'ready');
    assert.equal(connected.error, null, 'individual tunnel errors belong in their connection rows');
  }
  assert.equal(deriveConnectionState({ serverRunning: true, tunnelStatus: 'failed',
    additionalTunnelStatuses: [{ state: 'running', enabled: false }] }).publicEndpoint.status, 'unavailable');
}

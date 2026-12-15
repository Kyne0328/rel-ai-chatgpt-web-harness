

import { execFile } from "node:child_process";
import * as path from "node:path";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import { fileURLToPath } from "node:url";
import { importResourceModule } from './resource-path.js';

// Packaged Windows lifecycle state stays inside the existing async mutation
// queue. The native owner must acknowledge the fixed profile write before a
// clean exit or settings change is visible. Never retry via the JS store.
async function windowsLifecycleState(profile, state) {
  const unavailable = () => new Error('Desktop lifecycle state unavailable.');
  if (typeof profile !== 'string' || !path.isAbsolute(profile)
    || typeof process.resourcesPath !== 'string' || !path.isAbsolute(process.resourcesPath)) throw unavailable();
  const binary = path.join(process.resourcesPath, 'bin/relai-native/desktop-backend/relai-mcp.exe');
  const env = process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {};
  const saving = state !== undefined;
  const input = JSON.stringify(saving ? { op:'save', state } : { op:'read' });
  const receipt = await new Promise((resolve, reject) => {
    let failed = false;
    const child = execFile(binary, ['--desktop-window-session', 'lifecycle-state'], {
      cwd:profile, env, encoding:'utf8', shell:false, windowsHide:true, timeout:10000, maxBuffer:32 * 1024, killSignal:'SIGKILL'
    }, (error, stdout, stderr) => {
      if (failed || error || stderr) return reject(unavailable());
      try { resolve(JSON.parse(stdout)); } catch { reject(unavailable()); }
    });
    if (!child.stdin) return reject(unavailable());
    child.stdin.on('error', () => { failed = true; });
    child.stdin.end(input);
  });
  if (!receipt || Object.keys(receipt).length !== (saving ? 1 : 3)) throw unavailable();
  if (saving) {
    if (receipt.saved !== true) throw unavailable();
    return;
  }
  if (!receipt.state || typeof receipt.state !== 'object' || Array.isArray(receipt.state)) throw unavailable();
  if (typeof receipt.version !== 'string' || !receipt.version
    || typeof receipt.connectorRevision !== 'string' || !receipt.connectorRevision
    || cleanText(receipt.connectorRevision, 240) !== receipt.connectorRevision) throw unavailable();
  const startup = receipt.state;
  if (typeof startup.firstLaunch !== 'boolean' || typeof startup.updated !== 'boolean'
    || typeof startup.recoveredAfterUncleanShutdown !== 'boolean'
    || (startup.updated && (startup.firstLaunch || startup.recoveredAfterUncleanShutdown || !startup.version))
    || (startup.pendingConnectorRefreshRevision !== '' && startup.pendingConnectorRefreshRevision !== receipt.connectorRevision)
    || Object.hasOwn(startup, 'running') || Object.hasOwn(startup, 'connectorRevision')) throw unavailable();
  return receipt;
}

function createDesktopLifecycleManager(options = {}) {
  const {
    app,
    platform = process.platform,
    env = process.env,
    argv = process.argv,
    execPath = process.execPath,
    now = () => new Date().toISOString(),
    onLog = () => {},
    readStateFile,
    writeStateFile,
    errorCodes = {},
    connectorRevision
  } = options;
  if (!app || typeof app.getVersion !== 'function') throw new TypeError('Electron app is required.');
  const windows = process.platform === 'win32' && app.isPackaged === true;
  // Capture the session's fixed userData directory once. Never use a
  // fallback working directory or resolve the JS store in packaged Windows.
  const profile = windows ? app.getPath('userData') : null;
  const statePath = windows ? null : path.join(safeUserDataPath(app), 'desktop-lifecycle.json');
  const loginItemIdentity = { path: execPath, args: ['--background'] };
  const startupSupport = detectStartupSupport({ app, platform, env });
  // Packaged Windows gets its revision on the same native lifecycle read.
  // Never substitute a source manifest, injected key or an empty revision.
  let currentConnectorRevision = windows ? ''
    : cleanText(connectorRevision === undefined ? readConnectorRevision(app) : connectorRevision, 240);
  const codes = {
    unsupported: errorCodes.STARTUP_SETTING_NOT_SUPPORTED || 'startup_setting_not_supported',
    failed: errorCodes.STARTUP_SETTING_FAILED || 'startup_setting_failed',
    state: errorCodes.LIFECYCLE_STATE_FAILED || 'lifecycle_state_failed'
  };
  let launchId = '';
  let mutationQueue = Promise.resolve();
  const serialize = operation => {
    const pending = mutationQueue.then(operation, operation);
    mutationQueue = pending.catch(() => {});
    return pending;
  };
  let status = baseStatus(app, startupSupport, currentConnectorRevision);

  async function start() {
    const previous = await readState();
    const currentVersion = cleanVersion(app.getVersion());
    // Windows receives the startup decision, not the old running flag or
    // connector identity. It cannot reclassify a native recovery in JS.
    const { firstLaunch, updated, recoveredAfterUncleanShutdown, pendingConnectorRefreshRevision } =
      windows ? previous : legacyStartupDecision(previous, currentVersion, currentConnectorRevision);
    const connectorRefreshRequired = Boolean(pendingConnectorRefreshRevision);
    const launchAtLogin = readLaunchAtLogin();
    launchId = crypto.randomUUID();
    status = {
      ...baseStatus(app, startupSupport, currentConnectorRevision),
      currentVersion,
      previousVersion: updated ? cleanVersion(previous.version) : '',
      firstLaunch,
      updated,
      pendingConnectorRefreshRevision,
      connectorRefreshRequired,
      recoveredAfterUncleanShutdown,
      launchCount: Math.max(0, Number(previous.launchCount || 0)) + 1,
      launchedAt: now(),
      lastCleanExitAt: cleanText(previous.lastCleanExitAt, 80),
      launchAtLogin,
      keepAwake: previous.keepAwake === true,
      keepRunningOnClose: previous.keepRunningOnClose !== false,
      pulseEnabled: previous.pulseEnabled !== false,
      themePreference: normalizeThemePreference(previous.themePreference),
      autoDownloadUpdates: previous.autoDownloadUpdates !== false,
      updateChannel: normalizeUpdateChannel(previous.updateChannel),
      reducedBackgroundWork: previous.reducedBackgroundWork === true,
      openedAtLogin: argv.includes('--background') || launchAtLogin.openedAtLogin === true
    };
    if (!await writeState(persistedState(true))) {
      throw Object.assign(new Error('Desktop launch recovery state could not be saved.'), { code: codes.state });
    }
    recordLaunch();
    return snapshot();
  }

  async function markCleanShutdown() {
    if (!launchId) return snapshot();
    const cleanExitAt = now();
    if (!await writeState(persistedState(false, cleanExitAt))) {
      throw Object.assign(new Error('Desktop clean shutdown state could not be saved; recovery state was preserved.'), { code: codes.state });
    }
    status = { ...status, lastCleanExitAt: cleanExitAt };
    launchId = '';
    onLog('Desktop lifecycle recorded a clean shutdown.', { source: 'desktop-lifecycle' });
    return snapshot();
  }

  async function resumeAfterShutdown() {
    // An aborted update resumes this process; do not count it as a new launch.
    launchId ||= crypto.randomUUID();
    if (!await writeState(persistedState(true))) {
      throw Object.assign(new Error('Desktop recovery state could not be restored.'), { code: codes.state });
    }
    return snapshot();
  }

  function getStatus() {
    status = { ...status, launchAtLogin: readLaunchAtLogin() };
    return snapshot();
  }

  function setLaunchAtLogin(enabled) {
    if (!startupSupport.supported) {
      return { ok: false, errorCode: codes.unsupported, error: startupSupport.reason, status: getStatus() };
    }
    try {
      app.setLoginItemSettings({
        openAtLogin: enabled === true,
        openAsHidden: true,
        ...loginItemIdentity
      });
      status = { ...status, launchAtLogin: readLaunchAtLogin() };
      if (!status.launchAtLogin.supported || status.launchAtLogin.enabled !== (enabled === true)) {
        throw new Error(status.launchAtLogin.reason || 'Windows did not confirm the requested launch at sign-in setting. Check Startup apps and retry.');
      }
      onLog(`Launch at sign-in ${status.launchAtLogin.enabled ? 'enabled' : 'disabled'}.`, { source: 'desktop-lifecycle' });
      return { ok: true, status: snapshot() };
    } catch (error) {
      const message = cleanText(error?.message || error, 400) || 'Launch at sign-in could not be changed.';
      onLog(message, { source: 'desktop-lifecycle', level: 'error', code: codes.failed });
      return { ok: false, errorCode: codes.failed, error: message, status: snapshot() };
    }
  }

  async function acknowledgeConnectorRefresh() {
    if (!status.connectorRefreshRequired) return { ok: true, status: snapshot() };
    const previousPendingRevision = status.pendingConnectorRefreshRevision;
    status = { ...status, pendingConnectorRefreshRevision: '', connectorRefreshRequired: false };
    if (!await writeState(persistedState(Boolean(launchId)))) {
      status = { ...status, pendingConnectorRefreshRevision: previousPendingRevision, connectorRefreshRequired: true };
      return {
        ok: false,
        errorCode: codes.state,
        error: 'Connector refresh acknowledgement could not be saved. Try again.',
        status: snapshot()
      };
    }
    onLog('ChatGPT connector refresh notice acknowledged.', { source: 'desktop-lifecycle' });
    return { ok: true, status: snapshot() };
  }

  async function setKeepAwake(enabled) {
    const previous = status.keepAwake === true;
    const next = enabled === true;
    if (next === previous) return { ok: true, status: snapshot() };
    status = { ...status, keepAwake: next };
    if (!await writeState(persistedState(Boolean(launchId)))) {
      status = { ...status, keepAwake: previous };
      return {
        ok: false,
        errorCode: codes.state,
        error: 'Keep-awake setting could not be saved. Try again.',
        status: snapshot()
      };
    }
    onLog(`Keep computer awake ${next ? 'enabled' : 'disabled'}.`, { source: 'desktop-lifecycle' });
    return { ok: true, status: snapshot() };
  }

  async function setPreferences(patch = {}) {
    if (!patch || typeof patch !== 'object' || Array.isArray(patch)) {
      return { ok: false, errorCode: codes.state, error: 'App preferences are invalid.', status: snapshot() };
    }
    const fields = ['keepRunningOnClose', 'pulseEnabled', 'autoDownloadUpdates', 'reducedBackgroundWork'];
    const previous = {
      ...Object.fromEntries(fields.map(field => [field, status[field] === true])),
      themePreference: normalizeThemePreference(status.themePreference),
      updateChannel: normalizeUpdateChannel(status.updateChannel)
    };
    const next = { ...previous };
    let changed = false;
    for (const field of fields) {
      if (!Object.hasOwn(patch, field)) continue;
      if (typeof patch[field] !== 'boolean') {
        return { ok: false, errorCode: codes.state, error: 'App preferences must use on/off values.', status: snapshot() };
      }
      next[field] = patch[field];
      if (next[field] !== previous[field]) changed = true;
    }
    if (Object.hasOwn(patch, 'themePreference')) {
      if (!['system', 'dark', 'light'].includes(patch.themePreference)) {
        return { ok: false, errorCode: codes.state, error: 'Theme preference is invalid.', status: snapshot() };
      }
      next.themePreference = patch.themePreference;
      if (next.themePreference !== previous.themePreference) changed = true;
    }
    if (Object.hasOwn(patch, 'updateChannel')) {
      if (!['stable', 'beta'].includes(patch.updateChannel)) {
        return { ok: false, errorCode: codes.state, error: 'Update channel is invalid.', status: snapshot() };
      }
      next.updateChannel = patch.updateChannel;
      if (next.updateChannel !== previous.updateChannel) changed = true;
    }
    if (!changed) return { ok: true, status: snapshot() };
    status = { ...status, ...next };
    if (!await writeState(persistedState(Boolean(launchId)))) {
      status = { ...status, ...previous };
      return { ok: false, errorCode: codes.state, error: 'App preferences could not be saved. Try again.', status: snapshot() };
    }
    onLog('Desktop app preferences updated.', { source: 'desktop-lifecycle' });
    return { ok: true, status: snapshot() };
  }

  function readLaunchAtLogin() {
    if (!startupSupport.supported) {
      return { supported: false, enabled: false, openedAtLogin: false, reason: startupSupport.reason };
    }
    try {
      const settings = app.getLoginItemSettings(loginItemIdentity);
      return {
        supported: true,
        enabled: settings.openAtLogin === true,
        openedAtLogin: settings.wasOpenedAtLogin === true,
        reason: ''
      };
    } catch (error) {
      return {
        supported: false,
        enabled: false,
        openedAtLogin: false,
        reason: cleanText(error?.message || error, 300) || 'Startup settings are unavailable.'
      };
    }
  }

  async function readState() {
    if (!windows) {
      const read = readStateFile ?? (await importResourceModule('src/durableState.ts')).readJsonFileAsync;
      return read(statePath, { backup: true, fallback: {} });
    }
    try {
      const receipt = await windowsLifecycleState(profile);
      if (receipt.version !== cleanVersion(app.getVersion())) throw new Error('Desktop release identity mismatch.');
      currentConnectorRevision = receipt.connectorRevision;
      return receipt.state;
    } catch {
      const message = 'Desktop launch recovery state could not be read.';
      onLog(message, { source:'desktop-lifecycle', level:'warning', code:codes.state });
      throw Object.assign(new Error(message), { code:codes.state });
    }
  }

  async function writeState(value) {
    try {
      if (windows) await windowsLifecycleState(profile, value);
      else {
        const write = writeStateFile ?? (await importResourceModule('src/durableState.ts')).writeJsonAtomicAsync;
        await write(statePath, value, { mode: 0o600, backup: true });
      }
      return true;
    } catch (error) {
      onLog(`Desktop lifecycle state could not be saved: ${cleanText(error?.message || error, 240)}`, {
        source: 'desktop-lifecycle',
        level: 'warning',
        code: codes.state
      });
      return false;
    }
  }

  function persistedState(running, lastCleanExitAt = status.lastCleanExitAt) {
    return {
      version: status.currentVersion,
      connectorRevision: status.connectorRevision,
      pendingConnectorRefreshRevision: status.pendingConnectorRefreshRevision,
      running,
      launchId,
      launchCount: status.launchCount,
      launchedAt: status.launchedAt,
      lastCleanExitAt,
      keepAwake: status.keepAwake === true,
      keepRunningOnClose: status.keepRunningOnClose !== false,
      pulseEnabled: status.pulseEnabled !== false,
      themePreference: normalizeThemePreference(status.themePreference),
      autoDownloadUpdates: status.autoDownloadUpdates !== false,
      updateChannel: normalizeUpdateChannel(status.updateChannel),
      reducedBackgroundWork: status.reducedBackgroundWork === true
    };
  }

  function recordLaunch() {
    if (status.updated) {
      onLog(`Rel.AI MCP updated from ${status.previousVersion} to ${status.currentVersion}.`, { source: 'desktop-lifecycle' });
    } else if (status.firstLaunch) {
      onLog(`Rel.AI MCP ${status.currentVersion} started for the first time.`, { source: 'desktop-lifecycle' });
    }
    if (status.recoveredAfterUncleanShutdown) {
      onLog('Rel.AI recovered after the previous desktop process ended without a clean shutdown.', {
        source: 'desktop-lifecycle',
        level: 'warning',
        code: 'unclean_shutdown_detected'
      });
    }
  }

  function snapshot() {
    return { ...status, launchAtLogin: { ...status.launchAtLogin } };
  }

  return {
    start: () => serialize(start),
    markCleanShutdown: () => serialize(markCleanShutdown),
    resumeAfterShutdown: () => serialize(resumeAfterShutdown),
    getStatus,
    acknowledgeConnectorRefresh: () => serialize(acknowledgeConnectorRefresh),
    setLaunchAtLogin,
    setKeepAwake: enabled => serialize(() => setKeepAwake(enabled)),
    setPreferences: patch => serialize(() => setPreferences(patch))
  };
}

// Development and non-Windows packages still own their local JSON state.
function legacyStartupDecision(previous, currentVersion, currentConnectorRevision) {
  const previousConnectorRevision = cleanText(previous.connectorRevision, 240);
  const previousPendingConnectorRevision = cleanText(previous.pendingConnectorRefreshRevision, 240);
  const hasDurableConnectorRefreshState = Object.hasOwn(previous, 'pendingConnectorRefreshRevision');
  const updated = Boolean(previous.version && previous.version !== currentVersion);
  const connectorChanged = Boolean(previous.version && currentConnectorRevision && (
    previousConnectorRevision
      ? previousConnectorRevision !== currentConnectorRevision
      : updated
  ));
  const migrateUntrackedConnectorRefresh = Boolean(previous.version && currentConnectorRevision && !hasDurableConnectorRefreshState);
  const pendingConnectorRefreshRevision = connectorChanged || migrateUntrackedConnectorRefresh
    ? currentConnectorRevision
    : previousPendingConnectorRevision === currentConnectorRevision
      ? currentConnectorRevision
      : '';
  return {
    firstLaunch: !previous.version,
    updated,
    recoveredAfterUncleanShutdown: previous.running === true && !updated,
    pendingConnectorRefreshRevision
  };
}

function baseStatus(app, support, connectorRevision = '') {
  return {
    currentVersion: cleanVersion(app.getVersion()),
    previousVersion: '',
    firstLaunch: false,
    updated: false,
    connectorRevision: cleanText(connectorRevision, 240),
    pendingConnectorRefreshRevision: '',
    connectorRefreshRequired: false,
    recoveredAfterUncleanShutdown: false,
    launchCount: 0,
    launchedAt: '',
    lastCleanExitAt: '',
    launchAtLogin: { supported: support.supported, enabled: false, openedAtLogin: false, reason: support.reason },
    keepAwake: false,
    keepRunningOnClose: true,
    pulseEnabled: true,
    themePreference: 'system',
    autoDownloadUpdates: true,
    updateChannel: 'stable',
    reducedBackgroundWork: false,
    openedAtLogin: false
  };
}

function readConnectorRevision(app) {
  const currentVersion = cleanVersion(app?.getVersion?.());
  const moduleRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const candidates = [];
  if (app?.isPackaged && typeof process.resourcesPath === 'string' && process.resourcesPath) {
    candidates.push(path.join(process.resourcesPath, 'release-manifest.json'));
  }
  candidates.push(path.join(moduleRoot, 'release-manifest.json'));
  for (const manifestPath of candidates) {
    try {
      const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
      if (cleanVersion(manifest.applicationVersion) !== currentVersion) continue;
      const manifestHash = cleanText(manifest.manifestHash, 80);
      if (!manifestHash) continue;
      return [
        cleanText(manifest.protocolVersion, 40),
        Number(manifest.toolSurfaceVersion || 0),
        Number(manifest.toolCount || 0),
        manifestHash,
        Number(manifest.schemaVersion || 0)
      ].join(':');
    } catch {}
  }
  return '';
}

function detectStartupSupport({ app, platform, env }) {
  if (!app.isPackaged) return { supported: false, reason: 'Launch at sign-in is available only in the installed Windows app.' };
  if (platform !== 'win32') return { supported: false, reason: 'Launch at sign-in is currently available only on Windows.' };
  if (env.PORTABLE_EXECUTABLE_DIR || env.PORTABLE_EXECUTABLE_FILE) {
    return { supported: false, reason: 'Portable builds do not register themselves to launch at sign-in.' };
  }
  if (typeof app.getLoginItemSettings !== 'function' || typeof app.setLoginItemSettings !== 'function') {
    return { supported: false, reason: 'This build does not expose Windows startup settings.' };
  }
  return { supported: true, reason: '' };
}

function safeUserDataPath(app) {
  try { return app.getPath('userData'); } catch { return process.cwd(); }
}

function cleanVersion(value) {
  return cleanText(value, 80).replace(/^v/i, '');
}

function normalizeThemePreference(value) {
  return ['dark', 'light'].includes(value) ? value : 'system';
}

function normalizeUpdateChannel(value) {
  return value === 'beta' ? 'beta' : 'stable';
}

function cleanText(value, limit) {
  const text = String(value || '').replace(/[\r\n\t]+/g, ' ').replace(/\s+/g, ' ').trim();
  if (!limit || text.length <= limit) return text;
  return `${text.slice(0, Math.max(0, limit - 1)).trimEnd()}…`;
}

export { createDesktopLifecycleManager, detectStartupSupport };

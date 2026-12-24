

import { AUTO_CHECK_INTERVAL_MS, AUTO_CHECK_DELAY_MS, createLogger, createUpdateStateStore, detectUpdateSupport } from './app-updater-state.js';
import { cleanText, isoNow, normalizeStatus, progressPayload } from './app-updater-status.js';
import { importResourceModule } from './resource-path.js';

const { runtimeMetadata } = await importResourceModule('src/runtimeCompatibility.js');
import { bindUpdaterEvents } from "./app-updater-events.js";
import { taskActivityBlockReason } from './tool-sleep-blocker.js';
import { createMacManualUpdater } from './macos-manual-updater.js';
import { compareUpdateVersions, compareVersions, isStableVersion, isUpdateVersion, parseStableVersion } from "./update-version.js";

const RELEASE_DISCOVERY_URL = 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/latest/download/latest.yml';
const RELEASE_DOWNLOAD_PREFIX = '/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/';
const RELEASE_DISCOVERY_INTERVAL_MS = 10 * 60 * 1000;
const RELEASE_DISCOVERY_MIN_INTERVAL_MS = 60 * 1000;
const UPDATE_RETRY_DELAYS_MS = Object.freeze([500, 1500]);
const TRANSIENT_UPDATE_ERROR_CODES = Object.freeze([
  'ERR_HTTP2_SERVER_REFUSED_STREAM',
  'ERR_CONNECTION_RESET',
  'ECONNRESET',
  'EPIPE',
  'ERR_TIMED_OUT',
  'ETIMEDOUT',
  'ERR_NETWORK_CHANGED'
]);

async function createAppUpdater(options = {}) {
  const {
    app,
    autoUpdater,
    platform = process.platform,
    env = process.env,
    now = () => Date.now(),
    setTimer = setTimeout,
    clearTimer = clearTimeout,
    getTaskActivity = () => ({}),
    onStatusChange = () => {},
    onBeforeInstall = async () => {},
    onInstallCommit = async () => {},
    onInstallerLaunch = async () => {},
    onInstallFailed = async () => {},
    retryDelay = delay => new Promise(resolve => setTimer(resolve, delay)),
    onLog = () => {},
    errorCodes = {},
    currentCompatibility = null,
    arch = process.arch,
    fetchImpl = globalThis.fetch,
    openUpdateFile = null,
    manualMacUpdater = null,
    shouldAutoDownload = () => false,
    getUpdateChannel = () => 'stable',
    onMacInstallerOpened = async () => {}
  } = options;
  if (!app || typeof app.getVersion !== 'function') throw new TypeError('Electron app is required.');
  if (!autoUpdater || typeof autoUpdater.on !== 'function') throw new TypeError('electron-updater autoUpdater is required.');

  const codes = {
    failed: errorCodes.UPDATE_FAILED || 'update_failed',
    unsupported: errorCodes.UPDATE_NOT_SUPPORTED || 'update_not_supported',
    busy: errorCodes.UPDATE_BUSY || 'update_busy',
    blocked: errorCodes.UPDATE_INSTALL_BLOCKED || 'update_install_blocked'
  };
  let support = await detectUpdateSupport({ app, platform, env });
  let versionAdmission;
  if (support.supported) {
    if (app.isPackaged === true && (platform === 'win32' || platform === 'linux') && process.versions.electron) {
      try {
        // Keep the owner, loader and WASM in the same sealed package ASAR.
        // Linux reuses the exact existing module; no sidecar or policy fallback.
        const owner = await import('./build/relai-windows-updater-version/src/bridge/windowsUpdaterVersion.js');
        versionAdmission = owner.createWindowsUpdaterVersionAdmission();
      } catch {
        support = { supported:false, reason:platform === 'win32'
          ? 'The installed Windows update version verifier is unavailable.'
          : 'The installed Linux update version verifier is unavailable.' };
      }
    } else {
      ({ legacyUpdateVersionAdmission:versionAdmission } = await import('./legacy-update-version-admission.js'));
    }
  }
  const installedCompatibility = currentCompatibility || runtimeMetadata();
  const store = createUpdateStateStore({ app, onLog });
  const macUpdater = platform === 'darwin' && support.supported
    ? manualMacUpdater || createMacManualUpdater({ app, arch, fetchImpl, openPath: openUpdateFile, now, onLog: message => { if (acceptsUpdaterEvent()) log(message); } })
    : null;
  const handlers = [];
  let autoCheckTimer = null;
  let releaseDiscoveryTimer = null;
  let releaseDiscoveryPromise = null;
  let lastReleaseDiscoveryAt = 0;
  let retryingOperation = null;
  let installDeferred = false;
  let installAttempt = null;
  let installLaunchUncertain = false;
  let started = false;
  let lifecycleGeneration = 0;
  let status = normalizeStatus({
    state: support.supported ? 'idle' : 'unsupported',
    supported: support.supported,
    supportReason: support.reason,
    currentVersion: app.getVersion(),
    installMode: platform === 'darwin' ? 'open_dmg' : 'restart'
  });

  function start({ preserveState = false } = {}) {
    if (started) return snapshot();
    started = true;
    lifecycleGeneration += 1;
    const generation = lifecycleGeneration;
    if (!support.supported) {
      emit({ state: 'unsupported' });
      return snapshot();
    }
    if (platform !== 'darwin') {
      autoUpdater.autoDownload = false;
      autoUpdater.autoInstallOnAppQuit = false;
      autoUpdater.disableDifferentialDownload = false;
      configureUpdateChannel();
      autoUpdater.logger = createLogger((message, options) => {
        if (status.state === 'installing' || acceptsUpdaterEvent(generation)) onLog(message, options);
      });
      bindUpdaterEvents({
        autoUpdater,
        handlers,
        status: snapshot,
        emit,
        handleError,
        handleEventError: handleUpdaterEventError,
        store,
        now,
        log,
        currentCompatibility: installedCompatibility,
        allowPrerelease,
        versionAdmission,
        isCurrent: () => acceptsUpdaterEvent(generation)
      });
    }
    void scheduleAutomaticCheck().then(fullCheckDelay => {
      if (!isCurrentGeneration(generation)) return;
      const discoveryDelay = fullCheckDelay <= AUTO_CHECK_DELAY_MS
        ? RELEASE_DISCOVERY_INTERVAL_MS
        : AUTO_CHECK_DELAY_MS;
      scheduleReleaseDiscovery(discoveryDelay);
    });
    emit(preserveState || installAttempt ? {} : { state: 'idle' });
    return snapshot();
  }

  function stop() {
    installDeferred = false;
    if (autoCheckTimer) clearTimer(autoCheckTimer);
    if (releaseDiscoveryTimer) clearTimer(releaseDiscoveryTimer);
    autoCheckTimer = null;
    releaseDiscoveryTimer = null;
    for (const [eventName, handler] of handlers.splice(0)) autoUpdater.removeListener?.(eventName, handler);
    started = false;
    lifecycleGeneration += 1;
  }

  function isCurrentGeneration(generation) {
    return started && lifecycleGeneration === generation;
  }

  function acceptsUpdaterEvent(generation = lifecycleGeneration) {
    return isCurrentGeneration(generation) && !installAttempt
      && (!retryingOperation || retryingOperation.generation === generation);
  }

  function updateBusyMessage() {
    return retryingOperation && retryingOperation.generation !== lifecycleGeneration
      ? 'A previous update action is still settling. Wait for it to finish. If it does not finish, restart Rel.AI before trying again.'
      : 'An update action is already in progress.';
  }

  async function checkForUpdates() {
    if (!support.supported) return failure(codes.unsupported, support.reason, false);
    const generation = lifecycleGeneration;
    if (!isCurrentGeneration(generation)) return { ok: true, skipped: true, status: snapshot() };
    if (isBusy()) return failure(codes.busy, updateBusyMessage(), false);
    const operation = beginUpdateOperation(generation);
    let result;
    try {
      emit({ state: 'checking', error: '', errorCode: '', integrityVerified: false, availableCompatibility: null, updateSynchronization: null });
      if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
      log('Checking for application updates.');
      try {
        configureUpdateChannel();
        if (platform === 'darwin') {
          const info = await runWithRetries('Update check', () => macUpdater.checkForUpdates({ channel: updateChannel() }), generation);
          if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
          applyMacCheckResult(info);
        } else {
          await runWithRetries('Update check', () => autoUpdater.checkForUpdates(), generation);
        }
        if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
        result = { ok: true, status: snapshot() };
      } catch (error) {
        if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
        result = handleError(error);
      }
      if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
      const checkedAt = now();
      await store.writeLastCheck(checkedAt);
      if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
      lastReleaseDiscoveryAt = checkedAt;
      void scheduleAutomaticCheck();
      return result;
    } finally {
      finishUpdateOperation(operation);
      if (result) result.status = snapshot();
    }
  }

  async function downloadUpdate() {
    if (installAttempt) return failure(codes.busy, updateBusyMessage(), false);
    if (!support.supported) return failure(codes.unsupported, support.reason, false);
    const generation = lifecycleGeneration;
    if (!isCurrentGeneration(generation)) return { ok: true, skipped: true, status: snapshot() };
    if (retryingOperation) return failure(codes.busy, updateBusyMessage(), false);
    if (status.state === 'downloaded') return { ok: true, status: snapshot() };
    if (status.state !== 'available') return failure(codes.busy, 'No downloadable update is currently available.', false);
    const operation = beginUpdateOperation(generation);
    let result;
    try {
      emit({ state: 'downloading', progress: progressPayload({ percent: 0 }), error: '', errorCode: '', integrityVerified: false });
      if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
      log(`Downloading Rel.AI MCP ${status.availableVersion || 'update'}.`);
      if (platform === 'darwin') {
        const info = await runWithRetries('Update download', () => macUpdater.downloadUpdate({
          version: status.availableVersion,
          onProgress: progress => {
            if (isCurrentGeneration(generation)) emit({ state: 'downloading', progress: progressPayload(progress) });
          }
        }), generation);
        if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
        applyMacDownloadResult(info);
      } else {
        await runWithRetries('Update download', () => autoUpdater.downloadUpdate(), generation);
      }
      if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
      return result = { ok: true, status: snapshot() };
    } catch (error) {
      if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true, status: snapshot() };
      return result = handleError(error);
    } finally {
      finishUpdateOperation(operation);
      if (result) result.status = snapshot();
    }
  }

  function installUpdate(options = {}) {
    return requestInstall('direct', options);
  }

  function deferInstallUntilIdle() {
    return requestInstall('defer');
  }

  function resumeDeferredInstall() {
    return requestInstall('resume');
  }

  async function requestInstall(mode, options = {}) {
    // Unsupported, portable and unverified packages have no admission owner.
    // Never try a second implementation. A stopped deferred loop is a no-op.
    if (!support.supported) return mode === 'resume'
      ? { ok:true, skipped:true, status:snapshot() }
      : failure(codes.unsupported, support.reason, false);

    // No await from state capture through the single-flight claim. Only sample
    // the shared Work blocker when requested; a deferred transition back to
    // direct admission takes a fresh snapshot before invoking any callbacks.
    let taskBlock = '';
    let decision;
    try {
      decision = versionAdmission.install(mode, {
        attempt:Boolean(installAttempt), started, retrying:Boolean(retryingOperation),
        state:status.state, verified:status.integrityVerified, deferred:installDeferred
      }, () => {
        taskBlock = taskActivityBlockReason(getTaskActivity(), 'installing the update');
        return { blocked:Boolean(taskBlock), deferIfBusy:Boolean(taskBlock) && options.deferIfBusy === true };
      });
    } catch {
      return failure(codes.failed, 'The update install verifier is unavailable.', false);
    }
    switch (decision) {
      case 'busy': return failure(codes.busy, updateBusyMessage(), false);
      case 'skip': return { ok:true, skipped:true, status:snapshot() };
      case 'unverified': {
        const guidance = mode === 'defer' ? 'Download and verify the update before scheduling installation.'
          : platform === 'darwin' ? 'Download and verify the update before opening the macOS installer.'
            : 'Download and verify the update before installing it.';
        return failure(codes.busy, guidance, false);
      }
      case 'blocked': return failure(codes.blocked, taskBlock, true);
      case 'recheck-deferral': return deferInstallUntilIdle();
      case 'arm':
        installDeferred = true;
        log(`Update ${status.availableVersion || ''} will install automatically when active Rel.AI work finishes.`);
        onStatusChange(snapshot());
        return { ok:true, deferred:true, status:snapshot() };
      case 'waiting': return { ok:true, deferred:true, status:snapshot() };
      case 'direct': return installUpdate();
      case 'consume-deferred':
        installDeferred = false;
        return installUpdate();
      case 'begin': break;
      default: return failure(codes.failed, 'The update install verifier is unavailable.', false);
    }
    installDeferred = false;
    if (platform === 'darwin') return openMacUpdate();
    const attempt = { launchInvoked: false, recovery: null, onError: null };
    installAttempt = attempt;
    // Shutdown removes normal discovery listeners. This observer owns installer
    // failures until the process exits, including electron-updater's async errors.
    attempt.onError = error => { void recoverInstallAttempt(attempt, error); };
    autoUpdater.on('error', attempt.onError);
    emit({ state: 'installing', error: '', errorCode: '' });
    log(`Closing Rel.AI MCP to install ${status.availableVersion || 'update'}. The app will reopen automatically when the update is done.`);
    try {
      await onBeforeInstall();
      if (attempt.recovery) return await attempt.recovery;
      await onInstallCommit();
      if (attempt.recovery) return await attempt.recovery;
      await onInstallerLaunch();
      if (attempt.recovery) return await attempt.recovery;
      attempt.launchInvoked = true;
      // BaseUpdater returns void and emits errors; some adapters also reject.
      // Returning here acknowledges the request, not successful installation.
      await autoUpdater.quitAndInstall(true, true);
      if (attempt.recovery) return await attempt.recovery;
      return { ok: true, installing: true, status: snapshot() };
    } catch (error) {
      return recoverInstallAttempt(attempt, error);
    }
  }

  function recoverInstallAttempt(attempt, error) {
    if (attempt.recovery) return attempt.recovery;
    const launchUncertain = attempt.launchInvoked;
    if (launchUncertain) installLaunchUncertain = true;
    attempt.recovery = Promise.resolve().then(async () => {
      try {
        await onInstallFailed(error, { launchUncertain });
      } catch (recoveryError) {
        log(`Update recovery failed: ${cleanText(recoveryError?.message || recoveryError, 400)}`, {
          level: 'warning',
          code: codes.failed
        });
      }
      if (launchUncertain) {
        const message = 'The installer outcome could not be confirmed. Local work is paused. Quit Rel.AI and verify that the installer has finished before reopening or trying another update.';
        log(cleanText(error?.message || error, 600), { level: 'error', code: codes.failed });
        emit({ state: 'error', errorCode: codes.failed, error: message, integrityVerified: false, progress: null });
        return failure(codes.failed, message, false);
      }
      autoUpdater.removeListener?.('error', attempt.onError);
      installAttempt = null;
      return handleInstallPreparationError(error);
    });
    return attempt.recovery;
  }

  async function openMacUpdate() {
    const generation = lifecycleGeneration;
    const operation = beginUpdateOperation(generation);
    operation.openingMacInstaller = true;
    let result;
    let handedOff = false;
    try {
      onStatusChange(snapshot());
      if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true };
      await macUpdater.openDownloaded(status.availableVersion);
      if (!isCurrentGeneration(generation)) return result = { ok: true, skipped: true };
      log(`Opened verified macOS update ${status.availableVersion || ''} for manual installation.`);
      handedOff = true;
      await onMacInstallerOpened(); // This callback intentionally stops the updater during shutdown.
      return result = { ok: true, opened: true };
    } catch (error) {
      if (!isCurrentGeneration(generation)) {
        return result = handedOff ? failure(codes.failed, updateRecoveryMessage(error), true) : { ok: true, skipped: true };
      }
      return result = handleError(error);
    } finally {
      finishUpdateOperation(operation);
      if (result) result.status = snapshot();
    }
  }

  function applyMacCheckResult(info = {}) {
    const availableVersion = String(info.version || '').trim();
    if (!isUpdateVersion(availableVersion, { allowPrerelease: allowPrerelease() })) throw new Error('Update metadata contains an invalid version for the selected release channel.');
    if (!isUpdateVersion(status.currentVersion, { allowPrerelease: true })) {
      throw new Error('The installed application version is invalid, so the update cannot be trusted.');
    }
    if (compareUpdateVersions(availableVersion, status.currentVersion, { allowPrerelease: true }) <= 0) {
      log('Rel.AI MCP is up to date.');
      emit({
        state: 'up_to_date', availableVersion: '', releaseDate: '', releaseNotes: [],
        availableCompatibility: null, updateSynchronization: null,
        checkedAt: isoNow(now), downloadedAt: '', progress: null,
        integrityVerified: false, error: '', errorCode: ''
      });
      return;
    }
    log(`Application update ${availableVersion} was found.`);
    emit({
      state: 'available', availableVersion,
      availableCompatibility: null, updateSynchronization: null,
      releaseDate: cleanText(info.releaseDate, 80), releaseNotes: info.releaseNotes,
      checkedAt: isoNow(now), downloadedAt: '', progress: null,
      integrityVerified: false, error: '', errorCode: ''
    });
  }

  function applyMacDownloadResult(info = {}) {
    const downloadedVersion = String(info.version || '').trim();
    if (!isUpdateVersion(downloadedVersion, { allowPrerelease: allowPrerelease() }) || downloadedVersion !== status.availableVersion) {
      throw new Error(`Downloaded update version ${downloadedVersion || 'unknown'} does not match expected version ${status.availableVersion || 'unknown'}.`);
    }
    log(`Application update ${downloadedVersion} passed SHA-256 release verification and is ready to open.`);
    emit({
      state: 'downloaded', availableVersion: downloadedVersion,
      releaseDate: cleanText(info.releaseDate, 80) || status.releaseDate,
      releaseNotes: info.releaseNotes || status.releaseNotes,
      downloadedAt: isoNow(now),
      progress: progressPayload({ percent: 100, total: status.progress?.total, transferred: status.progress?.total }),
      integrityVerified: true, error: '', errorCode: ''
    });
  }

  async function discoverUpdate({ force = false } = {}) {
    if (!support.supported || !started || installAttempt) return { ok: true, skipped: true, status: snapshot() };
    if (['available', 'downloading', 'downloaded', 'installing'].includes(status.state)) {
      return { ok: true, skipped: true, status: snapshot() };
    }
    const discoveryAt = now();
    if (!force && lastReleaseDiscoveryAt > 0 && discoveryAt - lastReleaseDiscoveryAt < RELEASE_DISCOVERY_MIN_INTERVAL_MS) {
      return { ok: true, skipped: true, status: snapshot() };
    }
    if (releaseDiscoveryPromise) return releaseDiscoveryPromise;
    lastReleaseDiscoveryAt = discoveryAt;
    const discoveryGeneration = lifecycleGeneration;
    releaseDiscoveryPromise = (async () => {
      try {
        if (allowPrerelease()) return await checkForUpdates();
        const latestVersion = await fetchLatestReleaseVersion(fetchImpl);
        if (!started || lifecycleGeneration !== discoveryGeneration) {
          return { ok: true, skipped: true, status: snapshot() };
        }
        if (!isStableVersion(status.currentVersion)) {
          throw new Error('The installed application version is invalid, so release discovery cannot compare versions.');
        }
        if (compareVersions(latestVersion, status.currentVersion) <= 0) {
          return { ok: true, newer: false, latestVersion, status: snapshot() };
        }
        log(`Newly published release ${latestVersion} detected. Verifying update metadata.`);
        return await checkForUpdates();
      } catch (error) {
        if (!isCurrentGeneration(discoveryGeneration)) return { ok: true, skipped: true, status: snapshot() };
        log(`Could not check for a newly published release: ${cleanText(error?.message || error, 400)}`, {
          level: 'warning',
          code: 'update_discovery_failed'
        });
        return { ok: false, retryable: true, status: snapshot() };
      } finally {
        releaseDiscoveryPromise = null;
      }
    })();
    return releaseDiscoveryPromise;
  }

  function scheduleReleaseDiscovery(delay = RELEASE_DISCOVERY_INTERVAL_MS) {
    if (!support.supported || !started) return;
    if (releaseDiscoveryTimer) clearTimer(releaseDiscoveryTimer);
    const generation = lifecycleGeneration;
    releaseDiscoveryTimer = setTimer(() => {
      if (!isCurrentGeneration(generation)) return;
      releaseDiscoveryTimer = null;
      void discoverUpdate().finally(() => {
        if (isCurrentGeneration(generation)) scheduleReleaseDiscovery(RELEASE_DISCOVERY_INTERVAL_MS);
      });
    }, Math.max(AUTO_CHECK_DELAY_MS, delay));
    releaseDiscoveryTimer?.unref?.();
  }

  async function scheduleAutomaticCheck() {
    if (!support.supported || !started) return 0;
    const generation = lifecycleGeneration;
    const lastCheck = await store.readLastCheck();
    if (!isCurrentGeneration(generation)) return 0;
    if (autoCheckTimer) clearTimer(autoCheckTimer);
    const elapsed = lastCheck > 0 ? Math.max(0, now() - lastCheck) : 0;
    const delay = lastCheck > 0 && elapsed < AUTO_CHECK_INTERVAL_MS
      ? AUTO_CHECK_INTERVAL_MS - elapsed
      : AUTO_CHECK_DELAY_MS;
    autoCheckTimer = setTimer(() => {
      if (!isCurrentGeneration(generation)) return;
      autoCheckTimer = null;
      void checkForUpdates();
    }, delay);
    autoCheckTimer?.unref?.();
    return delay;
  }

  function beginUpdateOperation(generation) {
    let settle;
    const settled = new Promise(resolve => { settle = resolve; });
    retryingOperation = { generation, settled, settle };
    return retryingOperation;
  }

  function finishUpdateOperation(operation) {
    operation.settle();
    if (retryingOperation !== operation) return;
    retryingOperation = null;
    if (started && (lifecycleGeneration !== operation.generation || operation.openingMacInstaller)) onStatusChange(snapshot());
  }

  async function runWithRetries(label, action, generation) {
    for (let attempt = 0; attempt <= UPDATE_RETRY_DELAYS_MS.length; attempt += 1) {
      if (!isCurrentGeneration(generation)) return;
      try {
        return await action();
      } catch (error) {
        if (!isCurrentGeneration(generation)) return;
        if (!isTransientUpdateError(error) || attempt >= UPDATE_RETRY_DELAYS_MS.length) throw error;
        const delay = UPDATE_RETRY_DELAYS_MS[attempt];
        log(`${label} hit a transient network error. Retrying in ${delay} ms (${attempt + 2}/${UPDATE_RETRY_DELAYS_MS.length + 1}).`, { level: 'warning', code: 'update_retry' });
        await retryDelay(delay);
      }
    }
  }

  function handleUpdaterEventError(error) {
    // The awaited check/download owns failures while it is running. electron-updater can
    // emit the same error before rejecting, so handling both paths would duplicate status
    // changes, logs, and user notifications.
    if (retryingOperation || installAttempt) return;
    return handleError(error);
  }

  function handleError(error) {
    const technicalMessage = cleanText(error instanceof Error ? error.message : error, 600) || 'The application update failed.';
    const message = updateRecoveryMessage(error);
    log(technicalMessage, { level: 'error', code: codes.failed });
    emit({ state: 'error', errorCode: codes.failed, error: message, progress: null, integrityVerified: false });
    return failure(codes.failed, message, true);
  }

  function handleInstallPreparationError(error) {
    const technicalMessage = cleanText(error instanceof Error ? error.message : error, 600) || 'The application update could not be prepared.';
    const message = 'Rel.AI could not prepare the update safely. The current version was not replaced. Try again.';
    log(technicalMessage, { level: 'error', code: codes.failed });
    emit({ state: 'downloaded', errorCode: codes.failed, error: message, integrityVerified: true });
    return failure(codes.failed, message, true);
  }

  function isBusy() {
    return Boolean(retryingOperation || installAttempt) || ['checking', 'downloading', 'installing'].includes(status.state);
  }

  function failure(errorCode, error, retryable) {
    return { ok: false, errorCode, error, retryable, status: snapshot() };
  }

  function emit(patch) {
    const generation = lifecycleGeneration;
    const previousState = status.state;
    const previousVersion = status.availableVersion;
    status = normalizeStatus({ ...status, ...patch });
    if (status.state !== 'downloaded') installDeferred = false;
    onStatusChange(snapshot());
    const newlyAvailable = status.state === 'available'
      && (previousState !== 'available' || previousVersion !== status.availableVersion);
    if (newlyAvailable && isCurrentGeneration(generation) && shouldAutoDownload() === true) {
      const pending = retryingOperation?.settled;
      queueMicrotask(async () => {
        await pending;
        if (isCurrentGeneration(generation) && status.state === 'available') void downloadUpdate();
      });
    }
  }

  function snapshot() {
    const current = retryingOperation && retryingOperation.generation !== lifecycleGeneration && status.state !== 'installing'
      ? {
        ...status, state: 'error', errorCode: codes.busy, error: updateBusyMessage(),
        progress: null, integrityVerified: false, canCheck: false, canDownload: false, canInstall: false
      }
      : retryingOperation?.openingMacInstaller ? normalizeStatus({ ...status, state: 'installing' }) : status;
    const installBlockedReason = current.canInstall
      ? taskActivityBlockReason(getTaskActivity(), 'installing the update')
      : '';
    return {
      ...current,
      progress: current.progress ? { ...current.progress } : null,
      updateChannel: updateChannel(),
      installLaunchUncertain,
      ...(installLaunchUncertain ? { canCheck: false, canDownload: false, canInstall: false } : {}),
      installDeferred,
      installBlockedReason,
      canDeferInstall: Boolean(installBlockedReason) && !installDeferred
    };
  }

  function updateChannel() {
    return getUpdateChannel() === 'beta' ? 'beta' : 'stable';
  }

  function allowPrerelease() {
    return updateChannel() === 'beta';
  }

  function configureUpdateChannel() {
    if (platform !== 'darwin' && support.supported) autoUpdater.allowPrerelease = allowPrerelease();
  }

  function log(message, options = {}) {
    onLog(cleanText(message, 1000), { source: 'updater', ...options });
  }

  return { start, stop, getStatus: snapshot, discoverUpdate, checkForUpdates, downloadUpdate, installUpdate, deferInstallUntilIdle, resumeDeferredInstall };
}

async function fetchLatestReleaseVersion(fetchImpl) {
  if (typeof fetchImpl !== 'function') throw new TypeError('A fetch implementation is required for release discovery.');
  const response = await fetchImpl(RELEASE_DISCOVERY_URL, {
    method: 'HEAD',
    redirect: 'manual',
    headers: { 'User-Agent': 'Rel.AI-MCP-Updater' }
  });
  const statusCode = Number(response?.status || 0);
  if (![301, 302, 303, 307, 308].includes(statusCode)) {
    throw new Error(`Release discovery request failed with HTTP ${statusCode || 'unknown'}.`);
  }
  const version = releaseVersionFromLocation(response?.headers?.get?.('location'));
  if (!version) throw new Error('Release discovery returned an invalid GitHub release redirect.');
  return version;
}

function releaseVersionFromLocation(value) {
  try {
    const url = new URL(String(value || ''), RELEASE_DISCOVERY_URL);
    if (url.protocol !== 'https:' || url.hostname !== 'github.com') return '';
    if (!url.pathname.startsWith(RELEASE_DOWNLOAD_PREFIX) || !url.pathname.endsWith('/latest.yml')) return '';
    const encodedVersion = url.pathname.slice(RELEASE_DOWNLOAD_PREFIX.length, -'/latest.yml'.length);
    if (!encodedVersion || encodedVersion.includes('/')) return '';
    const version = decodeURIComponent(encodedVersion).replace(/^v/i, '');
    return isStableVersion(version) ? version : '';
  } catch {
    return '';
  }
}

function isTransientUpdateError(error) {
  const code = cleanText(error?.code, 120).toUpperCase();
  const message = cleanText(error instanceof Error ? error.message : error, 600).toUpperCase();
  return TRANSIENT_UPDATE_ERROR_CODES.some(candidate => code.includes(candidate) || message.includes(candidate));
}

function updateRecoveryMessage(error) {
  const technicalMessage = cleanText(error instanceof Error ? error.message : error, 600);
  if (isTransientUpdateError(error)) {
    return 'Rel.AI could not reach the update service. Check your internet connection and try again.';
  }
  if (/invalid stable version|cannot be trusted|does not match expected version|metadata version|SHA-256|checksum|untrusted update URL|untrusted download URL/i.test(technicalMessage)) {
    return 'Rel.AI could not verify this update. Check for updates again. If the problem continues, install the latest release from GitHub Releases.';
  }
  return 'Rel.AI could not complete the update. Try again. If the problem continues, open Troubleshooting for technical details.';
}

export {
  AUTO_CHECK_DELAY_MS,
  AUTO_CHECK_INTERVAL_MS,
  RELEASE_DISCOVERY_INTERVAL_MS,
  RELEASE_DISCOVERY_MIN_INTERVAL_MS,
  RELEASE_DISCOVERY_URL,
  compareVersions,
  createAppUpdater,
  detectUpdateSupport,
  fetchLatestReleaseVersion,
  isStableVersion,
  normalizeStatus,
  parseStableVersion,
  progressPayload,
  releaseVersionFromLocation
};

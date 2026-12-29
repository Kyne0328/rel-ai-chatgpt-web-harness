import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createUpdateStateStore } from '../electron/app-updater-state.js';

import {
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
} from "../electron/app-updater.js";

class FakeUpdater extends EventEmitter {
  constructor({ checkFailures = [], downloadFailures = [] } = {}) {
    super();
    this.checkCalls = 0;
    this.downloadCalls = 0;
    this.installCalls = [];
    this.checkFailures = [...checkFailures];
    this.downloadFailures = [...downloadFailures];
  }
  async checkForUpdates() {
    this.checkCalls += 1;
    const error = this.checkFailures.shift();
    if (error) { this.emit('error', error); throw error; }
  }
  async downloadUpdate() {
    this.downloadCalls += 1;
    const error = this.downloadFailures.shift();
    if (error) { this.emit('error', error); throw error; }
  }
  quitAndInstall(silent, forceRunAfter) { this.installCalls.push({ silent, forceRunAfter }); }
}

// The Windows and Linux source gates already built this ordinary private backend.
const nativeCheckTime = process.platform === 'win32' || process.platform === 'linux';
const resourcesDescriptor = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
if (nativeCheckTime) {
  assert.equal(process.versions.electron, undefined);
  const resources = fs.realpathSync(path.join(import.meta.dirname, '..'));
  const name = process.platform === 'win32' ? 'relai-mcp.exe' : 'relai-mcp';
  assert.ok(fs.lstatSync(path.join(resources, 'bin/relai-native/desktop-backend', name)).isFile());
  Object.defineProperty(process, 'resourcesPath', { value:resources, configurable:true });
}
const roots = [];

async function waitFor(condition, message, timeoutMs = 2000) {
  const deadline = Date.now() + timeoutMs;
  while (!condition()) {
    if (Date.now() >= deadline) assert.fail(message);
    await new Promise(resolve => setTimeout(resolve, 5));
  }
}

async function createHarness({ currentVersion = '0.20.7', packaged = true, env = {}, platform = 'win32', manualMacUpdater = null, activeCalls = 0, activeTaskCount = 0, taskState = 'idle', tasks = [], checkFailures = [], downloadFailures = [], currentCompatibility = null, lastCheckAt = 0, fetchImpl = globalThis.fetch, now = () => Date.parse('2026-07-25T00:00:00.000Z'), autoDownloadUpdates = false, updateChannel = 'stable', beforeInstallError = null, commitCallback = null, onMacInstallerOpened } = {}) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-updater-'));
  roots.push(temp);
  if (lastCheckAt > 0) fs.writeFileSync(path.join(temp, 'update-state.json'), `${JSON.stringify({ lastCheckAt })}\n`);
  const fake = new FakeUpdater({ checkFailures, downloadFailures });
  const statuses = [];
  const logs = [];
  const timers = [];
  const activity = { activeCalls, activeTaskCount, state: taskState, tasks };
  let beforeInstall = 0;
  let installCommit = 0;
  let installerLaunch = 0;
  let installRecovery = 0;
  const updater = await createAppUpdater({
    app: {
      isPackaged: packaged,
      getVersion: () => currentVersion,
      getPath: () => temp
    },
    autoUpdater: fake,
    platform,
    manualMacUpdater,
    openUpdateFile: () => assert.fail('Updater unit must not open a DMG.'),
    onMacInstallerOpened,
    env,
    now,
    fetchImpl,
    setTimer: (callback, delay) => {
      const timer = { callback, delay, unref() {} };
      timers.push(timer);
      return timer;
    },
    clearTimer: () => {},
    getTaskActivity: () => ({ ...activity, tasks: [...activity.tasks] }),
    onStatusChange: status => statuses.push(status),
    onBeforeInstall: () => {
      beforeInstall += 1;
      if (beforeInstallError) throw beforeInstallError;
    },
    onInstallCommit: async () => { installCommit += 1; if (commitCallback) await commitCallback(); },
    onInstallerLaunch: () => { installerLaunch += 1; },
    onInstallFailed: () => { installRecovery += 1; },
    shouldAutoDownload: () => autoDownloadUpdates,
    getUpdateChannel: () => updateChannel,
    retryDelay: async () => {},
    onLog: (message, options) => logs.push({ message, options }),
    currentCompatibility: currentCompatibility || {
      applicationVersion: currentVersion,
      schemaVersion: 3,
      manifestHash: 'hash-current',
      deviceProtocolVersion: 1,
      minimumCompatibleDeviceProtocol: 1
    },
    errorCodes: {
      UPDATE_FAILED: 'update_failed',
      UPDATE_NOT_SUPPORTED: 'update_not_supported',
      UPDATE_BUSY: 'update_busy',
      UPDATE_INSTALL_BLOCKED: 'update_install_blocked'
    }
  });
  return {
    updater, fake, statuses, logs, timers, activity,
    beforeInstall: () => beforeInstall,
    installCommit: () => installCommit,
    installerLaunch: () => installerLaunch,
    installRecovery: () => installRecovery
  };
}

// The legacy non-Windows/development store loads through ESM. Two queued
// checks must persist their own timestamps, not both observe the newest cache.
const legacyChecks = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-legacy-updater-checks-'));
roots.push(legacyChecks);
const legacyState = path.join(legacyChecks, 'update-state.json');
const legacyStore = createUpdateStateStore({
  app: { isPackaged: false, getPath(key) { assert.equal(key, 'userData'); return legacyChecks; } },
  onLog: line => assert.fail(line)
});
const firstLegacyCheck = Date.parse('2026-07-24T23:59:00.000Z');
const secondLegacyCheck = firstLegacyCheck + 1000;
await Promise.all([legacyStore.writeLastCheck(firstLegacyCheck), legacyStore.writeLastCheck(secondLegacyCheck)]);
assert.equal(await legacyStore.readLastCheck(), secondLegacyCheck);
assert.deepEqual(JSON.parse(fs.readFileSync(legacyState, 'utf8')), { lastCheckAt: secondLegacyCheck });
assert.deepEqual(JSON.parse(fs.readFileSync(legacyState + '.bak', 'utf8')), { lastCheckAt: firstLegacyCheck });

const supportApp = {
  isPackaged: true,
  getVersion: () => '0.20.7',
  getPath: () => os.tmpdir()
};
assert.deepEqual(await detectUpdateSupport({ app: { ...supportApp, isPackaged: false }, platform: 'win32', env: {} }), {
  supported: false,
  reason: 'Updates are available only in an installed Rel.AI MCP build.'
});
assert.match((await detectUpdateSupport({ app: supportApp, platform: 'win32', env: { PORTABLE_EXECUTABLE_DIR: 'C:\\Portable' } })).reason, /Portable builds/);
assert.equal((await detectUpdateSupport({ app: supportApp, platform: 'win32', env: {} })).supported, true);
if (process.platform === 'linux') {
  const resources = process.resourcesPath;
  const appImage = { APPIMAGE:'/opt/Rel.AI-MCP.AppImage' };
  const linux = env => detectUpdateSupport({ app:supportApp, platform:'linux', env });
  assert.deepEqual(await linux(appImage), { supported:true, reason:'' });
  const appImageUpdater = await createHarness({ platform:'linux', env:appImage });
  assert.equal(appImageUpdater.updater.start().state, 'idle');
  assert.equal((await appImageUpdater.updater.checkForUpdates()).ok, true);
  assert.equal(appImageUpdater.fake.checkCalls, 1);
  appImageUpdater.updater.stop();

  const debResources = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-updater-deb-'));
  roots.push(debResources);
  const asset = 'bin/relai-native/desktop-backend/relai-mcp';
  const marker = path.join(debResources, 'package-type');
  Object.defineProperty(process, 'resourcesPath', { value:debResources, configurable:true });
  try {
    fs.writeFileSync(marker, 'deb\n');
    const missing = await createHarness({ platform:'linux', env:appImage });
    assert.equal(missing.updater.start().state, 'unsupported');
    assert.equal((await missing.updater.checkForUpdates()).errorCode, 'update_not_supported');
    assert.equal(missing.fake.checkCalls, 0);
    assert.equal(missing.timers.length, 0);
    missing.updater.stop();
    assert.match((await linux({})).reason, /support check is unavailable/);
    fs.mkdirSync(path.dirname(path.join(debResources, asset)), { recursive:true });
    fs.copyFileSync(path.join(resources, asset), path.join(debResources, asset), fs.constants.COPYFILE_EXCL);
    assert.equal((await linux({})).supported, true,
      'installed DEB builds must use electron-updater instead of sending users to App Center');
    fs.writeFileSync(marker, 'rpm\n');
    assert.match((await linux({ APPIMAGE:'' })).reason, /installed Linux AppImage and DEB builds/);
    assert.equal((await linux(appImage)).supported, true);
    fs.unlinkSync(marker);
    assert.match((await linux({})).reason, /installed Linux AppImage and DEB builds/);
  } finally {
    Object.defineProperty(process, 'resourcesPath', { value:resources, configurable:true });
  }
}
assert.deepEqual(await detectUpdateSupport({ app: supportApp, platform: 'darwin', env: {} }), { supported: true, reason: '' });
assert.deepEqual(progressPayload({ percent: 44.44, transferred: -2, total: 100.8, bytesPerSecond: 20.2 }), {
  percent: 44.4,
  transferred: 0,
  total: 101,
  bytesPerSecond: 20
});
assert.deepEqual(parseStableVersion('1.2.3'), [1, 2, 3]);
for (const value of ['1.2', 'v1.2.3', '1.2.3-beta.1', '']) assert.equal(parseStableVersion(value), null, value);
assert.equal(isStableVersion('10.20.30'), true);
assert.equal(isStableVersion('10.20.30-rc.1'), false);
assert.equal(compareVersions('1.2.3', '1.2.2'), 1);
assert.equal(compareVersions('1.2.3', '1.2.3'), 0);
assert.equal(compareVersions('1.2.3', '2.0.0'), -1);
assert.equal(Number.isNaN(compareVersions('bad', '1.0.0')), true);
assert.ok(Number.isSafeInteger(AUTO_CHECK_DELAY_MS) && AUTO_CHECK_DELAY_MS >= 0, 'automatic update delay must remain bounded');
assert.ok(Number.isSafeInteger(AUTO_CHECK_INTERVAL_MS) && AUTO_CHECK_INTERVAL_MS > AUTO_CHECK_DELAY_MS, 'automatic update interval must remain longer than the initial delay');
assert.ok(RELEASE_DISCOVERY_INTERVAL_MS >= RELEASE_DISCOVERY_MIN_INTERVAL_MS, 'release discovery interval must respect its focus-event throttle');
assert.ok(RELEASE_DISCOVERY_INTERVAL_MS <= 15 * 60 * 1000, 'new releases must be discovered within the intended short background interval');
assert.ok(RELEASE_DISCOVERY_MIN_INTERVAL_MS >= 60 * 1000, 'focus-driven discovery must not create request bursts');
assert.equal(releaseVersionFromLocation('https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/0.27.5/latest.yml'), '0.27.5');
assert.equal(releaseVersionFromLocation('https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/v0.27.5/latest.yml'), '0.27.5');
assert.equal(releaseVersionFromLocation('https://example.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/0.27.5/latest.yml'), '');
assert.equal(releaseVersionFromLocation('https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/0.27.5/other.yml'), '');
let discoveryRequest = null;
assert.equal(await fetchLatestReleaseVersion(async (url, options) => {
  discoveryRequest = { url, options };
  return { status: 302, headers: { get: name => name.toLowerCase() === 'location' ? 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/0.27.5/latest.yml' : null } };
}), '0.27.5');
assert.equal(discoveryRequest.url, RELEASE_DISCOVERY_URL);
assert.equal(discoveryRequest.options.method, 'HEAD');
assert.equal(discoveryRequest.options.redirect, 'manual');
assert.equal(normalizeStatus({ supported: true, state: 'downloaded', integrityVerified: false }).canInstall, false);
assert.equal(normalizeStatus({ supported: true, state: 'downloaded', integrityVerified: true }).canInstall, true);
assert.equal(normalizeStatus({ supported: true, installMode: 'open_dmg' }).installMode, 'open_dmg');
assert.equal(normalizeStatus({ supported: true, installMode: 'unexpected' }).installMode, 'restart');

const valid = await createHarness();
assert.equal(valid.updater.start().state, 'idle');
assert.equal(valid.fake.autoDownload, false);
assert.equal(valid.fake.autoInstallOnAppQuit, false);
assert.equal(valid.fake.disableDifferentialDownload, false);
assert.equal(valid.fake.allowPrerelease, false);
await waitFor(
  () => valid.timers.some(timer => timer.delay === AUTO_CHECK_DELAY_MS),
  'starting without a prior full check must schedule the fallback update check'
);
await waitFor(
  () => valid.timers.some(timer => timer.delay === RELEASE_DISCOVERY_INTERVAL_MS),
  'an immediately due full check must avoid duplicating it with a simultaneous lightweight discovery request'
);

// Exercise the actual Darwin-only import without injecting a manual updater.
const macController = await createHarness({ platform: 'darwin', fetchImpl: async url => {
  assert.match(url, /\/latest-mac\.yml$/);
  return new Response('version: 0.21.0\nfiles:\n  - url: Rel.AI-MCP-0.21.0-mac-x64.dmg\n  - url: Rel.AI-MCP-0.21.0-mac-arm64.dmg\n');
} });
macController.updater.start();
assert.equal((await macController.updater.checkForUpdates()).ok, true);
assert.equal(macController.updater.getStatus().availableVersion, '0.21.0');
assert.equal(macController.fake.checkCalls, 0);
macController.updater.stop();

const macCalls = { checks: 0, downloads: 0, opens: 0 };
const macManualUpdater = {
  async checkForUpdates() {
    macCalls.checks += 1;
    return {
      version: '0.21.0',
      releaseDate: '2026-07-26T00:00:00.000Z',
      releaseNotes: 'macOS updater release notes'
    };
  },
  async downloadUpdate({ version, onProgress }) {
    macCalls.downloads += 1;
    assert.equal(version, '0.21.0');
    onProgress({ percent: 50, transferred: 500, total: 1000, bytesPerSecond: 100 });
    onProgress({ percent: 100, transferred: 1000, total: 1000, bytesPerSecond: 0 });
    return {
      version: '0.21.0',
      releaseDate: '2026-07-26T00:00:00.000Z',
      releaseNotes: 'macOS updater release notes'
    };
  },
  async openDownloaded(version) {
    macCalls.opens += 1;
    assert.equal(version, '0.21.0');
    return { ok: true };
  }
};
const mac = await createHarness({ platform: 'darwin', manualMacUpdater: macManualUpdater });
assert.equal(mac.updater.start().state, 'idle');
assert.equal(mac.updater.getStatus().installMode, 'open_dmg');
assert.equal((await mac.updater.checkForUpdates()).ok, true);
assert.equal(mac.updater.getStatus().state, 'available');
assert.equal(mac.updater.getStatus().availableVersion, '0.21.0');
assert.equal((await mac.updater.downloadUpdate()).ok, true);
assert.equal(mac.updater.getStatus().state, 'downloaded');
assert.equal(mac.updater.getStatus().integrityVerified, true);
assert.equal(mac.updater.getStatus().progress.percent, 100);
const macOpen = await mac.updater.installUpdate();
assert.equal(macOpen.ok, true);
assert.equal(macOpen.opened, true);
assert.deepEqual(macCalls, { checks: 1, downloads: 1, opens: 1 });
assert.equal(mac.fake.checkCalls, 0, 'macOS must not call electron-updater without latest-mac.yml metadata');
assert.equal(mac.fake.downloadCalls, 0, 'macOS downloads the architecture-specific DMG through the manual updater');

// Renderer/tray and deferred actions share one installer handoff. No OS shell is
// invoked: explicitly pause the fake DMG open, then either commit or stop it.
for (const interrupted of [false, true]) {
  const gate = Promise.withResolvers();
  let opens = 0;
  let shutdowns = 0;
  const harness = await createHarness({ platform: 'darwin', manualMacUpdater: {
    checkForUpdates: async () => ({ version: '0.21.0' }),
    downloadUpdate: async () => ({ version: '0.21.0' }),
    openDownloaded: () => { opens++; return gate.promise; }
  }, onMacInstallerOpened: async () => { shutdowns++; harness.updater.stop(); } });
  harness.updater.start();
  await harness.updater.checkForUpdates();
  await harness.updater.downloadUpdate();
  // Stopped observers must not admit new work, even with a verified download.
  harness.updater.stop();
  const stopped = harness.updater.installUpdate();
  assert.equal(opens, 0);
  assert.equal((await stopped).skipped, true);
  harness.updater.start({ preserveState: true });
  const first = harness.updater.installUpdate();
  assert.equal(opens, 1);
  assert.equal(harness.updater.getStatus().state, 'installing');
  const second = await harness.updater.installUpdate();
  assert.equal(second.errorCode, 'update_busy');
  assert.equal((await harness.updater.checkForUpdates()).errorCode, 'update_busy');
  if (interrupted) {
    harness.updater.stop();
    harness.updater.start({ preserveState: true });
  }
  gate.resolve();
  const result = await first;
  assert.equal(opens, 1);
  assert.equal(shutdowns, interrupted ? 0 : 1, 'a stale open must not shut down a newer lifecycle');
  if (interrupted) {
    assert.equal(result.skipped, true);
    assert.equal(harness.updater.getStatus().canInstall, true);
    harness.updater.stop();
  } else assert.equal(result.opened, true, 'the legitimate shutdown callback may stop the updater');
}

const recentLaunch = await createHarness({ lastCheckAt: Date.parse('2026-07-24T23:59:00.000Z') });
recentLaunch.updater.start();
await waitFor(
  () => recentLaunch.timers.some(timer => timer.delay === AUTO_CHECK_INTERVAL_MS - 60 * 1000),
  'a recent full update check must defer the next full verification until the 24-hour fallback is due'
);
await waitFor(
  () => recentLaunch.timers.some(timer => timer.delay === AUTO_CHECK_DELAY_MS),
  'a recent full update check must still schedule lightweight release discovery shortly after launch'
);

let sameVersionFetches = 0;
const sameVersionDiscovery = await createHarness({
  currentVersion: '0.27.4',
  fetchImpl: async () => {
    sameVersionFetches += 1;
    return { status: 302, headers: { get: name => name.toLowerCase() === 'location' ? 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/0.27.4/latest.yml' : null } };
  }
});
sameVersionDiscovery.updater.start();
const sameVersionResult = await sameVersionDiscovery.updater.discoverUpdate({ force: true });
assert.equal(sameVersionResult.ok, true);
assert.equal(sameVersionResult.newer, false);
assert.equal(sameVersionDiscovery.fake.checkCalls, 0, 'unchanged release discovery must not run the full updater');
const throttledDiscovery = await sameVersionDiscovery.updater.discoverUpdate();
assert.equal(throttledDiscovery.skipped, true, 'rapid focus events must reuse the discovery throttle');
assert.equal(sameVersionFetches, 1);

const newerVersionDiscovery = await createHarness({
  currentVersion: '0.27.4',
  fetchImpl: async () => ({ status: 302, headers: { get: name => name.toLowerCase() === 'location' ? 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/0.27.5/latest.yml' : null } })
});
newerVersionDiscovery.updater.start();
assert.equal((await newerVersionDiscovery.updater.discoverUpdate({ force: true })).ok, true);
assert.equal(newerVersionDiscovery.fake.checkCalls, 1, 'a newer published release must trigger the full updater verification exactly once');
assert.ok(newerVersionDiscovery.logs.some(entry => /Newly published release 0\.27\.5 detected/.test(entry.message)));

let resolveStoppedDiscovery;
const stoppedDiscovery = await createHarness({
  currentVersion: '0.27.4',
  fetchImpl: () => new Promise(resolve => { resolveStoppedDiscovery = resolve; })
});
stoppedDiscovery.updater.start();
const stoppedDiscoveryPromise = stoppedDiscovery.updater.discoverUpdate({ force: true });
await waitFor(() => typeof resolveStoppedDiscovery === 'function', 'release discovery must enter the fetch before shutdown');
stoppedDiscovery.updater.stop();
resolveStoppedDiscovery({
  status: 302,
  headers: { get: name => name.toLowerCase() === 'location' ? 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/0.27.5/latest.yml' : null }
});
const stoppedDiscoveryResult = await stoppedDiscoveryPromise;
assert.equal(stoppedDiscoveryResult.skipped, true, 'an in-flight release discovery must become inert after updater shutdown');
assert.equal(stoppedDiscovery.fake.checkCalls, 0, 'shutdown discovery must not restart the full updater check');
assert.equal(stoppedDiscovery.updater.getStatus().state, 'idle', 'shutdown discovery must not move updater state back to checking');

const failedDiscovery = await createHarness({
  currentVersion: '0.27.4',
  fetchImpl: async () => ({ status: 503, headers: { get: () => null } })
});
failedDiscovery.updater.start();
assert.equal((await failedDiscovery.updater.discoverUpdate({ force: true })).ok, false);
assert.equal(failedDiscovery.updater.getStatus().state, 'idle', 'lightweight discovery failure must not turn a healthy updater into an error state');
assert.ok(failedDiscovery.logs.some(entry => entry.options.code === 'update_discovery_failed'));

const checkPromise = valid.updater.checkForUpdates();
assert.equal(valid.updater.getStatus().state, 'checking');
assert.equal(valid.updater.getStatus().integrityVerified, false);
await checkPromise;
assert.equal(valid.fake.checkCalls, 1);
await waitFor(
  () => valid.timers.some(timer => timer.delay === AUTO_CHECK_INTERVAL_MS),
  'a completed update check must eventually schedule the next automatic check'
);

const transientNetworkError = () => Object.assign(new Error('net::ERR_HTTP2_SERVER_REFUSED_STREAM'), { code: 'ERR_HTTP2_SERVER_REFUSED_STREAM' });
const transientCheck = await createHarness({ checkFailures: [transientNetworkError()] });
transientCheck.updater.start();
const transientCheckResult = await transientCheck.updater.checkForUpdates();
assert.equal(transientCheckResult.ok, true, 'transient HTTP/2 stream refusals should recover inside one update action');
assert.ok(transientCheck.fake.checkCalls > 1, 'transient updater failures should retry at least once');
assert.equal(transientCheck.logs.some(entry => entry.options.code === 'update_failed'), false, 'retrying a transient updater failure must not emit update_failed');
assert.ok(transientCheck.logs.some(entry => entry.options.code === 'update_retry'), 'transient updater retries should remain diagnosable');

const exhaustedFailures = Array.from({ length: 20 }, () => transientNetworkError());
const exhaustedCheck = await createHarness({ checkFailures: exhaustedFailures });
exhaustedCheck.updater.start();
const exhaustedCheckResult = await exhaustedCheck.updater.checkForUpdates();
assert.equal(exhaustedCheckResult.ok, false);
assert.ok(exhaustedCheck.fake.checkCalls > 1, 'transient updater failures should retry before giving up');
assert.ok(exhaustedCheck.fake.checkCalls < exhaustedFailures.length, 'transient updater retries must remain bounded');
assert.equal(exhaustedCheck.logs.filter(entry => entry.options.code === 'update_failed').length, 1, 'exhausted retries should emit one terminal update failure');
assert.equal(exhaustedCheck.updater.getStatus().state, 'error');
assert.match(exhaustedCheck.updater.getStatus().error, /could not reach the update service/i, 'network internals must be converted to recovery guidance');

const nonTransientCheck = await createHarness({ checkFailures: [Object.assign(new Error('certificate rejected'), { code: 'ERR_CERT_AUTHORITY_INVALID' })] });
nonTransientCheck.updater.start();
const nonTransientResult = await nonTransientCheck.updater.checkForUpdates();
assert.equal(nonTransientResult.ok, false);
assert.equal(nonTransientCheck.fake.checkCalls, 1, 'non-transient updater failures must fail without retrying');
assert.equal(nonTransientCheck.logs.filter(entry => entry.options.code === 'update_failed').length, 1, 'an emitted and rejected updater error must have one owner');
assert.ok(nonTransientCheck.logs.some(entry => entry.message === 'certificate rejected'), 'technical updater detail must remain in diagnostics');
assert.doesNotMatch(nonTransientResult.error, /certificate rejected/i, 'ordinary UI must not expose raw updater internals');
assert.match(nonTransientResult.error, /Troubleshooting/i);

valid.fake.emit('update-available', {
  version: '0.21.0',
  releaseDate: '2026-07-26T00:00:00.000Z',
  releaseNotes: '### Improvements\n- Faster updater\n- Clearer release notes',
  relai: { schemaVersion: 3, manifestHash: 'hash-current', deviceProtocolVersion: 1, minimumCompatibleDeviceProtocol: 1 }
});
assert.equal(valid.updater.getStatus().state, 'available');
assert.equal(valid.updater.getStatus().availableVersion, '0.21.0');
assert.equal(valid.updater.getStatus().canDownload, true);
assert.deepEqual(valid.updater.getStatus().updateSynchronization, { status: 'current', toolRefreshRequired: false, deviceUpdateRequired: false });
assert.equal(valid.updater.getStatus().availableCompatibility.schemaVersion, 3);
assert.deepEqual(valid.updater.getStatus().releaseNotes, [{
  version: '0.21.0',
  note: '### Improvements\n- Faster updater\n- Clearer release notes'
}]);

const automaticDownload = await createHarness({ autoDownloadUpdates: true });
automaticDownload.updater.start();
automaticDownload.fake.emit('update-available', { version: '0.21.0' });
await waitFor(() => automaticDownload.fake.downloadCalls === 1, 'opted-in update downloads must start automatically after an update becomes available');
assert.equal(automaticDownload.updater.getStatus().state, 'downloading');
assert.equal(automaticDownload.fake.autoDownload, false, 'Rel.AI must keep electron-updater autoDownload disabled so its own verified policy remains authoritative');

const beta = await createHarness({ updateChannel: 'beta' });
beta.updater.start();
beta.fake.emit('update-available', { version: '0.21.0-beta.1' });
assert.equal(beta.updater.getStatus().state, 'available', 'beta channel must accept prerelease updater metadata');
assert.equal(beta.fake.allowPrerelease, true, 'electron-updater prerelease discovery must follow the selected beta channel');

const downloadPromise = valid.updater.downloadUpdate();
assert.equal(valid.updater.getStatus().state, 'downloading');
await downloadPromise;
assert.equal(valid.fake.downloadCalls, 1);
valid.fake.emit('download-progress', { percent: 52.5, transferred: 525, total: 1000, bytesPerSecond: 100 });
assert.equal(valid.updater.getStatus().progress.percent, 52.5);
valid.fake.emit('update-downloaded', { version: '0.21.0' });
assert.equal(valid.updater.getStatus().state, 'downloaded');

const transientDownload = await createHarness({ downloadFailures: [transientNetworkError()] });
transientDownload.updater.start();
transientDownload.fake.emit('update-available', { version: '0.21.0' });
const transientDownloadResult = await transientDownload.updater.downloadUpdate();
assert.equal(transientDownloadResult.ok, true, 'transient download transport failures should retry without user intervention');
assert.equal(transientDownload.fake.downloadCalls, 2);
assert.equal(transientDownload.logs.some(entry => entry.options.code === 'update_failed'), false);
assert.equal(valid.updater.getStatus().integrityVerified, true);
assert.equal(valid.updater.getStatus().canInstall, true);

valid.activity.activeCalls = 2;
valid.activity.activeTaskCount = 2;
valid.activity.state = 'working';
const blocked = await valid.updater.installUpdate();
assert.equal(blocked.ok, false);
assert.equal(blocked.errorCode, 'update_install_blocked');
assert.match(blocked.error, /2 active Rel\.AI tasks/);
assert.equal(valid.updater.getStatus().state, 'downloaded');

valid.activity.activeCalls = 0;
valid.activity.activeTaskCount = 1;
valid.activity.state = 'waiting';
valid.activity.tasks = [{ taskId: 'waiting-task', status: 'waiting', activeCalls: 0 }];
const waitingBlocked = await valid.updater.installUpdate();
assert.equal(waitingBlocked.ok, false, 'an open task must block install even between connector calls');
assert.match(waitingBlocked.error, /active Rel\.AI task/);
assert.equal(valid.updater.getStatus().state, 'downloaded');

const deferred = await valid.updater.installUpdate({ deferIfBusy: true });
assert.equal(deferred.ok, true);
assert.equal(deferred.deferred, true);
assert.equal(valid.updater.getStatus().installDeferred, true);

valid.activity.activeTaskCount = 0;
valid.activity.state = 'idle';
valid.activity.tasks = [];
const install = await valid.updater.resumeDeferredInstall();
assert.equal(install.ok, true);
assert.equal(valid.updater.getStatus().installDeferred, false);
assert.equal(valid.updater.getStatus().state, 'installing');
assert.equal(valid.beforeInstall(), 1);
assert.equal(valid.installCommit(), 1);
assert.equal(valid.installerLaunch(), 1);
assert.equal(valid.installRecovery(), 0);
assert.deepEqual(valid.fake.installCalls, [{ silent: true, forceRunAfter: true }]);
assert.ok(valid.logs.some(entry => entry.options.source === 'updater'));
assert.ok(valid.statuses.some(status => status.state === 'downloaded' && status.integrityVerified === true));

const preparationFailure = await createHarness({ beforeInstallError: new Error('service cleanup failed') });
preparationFailure.updater.start();
preparationFailure.fake.emit('update-available', { version: '0.21.0' });
await preparationFailure.updater.downloadUpdate();
preparationFailure.fake.emit('update-downloaded', { version: '0.21.0' });
const failedInstall = await preparationFailure.updater.installUpdate();
assert.equal(failedInstall.ok, false);
assert.equal(preparationFailure.updater.getStatus().state, 'downloaded', 'failed preparation must keep the verified update retryable');
assert.equal(preparationFailure.updater.getStatus().integrityVerified, true);
assert.match(preparationFailure.updater.getStatus().error, /current version was not replaced/i);
assert.equal(preparationFailure.installCommit(), 0);
assert.equal(preparationFailure.installerLaunch(), 0);
assert.equal(preparationFailure.installRecovery(), 1);
assert.deepEqual(preparationFailure.fake.installCalls, [], 'NSIS must not launch after failed in-app preparation');


async function readyToInstall(harness) {
  harness.updater.start();
  harness.fake.emit('update-available', { version: '0.21.0' });
  await harness.updater.downloadUpdate();
  harness.fake.emit('update-downloaded', { version: '0.21.0' });
}

for (const failureMode of ['emitted', 'rejected', 'thrown']) {
  let harness;
  harness = await createHarness({ commitCallback: () => harness.updater.stop() });
  await readyToInstall(harness);
  const installFailure = new Error('fixture installer launch failed');
  harness.fake.quitAndInstall = () => {
    harness.fake.installCalls.push(failureMode);
    if (failureMode === 'emitted') { harness.fake.emit('error', installFailure); return; }
    if (failureMode === 'rejected') return Promise.reject(installFailure);
    throw installFailure;
  };
  const result = await harness.updater.installUpdate();
  assert.equal(result.ok, false, failureMode);
  assert.equal(result.retryable, false, 'a launch attempt cannot safely be repeated when installer state is uncertain');
  assert.equal(harness.installRecovery(), 1, 'installer errors after shutdown must reach recovery exactly once');
  assert.equal(harness.updater.getStatus().installLaunchUncertain, true);
  assert.equal(harness.updater.getStatus().canInstall, false);
  harness.fake.emit('error', installFailure);
  await Promise.resolve();
  assert.equal(harness.installRecovery(), 1, 'duplicate error delivery must not repeat recovery');
  assert.equal((await harness.updater.installUpdate()).ok, false);
  harness.updater.start({ preserveState: true });
  assert.equal((await harness.updater.checkForUpdates()).ok, false, 'restarting observers must not clear the uncertain install lock');
  assert.equal((await harness.updater.downloadUpdate()).ok, false);
  assert.equal(harness.fake.installCalls.length, 1, 'an uncertain installer must never be launched twice');
}

let lateInstall;
lateInstall = await createHarness({ commitCallback: () => lateInstall.updater.stop() });
await readyToInstall(lateInstall);
const acceptedInstall = await lateInstall.updater.installUpdate();
assert.equal(acceptedInstall.installing, true);
assert.equal((await lateInstall.updater.installUpdate()).ok, false, 'in-flight installer requests must be single flight');
lateInstall.fake.emit('error', new Error('fixture asynchronous NSIS failure'));
assert.equal(lateInstall.updater.getStatus().installLaunchUncertain, true, 'an asynchronous error must revoke quit permission synchronously');
await new Promise(resolve => setImmediate(resolve));
assert.equal(lateInstall.installRecovery(), 1);
assert.equal(lateInstall.updater.getStatus().state, 'error');
assert.equal(lateInstall.updater.getStatus().canCheck, false);
assert.equal(lateInstall.fake.installCalls.length, 1);

let recoverableCommit;
let failCommit = true;
recoverableCommit = await createHarness({ commitCallback: () => {
  recoverableCommit.updater.stop();
  if (failCommit) throw new Error('fixture late shutdown failure');
} });
await readyToInstall(recoverableCommit);
assert.equal((await recoverableCommit.updater.installUpdate()).ok, false);
assert.equal(recoverableCommit.updater.getStatus().canInstall, true, 'failure before installer invocation must keep the verified update retryable');
recoverableCommit.updater.start({ preserveState: true });
assert.equal(recoverableCommit.updater.getStatus().state, 'downloaded', 'restoring observers must retain the downloaded artifact');
assert.equal(recoverableCommit.fake.listenerCount('error'), 1, 'restoring observers must not retain a failed preparation observer');
failCommit = false;
assert.equal((await recoverableCommit.updater.installUpdate()).ok, true);
assert.equal(recoverableCommit.fake.installCalls.length, 1);

const desktopSource = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
const commitSource = desktopSource.slice(desktopSource.indexOf('  async function commitApplicationUpdate()'), desktopSource.indexOf('  async function recoverApplicationUpdate('));
const { runInNewContext } = await import('node:vm');
for (const shutdown of [{ ok: false, clean: false, errors: [{ step: 'marker', message: 'fixture failure' }] }, undefined, { ok: true, clean: true }]) {
  const context = {
    process: { platform: 'win32' }, app: {}, updateInstallPrepared: true,
    markUpdateInstallPhase: async () => {}, isQuitting: false, allowUpdaterQuit: false,
    shutdownCoordinator: { prepare: async () => shutdown }
  };
  runInNewContext(commitSource + '\n globalThis.commit = commitApplicationUpdate;', context);
  const composed = await createHarness({ commitCallback: context.commit });
  composed.updater.start();
  composed.fake.emit('update-available', { version: '0.21.0' });
  await composed.updater.downloadUpdate();
  composed.fake.emit('update-downloaded', { version: '0.21.0' });
  const result = await composed.updater.installUpdate();
  const clean = shutdown?.clean === true;
  assert.equal(context.allowUpdaterQuit, clean, 'desktop commit requires an explicit clean shutdown result');
  assert.equal(result.ok, clean);
  assert.equal(composed.installerLaunch(), clean ? 1 : 0);
  assert.equal(composed.fake.installCalls.length, clean ? 1 : 0);
  assert.equal(composed.installRecovery(), clean ? 0 : 1);
  if (!clean) {
    assert.equal(composed.updater.getStatus().state, 'downloaded');
    assert.match(composed.updater.getStatus().error, /current version was not replaced/i);
    assert.ok(composed.logs.some(entry => /clean final shutdown/.test(entry.message)), 'shutdown failure details must remain in update diagnostics');
  }
}

const recoverySource = desktopSource.slice(
  desktopSource.indexOf('  async function recoverApplicationUpdate('),
  desktopSource.indexOf('  function updateRuntimeAccess()')
);
for (const launchUncertain of [false, true]) {
  const restored = [];
  let listening = false;
  let releaseMarker;
  const markerPending = new Promise(resolve => { releaseMarker = resolve; });
  const recoveryContext = {
    process: { platform: 'win32' }, app: {},
    allowUpdaterQuit: true, isQuitting: true, updateInstallPrepared: true,
    shutdownCoordinator: { reset() { restored.push('coordinator'); } },
    markUpdateInstallPhase: () => markerPending,
    desktopTray: { setup() { restored.push('tray'); } },
    appUpdater: { start(options) { assert.equal(options.preserveState, true); restored.push('updater'); } },
    updateSupportPolicy: { start() { restored.push('support-policy'); } },
    desktopPower: { start() { restored.push('power'); } },
    pulseWindowManager: { start() { restored.push('pulse'); }, update() { restored.push('pulse-status'); } },
    writeControllerRuntimeMarker: async () => { restored.push('runtime-marker'); },
    desktopLifecycle: { resumeAfterShutdown: async () => { restored.push('lifecycle'); } },
    serviceRuntime: { isListening: () => listening },
    startServer: async () => { listening = true; restored.push('service'); },
    showDashboardWindow: async () => { restored.push('dashboard'); },
    showStartupProblem() { restored.push('splash'); },
    scheduleStartupRetry() { restored.push('retry'); },
    setStatus() { restored.push('status'); },
    currentStatus: {}, ERROR_CODES: { UPDATE_FAILED: 'update_failed' }
  };
  const recover = runInNewContext(recoverySource + '\nrecoverApplicationUpdate', recoveryContext);
  const pending = recover(undefined, { launchUncertain });
  assert.equal(recoveryContext.allowUpdaterQuit, false, 'recovery must revoke updater quit before asynchronous marker writes');
  assert.equal(recoveryContext.isQuitting, false);
  assert.equal(recoveryContext.updateInstallPrepared, false);
  releaseMarker();
  await pending;
  assert.deepEqual(restored, launchUncertain
    ? ['coordinator', 'tray', 'status', 'splash']
    : ['coordinator', 'tray', 'updater', 'support-policy', 'power', 'pulse', 'pulse-status', 'runtime-marker', 'lifecycle', 'service', 'dashboard'],
  'recovery must restore every stopped component, but must not restart work alongside an uncertain installer');
}

const eventSource = desktopSource.slice(
  desktopSource.indexOf('  function bindApplicationEvents() {'),
  desktopSource.indexOf('  function configuredProcessEnvironmentAllow() {')
);
const appEvents = new Map();
let preventedQuits = 0;
let ordinaryQuits = 0;
let uncertainLaunch = true;
const eventContext = {
  eventsBound: false, process: { platform: 'win32' }, isQuitting: false, allowUpdaterQuit: true,
  app: { on: (name, listener) => appEvents.set(name, listener) },
  appUpdater: { getStatus: () => ({ installLaunchUncertain: uncertainLaunch }) },
  shutdownCoordinator: { isPrepared: () => true },
  quitApplication: async () => { ordinaryQuits += 1; }
};
runInNewContext(eventSource + '\nbindApplicationEvents()', eventContext);
appEvents.get('before-quit')({ preventDefault() { preventedQuits += 1; } });
assert.equal(preventedQuits, 1, 'an asynchronous installer error must veto the dependency queued quit even after clean shutdown');
assert.equal(ordinaryQuits, 0, 'the quit veto must not fall through to ordinary app exit');
uncertainLaunch = false;
appEvents.get('before-quit')({ preventDefault() { preventedQuits += 1; } });
assert.equal(preventedQuits, 1, 'successful installer shutdown must still be allowed');

const guardedServiceSource = desktopSource.slice(
  desktopSource.indexOf('  function assertInstallerSettled() {'),
  desktopSource.indexOf('  function stopServer(')
);
let starts = 0;
let restarts = 0;
uncertainLaunch = true;
const serviceContext = {
  pendingLogout: null,
  installedActivationDrainPending: false,
  currentStatus: {},
  appUpdater: { getStatus: () => ({ installLaunchUncertain: uncertainLaunch }) },
  syncServiceContext() {},
  serviceRuntime: { startServer() { starts += 1; }, restartConnection() { restarts += 1; } },
  tunnelRecoverySupervisor: null
};
const guardedService = runInNewContext(guardedServiceSource + '\n({ startServer, restartConnection })', serviceContext);
assert.throws(() => guardedService.startServer(), /installer outcome is uncertain/i);
assert.throws(() => guardedService.restartConnection(), /installer outcome is uncertain/i);
assert.equal(starts, 0);
assert.equal(restarts, 0);
uncertainLaunch = false;
guardedService.startServer();
guardedService.restartConnection();
assert.equal(starts, 1);
assert.equal(restarts, 1);

for (const candidate of ['bad-version', 'v0.21.0', '0.21.0-beta.1', '0.20.7', '0.19.9']) {
  const harness = await createHarness();
  harness.updater.start();
  harness.fake.emit('update-available', { version: candidate });
  assert.equal(harness.updater.getStatus().state, 'error', candidate);
  assert.equal(harness.updater.getStatus().canDownload, false, candidate);
  assert.equal(harness.updater.getStatus().integrityVerified, false, candidate);
}

const schemaChange = await createHarness();
schemaChange.updater.start();
schemaChange.fake.emit('update-available', {
  version: '0.21.0',
  relai: { schemaVersion: 4, manifestHash: 'hash-next', deviceProtocolVersion: 1, minimumCompatibleDeviceProtocol: 1 }
});
assert.deepEqual(schemaChange.updater.getStatus().updateSynchronization, { status: 'tool_refresh_required', toolRefreshRequired: true, deviceUpdateRequired: false });

const deviceChange = await createHarness();
deviceChange.updater.start();
deviceChange.fake.emit('update-available', {
  version: '0.21.0',
  relai: { schemaVersion: 3, manifestHash: 'hash-current', deviceProtocolVersion: 2, minimumCompatibleDeviceProtocol: 2 }
});
assert.deepEqual(deviceChange.updater.getStatus().updateSynchronization, { status: 'device_update_required', toolRefreshRequired: false, deviceUpdateRequired: true });

const metadataUnknown = await createHarness();
metadataUnknown.updater.start();
metadataUnknown.fake.emit('update-available', { version: '0.21.0' });
assert.equal(metadataUnknown.updater.getStatus().updateSynchronization, null, 'missing compatibility metadata must not invent a refresh warning');
assert.equal(metadataUnknown.updater.getStatus().availableCompatibility, null);

const multiReleaseNotes = normalizeStatus({
  supported: true,
  state: 'available',
  availableVersion: '0.21.0',
  releaseNotes: [
    { version: '0.21.0', note: 'Latest notes' },
    { version: '0.20.9', note: 'Previous notes' }
  ]
});
assert.deepEqual(multiReleaseNotes.releaseNotes, [
  { version: '0.21.0', note: 'Latest notes' },
  { version: '0.20.9', note: 'Previous notes' }
]);

const invalidInstalled = await createHarness({ currentVersion: 'development' });
invalidInstalled.updater.start();
invalidInstalled.fake.emit('update-available', { version: '1.0.0' });
assert.equal(invalidInstalled.updater.getStatus().state, 'error');
assert.match(invalidInstalled.updater.getStatus().error, /could not verify this update/i);
assert.ok(invalidInstalled.logs.some(entry => /installed application version is invalid/i.test(entry.message)), 'invalid-version detail must remain in diagnostics');

const mismatch = await createHarness();
mismatch.updater.start();
mismatch.fake.emit('update-available', { version: '0.21.0' });
mismatch.fake.emit('update-downloaded', { version: '0.21.1' });
assert.equal(mismatch.updater.getStatus().state, 'error');
assert.equal(mismatch.updater.getStatus().integrityVerified, false);
assert.equal(mismatch.updater.getStatus().canInstall, false);
assert.match(mismatch.updater.getStatus().error, /could not verify this update/i);
assert.ok(mismatch.logs.some(entry => /does not match expected version/i.test(entry.message)), 'download mismatch detail must remain in diagnostics');
const mismatchInstall = await mismatch.updater.installUpdate();
assert.equal(mismatchInstall.ok, false);
assert.match(mismatchInstall.error, /Download and verify/);

const unsupported = await createHarness({ packaged: false });
assert.equal(unsupported.updater.start().state, 'unsupported');
assert.equal((await unsupported.updater.checkForUpdates()).errorCode, 'update_not_supported');

if (nativeCheckTime) {
  // Queue this final real store hydration and explicit fake-updater check
  // after all earlier event writes, before deleting synthetic profiles.
  const prior = Date.parse('2026-07-24T23:59:00.000Z');
  const tail = await createHarness({ lastCheckAt:prior });
  const state = path.join(roots.at(-1), 'update-state.json');
  tail.updater.start();
  assert.equal((await tail.updater.checkForUpdates()).ok, true);
  assert.equal(tail.fake.checkCalls, 1);
  assert.deepEqual(JSON.parse(fs.readFileSync(state, 'utf8')), { lastCheckAt:Date.parse('2026-07-25T00:00:00.000Z') });
  assert.equal(fs.readFileSync(state + '.bak', 'utf8'), JSON.stringify({ lastCheckAt:prior }) + '\n');
  tail.updater.stop();
  if (resourcesDescriptor) Object.defineProperty(process, 'resourcesPath', resourcesDescriptor);
  else delete process.resourcesPath;
}
for (const root of roots) fs.rmSync(root, { recursive: true, force: true });
console.log('App updater unit tests passed.');

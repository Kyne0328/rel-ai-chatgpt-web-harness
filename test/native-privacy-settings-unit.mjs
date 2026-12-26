import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import vm from 'node:vm';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { SettingsView } from '../src/ui/features/settings/react.js';
import { createHomeRoute, NativeHomeConnectionService, NativeHomeView } from '../src/ui/features/home/react.js';
import { openNativeProjectFolder, readNativeProjectsSummary } from '../src/ui/native-config-health.js';
import {
  canStartNativeLocalService,
  canStopNativeLocalService,
  nativeConnectionServiceView,
  readNativeConnectionServiceStatus,
  startNativeLocalService,
  stopNativeLocalService
} from '../src/ui/native-connection-service.js';
import { NativePrivacyDetails, readNativePrivacyStatus } from '../src/ui/features/settings/privacy-read-only.js';
import { checkNativeRelease } from '../src/ui/features/settings/native-appimage-updates.js';

// Node's HTML renderer has no CSS module loader. Read the actual dashboard
// stylesheet as text for this import only; keep every React dependency real.
const stylesheet = new URL('../src/ui/features/workspaces/styles.css', import.meta.url);
const css = registerHooks({ load(url, context, nextLoad) {
  if (url !== stylesheet.href) return nextLoad(url, context);
  return { format: 'module', source: `export default ${JSON.stringify(readFileSync(stylesheet, 'utf8'))}`, shortCircuit: true };
} });
const { createWorkspacesRoute, ProjectFileAccessStatus } = await import('../src/ui/features/workspaces/react.js').finally(() => css.deregister());

const h = React.createElement;
const summary = {state:'ready', health:{state:'healthy',workspaceCount:1}, names:['Demo'], omittedCount:0, fileAccess:{state:'on'}};
const bridgeSource = readFileSync(new URL('../crates/relai-desktop/src/bridge.js', import.meta.url), 'utf8');
const nativeBuildSource = readFileSync(new URL('../crates/relai-desktop/build.rs', import.meta.url), 'utf8');
const dashboardCapability = JSON.parse(readFileSync(new URL('../crates/relai-desktop/capabilities/dashboard.json', import.meta.url), 'utf8'));
assert.match(nativeBuildSource, /"desktop_connection_service_status"/);
assert.match(nativeBuildSource, /"desktop_check_appimage_updates"/);
const updateCapability = JSON.parse(readFileSync(new URL('../crates/relai-desktop/capabilities/appimage-update-check.json', import.meta.url), 'utf8'));
const desktopConfig = JSON.parse(readFileSync(new URL('../crates/relai-desktop/tauri.conf.json', import.meta.url), 'utf8'));
assert.equal(updateCapability.local, true);
assert.equal(updateCapability.remote, undefined);
assert.deepEqual(updateCapability.windows, ['dashboard']);
assert.deepEqual(updateCapability.platforms, ['linux']);
assert.deepEqual(updateCapability.permissions, ['allow-desktop-check-appimage-updates']);
const nsisCapability = JSON.parse(readFileSync(new URL('../crates/relai-desktop/capabilities/windows-nsis-update-check.json', import.meta.url), 'utf8'));
assert.equal(nsisCapability.local, true);
assert.equal(nsisCapability.remote, undefined);
assert.deepEqual(nsisCapability.windows, ['dashboard']);
assert.deepEqual(nsisCapability.platforms, ['windows']);
assert.deepEqual(nsisCapability.permissions, ['allow-desktop-check-windows-nsis-updates']);
assert.deepEqual(desktopConfig.app.security.capabilities,
  [dashboardCapability.identifier, updateCapability.identifier, nsisCapability.identifier],
  'Enroll both platform-scoped local Settings capabilities without expanding the dashboard ACL.');
assert.ok(!dashboardCapability.permissions.includes('allow-desktop-check-windows-nsis-updates'));
assert.match(nativeBuildSource, /"desktop_check_windows_nsis_updates"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-connection-service-status'));
assert.equal(dashboardCapability.local, true);
assert.deepEqual(dashboardCapability.windows, ['dashboard']);
const calls = [];
function makeBridge(url, subframe = false, appImageUpdates = false, windowsNsisUpdates = false) {
  const window = {__TAURI_INTERNALS__:{invoke(name,...args){
    if (name === 'desktop_check_appimage_updates' || name === 'desktop_check_windows_nsis_updates') {
      assert.deepEqual(args, []);
      calls.push(name);
      return { state: 'channelUnavailable', archive: 'must-not-cross', url: 'https://example.invalid' };
    }
    if (name === 'desktop_connection_service_status') {
      assert.deepEqual(args, []);
      calls.push(name);
      return { state: 'running', port: 3333, token: 'must-not-cross' };
    }
    assert.equal(name, 'desktop_projects_summary');
    assert.deepEqual(args, []);
    calls.push(name);
    return {...summary, path:'/private', computerControl:true};
  }}};
  window.top = subframe ? {} : window;
  vm.runInNewContext(`(${bridgeSource})(${appImageUpdates}, ${windowsNsisUpdates});`, {window, location: new URL(url)});
  return window.relaiNative;
}
const bridge = makeBridge('tauri://localhost/');
assert.deepEqual(await readNativeProjectsSummary(bridge), summary);
assert.equal(typeof bridge.readConfigHealth, 'undefined', 'Projects may not perform a second Doctor invocation.');
assert.equal(typeof bridge.listProjects, 'undefined', 'Retired native list command must not be exposed.');
assert.equal(typeof bridge.readConnectionServiceStatus, 'function');
assert.deepEqual(calls, ['desktop_projects_summary']);
assert.deepEqual(await readNativeConnectionServiceStatus(bridge), { state: 'running' });
assert.deepEqual(calls, ['desktop_projects_summary', 'desktop_connection_service_status']);
assert.equal(makeBridge('https://example.invalid/'), undefined);
assert.equal(makeBridge('tauri://localhost/', true), undefined);
assert.equal(makeBridge('https://example.invalid/', false, true), undefined);
assert.equal(makeBridge('tauri://localhost/', true, true), undefined);
assert.equal(makeBridge('tauri://localhost/workspaces', false, true), undefined);
assert.equal(typeof bridge.checkAppImageUpdates, 'undefined', 'Other packages do not expose the AppImage action.');
const nativeAppImage = makeBridge('tauri://localhost/index.html', false, true);
globalThis.window = { relaiNative: nativeAppImage };
const application = renderToStaticMarkup(h(SettingsView, { subPage: 'application', nativeReadOnly: true }));
delete globalThis.window;
assert.match(application, /Check for updates/);
assert.match(application, /data-relai-native-appimage-update-state="idle"/);
assert.doesNotMatch(application, />Download|>Install|<a[^>]*https:/);
assert.deepEqual(calls, ['desktop_projects_summary', 'desktop_connection_service_status'], 'A render must not check remotely.');
assert.deepEqual(await checkNativeRelease(nativeAppImage, 'appimage'), { state: 'channelUnavailable' });
assert.deepEqual(calls, ['desktop_projects_summary', 'desktop_connection_service_status', 'desktop_check_appimage_updates']);
assert.deepEqual(await checkNativeRelease({ checkAppImageUpdates: async () => ({
  state: 'listedUnverified', version: '1.4.0', url: 'https://example.invalid/file', available: true
}) }, 'appimage'), { state: 'listedUnverified', version: '1.4.0' });
assert.deepEqual(await checkNativeRelease({ checkAppImageUpdates: async () => ({
  state: 'listedUnverified', version: '<script>invalid</script>'
}) }, 'appimage'), { state: 'unavailable' });

const nativeNsis = makeBridge('http://tauri.localhost/index.html', false, false, true);
assert.equal(makeBridge('https://example.invalid/', false, false, true), undefined);
assert.equal(makeBridge('http://tauri.localhost/', true, false, true), undefined);
assert.equal(typeof makeBridge('http://tauri.localhost/').checkWindowsNsisUpdates, 'undefined');
assert.equal(typeof nativeNsis.checkAppImageUpdates, 'undefined');
globalThis.window = { relaiNative: nativeNsis };
const windowsSettings = renderToStaticMarkup(h(SettingsView, { subPage: 'application', nativeReadOnly: true }));
delete globalThis.window;
assert.match(windowsSettings, /Check for updates/);
assert.match(windowsSettings, /data-relai-native-nsis-update-state="idle"/);
assert.doesNotMatch(windowsSettings, />Download|>Install|<a[^>]*https:/);
assert.notEqual(calls.at(-1), 'desktop_check_windows_nsis_updates', 'Rendering Settings may not check remotely.');
assert.deepEqual(await checkNativeRelease(nativeNsis, 'windows-nsis'), { state: 'channelUnavailable' });
assert.equal(calls.at(-1), 'desktop_check_windows_nsis_updates');

await assert.rejects(readNativeProjectsSummary({readProjectsSummary:()=>({...summary,fileAccess:{state:'unknown'}})}));
assert.deepEqual(await openNativeProjectFolder({ openProjectFolder(alias) {
  assert.equal(alias, 'Demo');
  return { state: 'opened', path: '/private' };
} }, 'Demo'), { state: 'opened' });
await assert.rejects(openNativeProjectFolder({ openProjectFolder: () => ({ state: 'opened' }) }, '../private'));
await assert.rejects(openNativeProjectFolder({ openProjectFolder: () => ({ state: 'unknown' }) }, 'Demo'));
const serviceCalls = [];
const serviceBridge = { readConnectionServiceStatus() {
  serviceCalls.push('desktop_connection_service_status');
  return { state: 'running', port: 3333, token: 'must-not-cross' };
} };
assert.deepEqual(await readNativeConnectionServiceStatus(serviceBridge), { state: 'running' });
assert.deepEqual(serviceCalls, ['desktop_connection_service_status']);
assert.deepEqual(await readNativeConnectionServiceStatus({}), { state: 'unsupported' });
await assert.rejects(readNativeConnectionServiceStatus({ readConnectionServiceStatus: () => ({ state: 'ready' }) }));
assert.equal(nativeConnectionServiceView({ state: 'unsupported' }), null);
assert.equal(canStartNativeLocalService({ state: 'running' }), false);
assert.equal(canStartNativeLocalService({ state: 'stopped' }), true);
assert.equal(canStopNativeLocalService({ state: 'stopped' }), false);
assert.equal(canStopNativeLocalService({ state: 'running' }), true);
let startCalls = 0;
let stopCalls = 0;
const controlBridge = {
  startLocalService(...args) {
    startCalls += 1;
    assert.deepEqual(args, []);
    return { state: 'running', port: 3333, token: 'must-not-cross' };
  },
  stopLocalService(...args) {
    stopCalls += 1;
    assert.deepEqual(args, []);
    return { state: 'stopped', path: '/private/must-not-cross' };
  }
};
await assert.rejects(startNativeLocalService(controlBridge, { state: 'running' }));
assert.equal(startCalls, 0, 'running status must refuse start without invoking native startup');
await assert.rejects(stopNativeLocalService(controlBridge, { state: 'stopped' }));
assert.equal(stopCalls, 0, 'stopped status must refuse stop without invoking native shutdown');
assert.deepEqual(await startNativeLocalService(controlBridge, { state: 'stopped' }), { state: 'running' });
assert.deepEqual(await stopNativeLocalService(controlBridge, { state: 'running' }), { state: 'stopped' });
assert.equal(startCalls, 1);
assert.equal(stopCalls, 1);
await assert.rejects(startNativeLocalService({ startLocalService: () => ({ state: 'unavailable', token: 'must-not-cross' }) }, { state: 'stopped' }));
await assert.rejects(stopNativeLocalService({ stopLocalService: () => ({ state: 'running', token: 'must-not-cross' }) }, { state: 'running' }));

const renderOnlyBridge = {
  startLocalService(...args) {
    assert.deepEqual(args, []);
    throw new Error('must-not-run-during-render');
  },
  stopLocalService(...args) {
    assert.deepEqual(args, []);
    throw new Error('must-not-run-during-render');
  }
};
globalThis.window = { relaiNative: renderOnlyBridge };
const runningService = renderToStaticMarkup(h(NativeHomeConnectionService, { status: { state: 'running' } }));
assert.match(runningService, /data-native-home-connection-service="running"/);
assert.match(runningService, /data-native-home-connection-service-action="stop"/);
assert.match(runningService, /Stop local service/);
assert.match(runningService, /does not create or manage a tunnel or account/);
assert.doesNotMatch(runningService, /3333|must-not-cross|private/);
const stoppedService = renderToStaticMarkup(h(NativeHomeConnectionService, { status: { state: 'stopped' } }));
assert.match(stoppedService, /data-native-home-connection-service-action="start"/);
assert.match(stoppedService, /Start local service/);
assert.match(stoppedService, /does not create a tunnel or account/);
assert.doesNotMatch(stoppedService, /3333|must-not-cross|private/);
assert.equal(startCalls, 1, 'rendering a stopped card must not invoke native startup before a click');
assert.equal(stopCalls, 1, 'rendering a running card must not invoke native shutdown before a click');

const ProjectRoute = createWorkspacesRoute(() => ({ config: { projectAccess: { directFilesystem: true } } }));
const HomeRoute = createHomeRoute(() => { throw new Error('native Overview must not read the HTTP dashboard store'); });
globalThis.location = {hash: '#workspaces'};
assert.match(renderToStaticMarkup(h(ProjectRoute)), /Access outside projects: On/);
globalThis.window = {relaiDesktop: {}};
assert.match(renderToStaticMarkup(h(ProjectRoute)), /Access outside projects: Checking/);
assert.match(renderToStaticMarkup(h(ProjectRoute, {nativeReadOnly: true})), /Access outside projects: Checking/);
const nativeHome = renderToStaticMarkup(h(HomeRoute, {nativeReadOnly: true}));
assert.match(nativeHome, /data-native-home/);
assert.match(nativeHome, /data-native-home-health="loading"/);
assert.doesNotMatch(nativeHome, /not connected to the native backend/);
const readyHome = renderToStaticMarkup(h(NativeHomeView, {summary}));
assert.match(readyHome, /Project configuration is healthy/);
assert.match(readyHome, /data-native-home-project-count="1"/);
assert.match(runningService, /Local connection service/);
assert.match(runningService, /does not confirm a Secure MCP Tunnel or ChatGPT connection/);
assert.equal(renderToStaticMarkup(h(NativeHomeConnectionService, { status: { state: 'unsupported' } })), '');
delete globalThis.window;
delete globalThis.location;
for (const [state, text] of [['on','On'],['off','Off'],['missing','No saved configuration'],['unavailable','Unavailable'],['unsupported','Unsupported']]) {
  assert.match(renderToStaticMarkup(h(ProjectFileAccessStatus, {state})), new RegExp('Access outside projects: '+text));
}

const page = renderToStaticMarkup(h(SettingsView, { subPage: 'privacy', nativeReadOnly: true }));
assert.match(page, /data-settings-react="privacy"/);
assert.match(page, /Saved privacy settings/);
assert.match(page, /Reading saved privacy settings…/);
assert.doesNotMatch(page, /role="switch"|<input|Sign out|Clear local data/);

const candidate = { state: 'ready', directFilesystem: true, computerControl: false, diagnosticTelemetry: null };
const result = await readNativePrivacyStatus({ readPrivacyStatus(...args) {
  assert.deepEqual(args, []);
  return { ...candidate, path: '/fixture/private' };
} });
assert.deepEqual(result, candidate);
const renderChoice = status => renderToStaticMarkup(h(NativePrivacyDetails, { status }));
const rendered = renderChoice(result);
assert.match(rendered, /data-relai-privacy-choice="directFilesystem">On</);
assert.match(rendered, /data-relai-privacy-choice="computerControl">Off</);
assert.match(rendered, /data-relai-privacy-choice="diagnosticTelemetry">Not set</);
assert.doesNotMatch(rendered, /role="switch"|<input|fixture\/private/);
for (const state of ['missing', 'unsupported', 'unavailable']) {
  assert.deepEqual(await readNativePrivacyStatus({ readPrivacyStatus: () => ({ state }) }), { state });
  assert.doesNotMatch(renderChoice({ state }), /data-relai-privacy-choice/);
}
await assert.rejects(readNativePrivacyStatus({ readPrivacyStatus: () => ({ ...candidate, directFilesystem: 0 }) }));
await assert.rejects(readNativePrivacyStatus({ readPrivacyStatus: () => ({ state: 'ready' }) }));
await assert.rejects(readNativePrivacyStatus());
console.log('Native settings preserve read-only privacy and expose an explicit AppImage metadata check without download or install.');

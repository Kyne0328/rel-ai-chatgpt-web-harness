import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import vm from 'node:vm';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { createSettingsRoute, SettingsView } from '../src/ui/features/settings/react.js';
import { createHomeRoute, NativeHomeView } from '../src/ui/features/home/react.js';
import { NativeConnectionService } from '../src/ui/components/native-connection-service.js';
import { changeNativeProject, openNativeProjectFolder, readNativeProjectsSummary } from '../src/ui/native-config-health.js';
import {
  canStartNativeLocalService,
  canStopNativeLocalService,
  nativeConnectionServiceView,
  readNativeConnectionServiceStatus,
  startNativeLocalService,
  stopNativeLocalService
} from '../src/ui/native-connection-service.js';
import {
  NativePrivacyDetails, readNativePrivacyStatus, nativeFileAccessChange, changeNativeFileAccess, changeNativeDiagnostics
} from '../src/ui/features/settings/native-privacy.js';
import { readNativeRunningCommands } from '../src/ui/features/processes/native.js';
import { createDevicesRoute } from '../src/ui/features/devices/route.js';
import { readNativeDevicePolicy, NativeDevicePolicyDetails } from '../src/ui/features/devices/native-policy.js';
import { readNativeBrowserStatus } from '../src/ui/features/browser/native-status.js';
import { controlNativeTask, nativeTaskActions, readNativeTaskHistory } from '../src/ui/native-task-history.js';
import { NativeActivityList, readNativeActivity } from '../src/ui/features/activity/native-activity.js';
import { NativeTaskChanges, readNativeTaskChanges } from '../src/ui/features/code/native-changes.js';
import { readNativeToolCatalog, toolMatchesFilters } from '../src/ui/features/tools/index.js';
import { checkNativeRelease } from '../src/ui/features/settings/native-appimage-updates.js';

// Node's HTML renderer has no CSS module loader. Read the actual dashboard
// stylesheets as text for these imports only; keep every React dependency real.
const stylesheets = new Set([
  '../src/ui/features/activity/styles.css',
  '../src/ui/features/workspaces/styles.css', '../src/ui/features/processes/styles.css',
  '../src/ui/features/browser/styles.css', '../src/ui/components/command-console.css'
].map(path => new URL(path, import.meta.url).href));
const css = registerHooks({ load(url, context, nextLoad) {
  if (!stylesheets.has(url)) return nextLoad(url, context);
  return { format: 'module', source: `export default ${JSON.stringify(readFileSync(new URL(url), 'utf8'))}`, shortCircuit: true };
} });
const [{ createActivityRoute }, { createWorkspacesRoute, ProjectFileAccessStatus }, { createSessionsRoute }, { createBrowserRoute }, { createProcessesRoute }] = await Promise.all([
  import('../src/ui/features/activity/react.js'),
  import('../src/ui/features/workspaces/react.js'), import('../src/ui/features/sessions/react.js'), import('../src/ui/features/browser/react.js'),
  import('../src/ui/features/processes/react.js')
]).finally(() => css.deregister());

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
const fileAccessCapability = JSON.parse(readFileSync(new URL('../crates/relai-desktop/capabilities/project-access.json', import.meta.url), 'utf8'));
const diagnosticsCapability = JSON.parse(readFileSync(new URL('../crates/relai-desktop/capabilities/diagnostic-telemetry.json', import.meta.url), 'utf8'));
assert.match(nativeBuildSource, /"desktop_set_diagnostic_telemetry"/);
assert.equal(diagnosticsCapability.local, true);
assert.equal(diagnosticsCapability.remote, undefined);
assert.deepEqual(diagnosticsCapability.windows, ['dashboard']);
assert.deepEqual(diagnosticsCapability.platforms, ['linux', 'macOS', 'windows']);
assert.deepEqual(diagnosticsCapability.permissions, ['allow-desktop-set-diagnostic-telemetry']);
assert.ok(!dashboardCapability.permissions.includes('allow-desktop-set-diagnostic-telemetry'));
assert.deepEqual(desktopConfig.app.security.capabilities,
  [dashboardCapability.identifier, updateCapability.identifier, nsisCapability.identifier, fileAccessCapability.identifier, diagnosticsCapability.identifier],
  'Keep update and project access capabilities separate from the general dashboard.');
assert.match(nativeBuildSource, /"desktop_set_project_access"/);
assert.equal(fileAccessCapability.local, true);
assert.equal(fileAccessCapability.remote, undefined);
assert.deepEqual(fileAccessCapability.windows, ['dashboard']);
assert.deepEqual(fileAccessCapability.platforms, ['linux', 'macOS', 'windows']);
assert.deepEqual(fileAccessCapability.permissions, ['allow-desktop-set-project-access']);
assert.ok(!dashboardCapability.permissions.includes('allow-desktop-set-project-access'));
assert.ok(!dashboardCapability.permissions.includes('allow-desktop-check-windows-nsis-updates'));
assert.match(nativeBuildSource, /"desktop_check_windows_nsis_updates"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-connection-service-status'));
assert.equal(dashboardCapability.local, true);
assert.deepEqual(dashboardCapability.windows, ['dashboard']);
const calls = [];
function makeBridge(url, subframe = false, appImageUpdates = false, windowsNsisUpdates = false, build = null) {
  const window = {__TAURI_INTERNALS__:{invoke(name,...args){
    if (name === 'desktop_check_appimage_updates' || name === 'desktop_check_windows_nsis_updates') {
      assert.deepEqual(args, []);
      calls.push(name);
      return { state: 'channelUnavailable', archive: 'must-not-cross', url: 'https://example.invalid' };
    }
    if (name === 'desktop_set_project_access' || name === 'desktop_set_diagnostic_telemetry') {
      assert.equal(args.length, 1);
      assert.deepEqual({ ...args[0] }, { expected: false, enabled: true });
      calls.push(name);
      return { state: 'saved' };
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
  vm.runInNewContext(`(${bridgeSource})(${appImageUpdates}, ${windowsNsisUpdates}, ${JSON.stringify(build)});`, {window, location: new URL(url)});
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
const runningService = renderToStaticMarkup(h(NativeConnectionService, { status: { state: 'running' } }));
assert.match(runningService, /data-native-home-connection-service="running"/);
assert.match(runningService, /data-native-home-connection-service-action="stop"/);
assert.match(runningService, /Stop local service/);
assert.match(runningService, /does not create or manage a tunnel or account/);
assert.doesNotMatch(runningService, /3333|must-not-cross|private/);
const stoppedService = renderToStaticMarkup(h(NativeConnectionService, { status: { state: 'stopped' } }));
assert.match(stoppedService, /data-native-home-connection-service-action="start"/);
assert.match(stoppedService, /Start local service/);
assert.match(stoppedService, /does not create a tunnel or account/);
assert.doesNotMatch(stoppedService, /3333|must-not-cross|private/);
assert.equal(startCalls, 1, 'rendering a stopped card must not invoke native startup before a click');
assert.equal(stopCalls, 1, 'rendering a running card must not invoke native shutdown before a click');

// Exercise the production bridge and adapter together. A renderer may
// supply a name and a folder intent, never a path or generic transport.
const changes = [];
function projectBridge(url, framed = false) {
  const window = { __TAURI_INTERNALS__: { invoke(name, args) {
    changes.push([name, JSON.parse(JSON.stringify(args))]);
    return { state: 'saved', path: '/must-not-cross', bearer: 'private' };
  } } };
  window.top = framed ? {} : window;
  vm.runInNewContext('(' + bridgeSource + ')(false, false);', { window, location: new URL(url) });
  return window.relaiNative;
}
const editable = projectBridge('tauri://localhost/index.html');
assert.ok(Object.isFrozen(editable));
assert.equal(projectBridge('https://example.invalid/'), undefined);
assert.equal(projectBridge('tauri://localhost/', true), undefined);
assert.equal(projectBridge('tauri://localhost/untrusted'), undefined);
assert.match(nativeBuildSource, /"desktop_projects_change"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-projects-change'));
for (const request of [
  { action: 'create', alias: 'Demo' },
  { action: 'edit', original: 'Demo', alias: 'Renamed', folders: 'keep' },
  { action: 'edit', original: 'Renamed', alias: 'Renamed', folders: 'addSource' },
  { action: 'edit', original: 'Renamed', alias: 'Renamed', folders: 'replacePrimary' },
  { action: 'edit', original: 'Renamed', alias: 'Renamed', folders: 'only' }
]) {
  assert.deepEqual(await changeNativeProject(editable, request), { state: 'saved' });
  assert.deepEqual(changes.at(-1), ['desktop_projects_change', { request }]);
}
for (const request of [
  { action: 'create', alias: '__proto__' },
  { action: 'create', alias: '..' },
  { action: 'create', alias: 'New', path: '/arbitrary' },
  { action: 'delete', alias: 'Demo' },
  { action: 'project_access', alias: 'Demo' },
  { action: 'edit', alias: 'Demo', original: 'Demo', folders: 'keep' },
  { action: 'edit', alias: 'Demo', original: 'Demo', folders: 'remote' }
]) {
  assert.deepEqual(await changeNativeProject(editable, request), { state: 'invalid' });
}
assert.equal(changes.length, 5);
assert.deepEqual(await changeNativeProject({ changeProject: async () => ({ state: 'unknown' }) },
  { action: 'create', alias: 'Demo' }), { state: 'unconfirmed' });
assert.deepEqual(await changeNativeProject(undefined, { action: 'create', alias: 'Demo' }), { state: 'unavailable' });

// Native Devices uses a parameter-free command. A failed read must not
// turn into a fabricated disabled policy or an interactive SSH/serial page.
assert.match(nativeBuildSource, /"desktop_device_policy"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-device-policy'));
const savedPolicy = { serialEnabled: true, allowWrite: false, approvedPortCount: 2,
  sshEnabled: false, allowInput: true, approvedHostCount: 0 };
const deviceInvokes = [];
const devicesWindow = { __TAURI_INTERNALS__: { invoke(...args) {
  deviceInvokes.push(args);
  return savedPolicy;
} } };
devicesWindow.top = devicesWindow;
vm.runInNewContext('(' + bridgeSource + ')(false, false);', { window: devicesWindow, location: new URL('tauri://localhost/') });
assert.deepEqual(await readNativeDevicePolicy(devicesWindow.relaiNative), savedPolicy);
assert.deepEqual(deviceInvokes, [['desktop_device_policy']]);
for (const bad of [
  undefined, {}, { ...savedPolicy, serialEnabled: null }, { ...savedPolicy, allowWrite: 'false' },
  { ...savedPolicy, approvedPortCount: -1 }, { ...savedPolicy, approvedPortCount: 1.5 },
  { ...savedPolicy, approvedHostCount: 33 }, { ...savedPolicy, approvedHostCount: '0' },
  { ...savedPolicy, approvedHosts: ['private.invalid'] }, { ...savedPolicy, token: 'must-not-cross' }
]) {
  await assert.rejects(() => readNativeDevicePolicy({ readDevicePolicy: () => bad }));
}
await assert.rejects(() => readNativeDevicePolicy(undefined));
const devicesInitial = renderToStaticMarkup(h(createDevicesRoute(), { nativeReadOnly: true }));
assert.match(devicesInitial, /Reading saved device permissions/);
assert.doesNotMatch(devicesInitial, /Scan ports|Save permissions|terminal|<form|<input|<textarea|live sessions/);
const devicesDetails = renderToStaticMarkup(h(NativeDevicePolicyDetails, { policy: savedPolicy }));
assert.match(devicesDetails, /Approved port entries/);
assert.match(devicesDetails, /Approved host entries/);
assert.deepEqual([...devicesDetails.matchAll(/<dd\b[^>]*>([^<]*)<\/dd>/g)].map(([, value]) => value),
  ['On', 'Off', '2', 'Off', 'On', '0']);

// Native Browser must not mount the Electron surface or the remote preview.
assert.match(nativeBuildSource, /"desktop_browser_status"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-browser-status'));
const browserInvokes = [];
const browserWindow = { __TAURI_INTERNALS__: { invoke(name, args) {
  browserInvokes.push([name, JSON.parse(JSON.stringify(args))]);
  return { sessionCount: 2, tabCount: 3, handoffCount: 1, token: 'must-not-cross', sessions: ['private'] };
} } };
browserWindow.top = browserWindow;
vm.runInNewContext('(' + bridgeSource + ')(false, false);', { window: browserWindow, location: new URL('tauri://localhost/') });
assert.deepEqual(await readNativeBrowserStatus(browserWindow.relaiNative, 'Demo'),
  { sessionCount: 2, tabCount: 3, handoffCount: 1 });
for (const bad of ['..', '@filesystem', '__proto__', 'https://example.invalid', { alias: 'Demo', action: 'start' }]) {
  await assert.rejects(() => readNativeBrowserStatus(browserWindow.relaiNative, bad));
}
assert.deepEqual(browserInvokes, [['desktop_browser_status', { alias: 'Demo' }]]);
for (const bad of [
  { sessionCount: 0, tabCount: 1, handoffCount: 0 }, { sessionCount: 9, tabCount: 9, handoffCount: 0 },
  { sessionCount: 1, tabCount: 1, handoffCount: 2 }, { sessionCount: '1', tabCount: 2, handoffCount: 0 }
]) {
  await assert.rejects(() => readNativeBrowserStatus({ readBrowserStatus: () => bad }, 'Demo'));
}
await assert.rejects(() => readNativeBrowserStatus(undefined, 'Demo'));
const initialBrowser = renderToStaticMarkup(h(createBrowserRoute(), { nativeReadOnly: true }));
assert.match(initialBrowser, /Loading projects/);
assert.doesNotMatch(initialBrowser, /Take control|remote dashboard|preview requires/);

// The native Activity window has no filter, file, log, cursor or URL IPC.
// Filters narrow returned metadata locally, never an owner-supplied log client.
assert.match(nativeBuildSource, /"desktop_activity_history"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-activity-history'));
const activityInvokes = [];
const activityRow = { project: 'Demo', tool: 'edit', status: 'succeeded',
  at: '2026-12-30T19:01:40.000Z', durationMs: 55 };
const activityWindow = { __TAURI_INTERNALS__: { invoke(...args) {
  activityInvokes.push(args);
  return { entries: [{ ...activityRow, path: '/private', command: 'private', stdout: 'private',
    safeCopy: { token: 'private' } }], source: 'private', olderTasks: true };
} } };
activityWindow.top = activityWindow;
vm.runInNewContext('(' + bridgeSource + ')(false, false);', { window: activityWindow, location: new URL('tauri://localhost/') });
const recent = await readNativeActivity(activityWindow.relaiNative);
assert.deepEqual(recent, { entries: [activityRow], olderTasks: true });
await activityWindow.relaiNative.readRecentActivity({ path: '/private', url: '/api/logs', limit: 500 });
assert.deepEqual(activityInvokes, [['desktop_activity_history'], ['desktop_activity_history']]);
for (const invalid of [
  { tool: 'private' }, { status: 'private' }, { project: 'C:\\private' }, { project: '__proto__' },
  { at: '2026-01-01T00:00:00.000Z/private' }, { durationMs: -1 }, { durationMs: 1.5 }
]) {
  await assert.rejects(() => readNativeActivity({
    readRecentActivity: () => ({ entries: [{ ...activityRow, ...invalid }], olderTasks: false })
  }));
}
await assert.rejects(() => readNativeActivity({
  readRecentActivity: () => ({ entries: Array(51).fill(activityRow), olderTasks: false })
}));
await assert.rejects(() => readNativeActivity());
const noClock = await readNativeActivity({
  readRecentActivity: () => ({ entries: [{ ...activityRow, at: '2026-02-31T12:00:00.000Z' }, activityRow],
    olderTasks: false })
});
assert.equal(noClock.entries[0].at, null);
assert.deepEqual(noClock.entries[1], activityRow);
const ActivityRoute = createActivityRoute(() => { throw new Error('No web slices in native Activity.'); });
const firstActivity = renderToStaticMarkup(h(ActivityRoute, { nativeReadOnly: true }));
assert.match(firstActivity, /Loading activity/);
assert.doesNotMatch(firstActivity, /Copy|details|private/);
const activityList = renderToStaticMarkup(h(NativeActivityList, { page: recent }));
assert.match(activityList, /55 ms/);
assert.match(activityList, /Older task events are not shown/);
assert.match(activityList, /Succeeded/);
assert.doesNotMatch(activityList, /private|\/api\/|href=/);
assert.match(renderToStaticMarkup(h(NativeActivityList, { page: { entries: [], olderTasks: false } })),
  /No recent activity/);

// The local view must never mount the web inspector, its sampler or controls.
assert.match(nativeBuildSource, /"desktop_running_commands"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-running-commands'));
const processInvokes = [];
const processCounts = { running: 2, starting: 1, stopping: 0, unresolved: 1, hasMore: false };
const processWindow = { __TAURI_INTERNALS__: { invoke(name, args) {
  processInvokes.push([name, JSON.parse(JSON.stringify(args))]);
  return { ...processCounts, pid: 41, label: 'private', command: 'private', cwd: 'private', token: 'private' };
} } };
processWindow.top = processWindow;
vm.runInNewContext('(' + bridgeSource + ')(false, false);', { window: processWindow, location: new URL('tauri://localhost/') });
assert.deepEqual(await readNativeRunningCommands(processWindow.relaiNative, 'Demo'), processCounts);
for (const bad of ['..', '@filesystem', '__proto__', 'a/b', { alias: 'Demo', action: 'stop' }]) {
  await assert.rejects(() => readNativeRunningCommands(processWindow.relaiNative, bad));
}
assert.deepEqual(processInvokes, [['desktop_running_commands', { alias: 'Demo' }]]);
for (const bad of [{ running: -1 }, { starting: 0.5 }, { unresolved: '1' }, { stopping: 25 },
  { running: NaN }, { hasMore: 'false' }, { hasMore: true }]) {
  await assert.rejects(() => readNativeRunningCommands({ readRunningCommands: () => ({ ...processCounts, ...bad }) }, 'Demo'));
}
const fullPage = { ...processCounts, running: 23, hasMore: true };
assert.deepEqual(await readNativeRunningCommands({ readRunningCommands: () => fullPage }, 'Demo'), fullPage);
await assert.rejects(() => readNativeRunningCommands(undefined, 'Demo'));
const inertProcesses = createProcessesRoute(() => assert.fail('Native inventory mounted the global process list.'));
const initialProcesses = renderToStaticMarkup(h(inertProcesses, { nativeReadOnly: true }));
assert.match(initialProcesses, /Loading projects/);
assert.doesNotMatch(initialProcesses, /Stop|process-output|process-list|Archive|private/);

// Task history is a separate fixed, read-only invoke. Reject malformed
// cursors before IPC and strip everything except the narrow summary fields.
assert.match(nativeBuildSource, /"desktop_task_history"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-task-history'));
const firstCursor = { updatedAtMs: 345, id: 'history-2' };
const sampleTask = {
  id: 'history-2', title: 'Ship installer', workspace: 'Demo', status: 'completed',
  resumeStatus: '', validation: 'passed', currentActivity: '', summary: 'Verified build',
  startedAt: '', updatedAt: '2026-10-31T00:00:00Z', toolCallCount: 11, activeCalls: 0,
  steps: [{ title: 'Test', status: 'completed', detail: 'must-not-cross' }],
  objective: 'must-not-cross', events: [{ stdout: 'must-not-cross' }], principalFingerprint: 'must-not-cross'
};
const taskInvokes = [];
const taskWindow = { __TAURI_INTERNALS__: { invoke(name, args) {
  taskInvokes.push([name, JSON.parse(JSON.stringify(args))]);
  return { tasks: [sampleTask], nextCursor: args.cursor ? null : firstCursor, token: 'must-not-cross' };
} } };
taskWindow.top = taskWindow;
vm.runInNewContext('(' + bridgeSource + ')(false, false);', { window: taskWindow, location: new URL('http://tauri.localhost/') });
const tasks = await readNativeTaskHistory(taskWindow.relaiNative);
assert.deepEqual(tasks.nextCursor, firstCursor);
assert.equal(tasks.tasks[0].plan.steps[0].title, 'Test');
assert.doesNotMatch(JSON.stringify(tasks), /must-not-cross/);
assert.equal((await readNativeTaskHistory(taskWindow.relaiNative, firstCursor)).nextCursor, null);
for (const bad of [{ ...firstCursor, path: '/api/login' }, { id: 'bad\nid', updatedAtMs: 345 }, { id: 'a', updatedAtMs: 0 }]) {
  await assert.rejects(() => readNativeTaskHistory(taskWindow.relaiNative, bad));
}
assert.deepEqual(taskInvokes, [
  ['desktop_task_history', { cursor: null }],
  ['desktop_task_history', { cursor: firstCursor }]
]);
await assert.rejects(() => readNativeTaskHistory());
await assert.rejects(() => readNativeTaskHistory({ readTaskHistory: () => ({ tasks: [sampleTask], nextCursor: firstCursor }) }, firstCursor));
await assert.rejects(() => readNativeTaskHistory({ readTaskHistory: () => ({ tasks: [sampleTask, sampleTask], nextCursor: null }) }));
assert.match(nativeBuildSource, /"desktop_task_control"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-task-control'));
const id = 'd0aab545-198e-4950-82ac-e824179307fb';
const activeTask = { ...sampleTask, id, startedAt: '2026-10-31T00:00:00Z', status: 'running',
  runningOperations: 1, sourceCursor: firstCursor, confirmed: true, trustedLocalTaskControl: true };
assert.deepEqual(nativeTaskActions(activeTask), ['stop', 'cancel']);
assert.deepEqual(nativeTaskActions({ ...activeTask, runningOperations: 0 }), ['cancel']);
for (const status of ['failed', 'cancelled', 'completed', 'inactive', 'unknown', 'cancelling']) {
  assert.deepEqual(nativeTaskActions({ ...activeTask, status }), []);
}
assert.deepEqual(nativeTaskActions({ ...activeTask, id: 'not-a-live-uuid' }), []);
let answer = { state: 'declined' };
taskWindow.__TAURI_INTERNALS__.invoke = (name, args) => {
  taskInvokes.push([name, JSON.parse(JSON.stringify(args))]);
  return answer;
};
const control = action => controlNativeTask(taskWindow.relaiNative, activeTask, action);
assert.equal((await control('cancel')).refresh, false);
assert.deepEqual(taskInvokes.at(-1), ['desktop_task_control', {
  request: { id, startedAt: activeTask.startedAt, action: 'cancel', cursor: firstCursor }
}]);
const priorControlCount = taskInvokes.length;
assert.equal((await control('goal_stop')).refresh, false);
assert.equal((await controlNativeTask(taskWindow.relaiNative, sampleTask, 'cancel')).refresh, false);
assert.equal(taskInvokes.length, priorControlCount);
for (const [action, state, fields, pattern] of [
  ['stop', 'stopRequested', { count: 2 }, /Stop requested for 2 actions/],
  ['stop', 'noRunningActions', {}, /No matching/],
  ['cancel', 'cancelling', { cleanupConfirmed: false }, /cleanup remains unconfirmed/],
  ['cancel', 'cancelled', { cleanupConfirmed: true }, /Task cancelled/],
  ['cancel', 'cancelled', {}, /Could not confirm/],
  ['cancel', 'conflict', {}, /task changed/],
  ['cancel', 'stopRequested', { count: 1 }, /Could not confirm/],
  ['stop', 'unconfirmed', {}, /Could not confirm/]
]) {
  answer = { state, ...fields, message: 'must-not-cross' };
  const result = await control(action);
  assert.match(result.message, pattern);
  assert.doesNotMatch(result.message, /must-not-cross/);
  assert.equal(result.refresh, true);
}
let sends = 0;
assert.match((await controlNativeTask({ controlTask: async () => {
  sends++; throw new Error('unknown outcome');
} }, activeTask, 'stop')).message, /Could not confirm/);
assert.equal(sends, 1, 'never replay a task control request on IPC interruption');
assert.ok(dashboardCapability.permissions.includes('allow-desktop-task-changes'));
assert.match(nativeBuildSource, /"desktop_task_changes"/);
assert.doesNotMatch(bridgeSource, /\/api\/tasks|\/mcp|openExternal|showDiff/);
const selection = { id, workspace: 'Demo', cursor: firstCursor };
const changePage = {
  id, workspace: 'Demo', truncated: true, patch: 'must-not-cross',
  files: [
    { path: 'src/café.rs', code: 'M', historyMode: 'live', additions: 3, deletions: 2, content: 'must-not-cross' },
    { path: 'recorded.txt', code: '?', historyMode: 'unavailable', additions: null, deletions: null },
    { path: 'app.ts', code: 'A', historyMode: 'committed', additions: 1, deletions: 0 }
  ]
};
taskWindow.__TAURI_INTERNALS__.invoke = (name, args) => {
  taskInvokes.push([name, JSON.parse(JSON.stringify(args))]);
  return changePage;
};
const metadata = await readNativeTaskChanges(taskWindow.relaiNative, { ...activeTask, url: '/api/tasks/diff', file: 'must-not-cross' });
assert.deepEqual(taskInvokes.at(-1), ['desktop_task_changes', { request: selection }]);
assert.equal(metadata.files[1].origin, 'Unverified history');
assert.equal(metadata.files[2].origin, 'Committed');
assert.doesNotMatch(JSON.stringify(metadata), /must-not-cross/);
const failChanges = value => assert.rejects(() => readNativeTaskChanges({ readTaskChanges: () => value }, activeTask));
for (const bad of [ { ...changePage, id: 'other' }, { ...changePage, workspace: 'elsewhere' }, { ...changePage, truncated: 'no' },
  { ...changePage, files: Array(501).fill(changePage.files[0]) }, { ...changePage, files: [changePage.files[0], changePage.files[0]] }
]) await failChanges(bad);
for (const invalidRow of [
  { path: '../leak' }, { path: 'C:\\private' }, { path: '/absolute' }, { path: 'a\nb' }, { code: 'unknown' },
  { historyMode: 'unavailable' }, { additions: -1 }, { deletions: null }
]) await failChanges({ ...changePage, files: [{ ...changePage.files[0], ...invalidRow }] });
const changesInvokes = taskInvokes.length;
const untrustedTask = { ...activeTask, workspace: '@filesystem' };
await assert.rejects(() => readNativeTaskChanges(taskWindow.relaiNative, untrustedTask));
assert.match(renderToStaticMarkup(h(NativeTaskChanges, { task: activeTask })), /Show changed files/);
assert.equal(renderToStaticMarkup(h(NativeTaskChanges, { task: untrustedTask })), '');
assert.equal(taskInvokes.length, changesInvokes, 'no metadata request before explicit selection');
const NativeTaskRoute = createSessionsRoute(() => ({ tasks: [{ title: 'forbidden web fallback' }] }));
const initialTasks = renderToStaticMarkup(h(NativeTaskRoute, { nativeReadOnly: true }));
assert.match(initialTasks, /Loading tasks/);
assert.doesNotMatch(initialTasks, /forbidden web fallback|Cancel task|Stop commands/);

const ProjectRoute = createWorkspacesRoute(() => ({ config: { projectAccess: { directFilesystem: true } } }));
const HomeRoute = createHomeRoute(() => { throw new Error('native Overview must not read the HTTP dashboard store'); });
globalThis.location = {hash: '#workspaces'};
assert.match(renderToStaticMarkup(h(ProjectRoute)), /Access outside projects: On/);
globalThis.window = {relaiDesktop: {}};
assert.match(renderToStaticMarkup(h(ProjectRoute)), /Access outside projects: Checking/);
const nativeProjectRoute = renderToStaticMarkup(h(ProjectRoute, {nativeReadOnly: true}));
assert.match(nativeProjectRoute, /Access outside projects: Checking/);
assert.match(nativeProjectRoute, /Add project/);
assert.doesNotMatch(nativeProjectRoute, /Adding and editing projects are not available/);
const nativeHome = renderToStaticMarkup(h(HomeRoute, {nativeReadOnly: true}));
assert.match(nativeHome, /data-native-home/);
assert.match(nativeHome, /data-native-home-health="loading"/);
assert.doesNotMatch(nativeHome, /not connected to the native backend/);
const readyHome = renderToStaticMarkup(h(NativeHomeView, {summary}));
assert.match(readyHome, /Project configuration is healthy/);
assert.doesNotMatch(readyHome, /Project details are read-only|backend is being connected/);
assert.match(readyHome, /data-native-home-project-count="1"/);
assert.match(runningService, /Local connection service/);
assert.match(runningService, /does not confirm a Secure MCP Tunnel or ChatGPT connection/);
assert.equal(renderToStaticMarkup(h(NativeConnectionService, { status: { state: 'unsupported' } })), '');
delete globalThis.window;
delete globalThis.location;
for (const [state, text] of [['on','On'],['off','Off'],['missing','No saved configuration'],['unavailable','Unavailable'],['unsupported','Unsupported']]) {
  assert.match(renderToStaticMarkup(h(ProjectFileAccessStatus, {state})), new RegExp('Access outside projects: '+text));
}

const SettingsRoute = createSettingsRoute(() => { throw new Error('Native Settings must not read the HTTP dashboard store'); });
const nativeBuild = { version: '1.3.0', platform: 'windows', arch: 'x86_64', primaryKeyMenu: true };
const accountBridge = makeBridge('http://tauri.localhost/index.html?surface=desktop', false, false, false,
  { ...nativeBuild, token: 'must-not-cross', path: '/private/profile' });
assert.deepEqual({ ...accountBridge.desktopInfo }, nativeBuild);
assert.ok(Object.isFrozen(accountBridge.desktopInfo));
assert.equal(makeBridge('https://example.invalid/', false, false, false, nativeBuild), undefined);
assert.equal(makeBridge('http://tauri.localhost/', true, false, false, nativeBuild), undefined);
assert.equal(makeBridge('http://tauri.localhost:8888/', false, false, false, nativeBuild), undefined);
assert.equal(makeBridge('http://user:pass@tauri.localhost/', false, false, false, nativeBuild), undefined);
assert.equal(makeBridge('http://tauri.localhost/public/foo', false, false, false, nativeBuild), undefined);
const unsupportedBuild = makeBridge('tauri://localhost/', false, false, false,
  { version: 'not-a-version', platform: 'linux', primaryKeyMenu: true, arch: '/private/profile' });
assert.deepEqual({ ...unsupportedBuild.desktopInfo }, { platform: 'linux', version: null, arch: null, primaryKeyMenu: false });
assert.match(nativeBuildSource, /"desktop_tool_catalog"/);
assert.ok(dashboardCapability.permissions.includes('allow-desktop-tool-catalog'));
const toolInvokes = [];
const sampleTool = { name: 'relai_read', title: 'Read files', description: 'Read text.', capabilities: ['inspect'] };
const toolsWindow = { __TAURI_INTERNALS__: { invoke(...args) {
  toolInvokes.push(args);
  return [{ ...sampleTool, parameters: ['private'], actions: [{ token: 'hidden' }], root: '/private' }];
} } };
toolsWindow.top = toolsWindow;
vm.runInNewContext('(' + bridgeSource + ')(false, false);', { window: toolsWindow, location: new URL('tauri://localhost/') });
const displayedTools = await readNativeToolCatalog(toolsWindow.relaiNative);
assert.deepEqual(toolInvokes, [['desktop_tool_catalog']]);
assert.deepEqual(displayedTools, [sampleTool]);
assert.ok(toolMatchesFilters(displayedTools[0], { search: 'relai_read', capability: 'inspect' }));
assert.ok(!toolMatchesFilters(displayedTools[0], { search: 'private' }));
await assert.rejects(() => readNativeToolCatalog(undefined));
for (const bad of [
  { ok: true, tools: [sampleTool] }, [], Array(65).fill(sampleTool), [sampleTool, sampleTool],
  [{ ...sampleTool, name: '../read' }], [{ ...sampleTool, title: 'x'.repeat(97) }],
  [{ ...sampleTool, description: 'x'.repeat(513) }], [{ ...sampleTool, description: { token: 'hidden' } }],
  [{ ...sampleTool, capabilities: Array(1) }], [{ ...sampleTool, capabilities: ['invalid'] }], [{ ...sampleTool, capabilities: [{ token: 'hidden' }] }]
]) {
  await assert.rejects(() => readNativeToolCatalog({ readToolCatalog: () => bad }));
}

const previousCalls = calls.length;
globalThis.window = { relaiNative: accountBridge };
globalThis.location = { hash: '#settings/connection' };
assert.doesNotThrow(() => renderToStaticMarkup(h(SettingsRoute, { nativeReadOnly: true })));
const connection = renderToStaticMarkup(h(SettingsView, { nativeReadOnly: true, subPage: 'connection' }));
assert.match(connection, /data-settings-react="connection"/);
assert.match(connection, /Checking local service/);
assert.match(connection, /Connection Settings/);
assert.match(connection, /Windows dialog/);
assert.doesNotMatch(connection, /<input|must-not-cross|private\/profile|not connected to the native backend|Sign out|Log out/);
assert.equal(calls.length, previousCalls, 'Rendering Connection must not trigger actions or network access.');
const renderSettings = subPage => renderToStaticMarkup(h(SettingsView, { subPage, nativeReadOnly: true }));
const about = renderSettings('about');
assert.match(about, /v1\.3\.0/);
assert.match(about, /Windows · x64/);
assert.doesNotMatch(about, /must-not-cross|private\/profile|Developer options|Development build/);
assert.match(renderSettings('application'), /View installed version/);
assert.doesNotMatch(renderSettings('application'), /#tools|Developer options/);
globalThis.window.localStorage = { getItem: key => key === 'relai_developer_options_unlocked' ? '1' : null };
const developerApplication = renderSettings('application');
assert.match(developerApplication, /href="#tools">ChatGPT tools/);
assert.doesNotMatch(developerApplication, /#extensions|Goal Mode|Experimental|<input|role="switch"/);
delete globalThis.window.localStorage;
assert.doesNotMatch(renderSettings('application'), /Check for updates|>Download|>Install/);
const preferences = renderSettings('preferences');
assert.match(preferences, /aria-label="Theme"/);
assert.equal((preferences.match(/role="radio"/g) || []).length, 3);
assert.doesNotMatch(preferences, /Pulse|notifications|not connected to the native backend/);
globalThis.window = { relaiNative: unsupportedBuild };
assert.doesNotMatch(renderSettings('connection'), /Connection Settings|Windows dialog/);
const unsupported = renderToStaticMarkup(h(NativeConnectionService, { settings: true, status: { state: 'unsupported' } }));
assert.match(unsupported, /not available in this build/);
assert.doesNotMatch(unsupported, /Start local service|Stop local service/);
const unavailable = renderToStaticMarkup(h(NativeConnectionService, { settings: true, status: { state: 'unavailable' } }));
assert.match(unavailable, /Check again/);
assert.doesNotMatch(unavailable, /Start local service|Stop local service/);
delete globalThis.location;
delete globalThis.window;

const page = renderToStaticMarkup(h(SettingsView, { subPage: 'privacy', nativeReadOnly: true }));
assert.match(page, /data-settings-react="privacy"/);
assert.match(page, /Saved privacy settings/);
assert.match(page, /href="#devices">View device permissions/);
assert.doesNotMatch(page, /Manage device permissions|Open console/);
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

// Commands admit a typed current value and a different desired value only.
const unchangedCalls = calls.length;
for (const [old, next] of [[true, true], [false, false], [undefined, true], ['false', true], [false, 1]]) {
  await assert.rejects(accountBridge.setProjectAccess(old, next));
  await assert.rejects(accountBridge.setDiagnosticTelemetry(old, next));
}
assert.equal(calls.length, unchangedCalls);
assert.equal((await accountBridge.setProjectAccess(false, true)).state, 'saved');
assert.equal((await accountBridge.setDiagnosticTelemetry(false, true)).state, 'saved');
assert.deepEqual(calls.slice(unchangedCalls), ['desktop_set_project_access', 'desktop_set_diagnostic_telemetry']);
const running = { state: 'running' };
const profile = { status: candidate, service: running };
const failOnSave = { setProjectAccess() { assert.fail('Unexpected write'); } };
for (const denied of [
  { status: { state: 'missing' }, service: running },
  { status: { ...candidate, directFilesystem: null }, service: running },
  { status: { ...candidate, directFilesystem: 'true' }, service: running },
  ...['starting', 'unsupported', 'unavailable', 'stopped'].map(state => ({ status: candidate, service: { state } }))
]) {
  assert.equal(nativeFileAccessChange(failOnSave, denied), null);
  assert.equal((await changeNativeFileAccess(failOnSave, denied)).state, 'unavailable');
}
assert.equal(nativeFileAccessChange({}, profile), null);
for (const enabled of [true, false]) {
  const before = { status: { ...candidate, directFilesystem: !enabled }, service: running };
  for (const [receipt, verified, outcome] of [
    ['saved', enabled, 'saved'], ['saved', !enabled, 'unconfirmed'], ['saved', null, 'unconfirmed'],
    ['cancelled', !enabled, 'cancelled'], ['busy', !enabled, 'busy'], ['conflict', enabled, 'conflict'],
    ['unavailable', !enabled, 'unavailable'], ['invalid', !enabled, 'invalid'],
    ['unconfirmed', enabled, 'unconfirmed'], ['__proto__', enabled, 'unconfirmed'],
    ['lost', enabled, 'unconfirmed']
  ]) {
    const observations = [];
    const answer = await changeNativeFileAccess({
      setProjectAccess(...args) {
        observations.push(args);
        if (receipt === 'lost') throw new Error('must-not-cross');
        return { state: receipt, token: 'must-not-cross' };
      },
      readPrivacyStatus() {
        observations.push('reread');
        return { ...candidate, directFilesystem: verified, path: '/private/profile' };
      },
      readConnectionServiceStatus() {
        observations.push('service');
        return { ...running, token: 'must-not-cross' };
      }
    }, before);
    assert.deepEqual(observations, [[!enabled, enabled], 'reread', 'service']);
    assert.deepEqual(answer, { state: outcome, profile: { status: { ...candidate, directFilesystem: verified }, service: running } });
  }
}
const diagnosticsStatus = { ...candidate, diagnosticTelemetry: false };
const noTelemetryWrites = { setDiagnosticTelemetry() { assert.fail('Unexpected diagnostics edit'); } };
for (const denied of [
  { status: candidate, service: running },
  { status: { ...candidate, diagnosticTelemetry: 1 }, service: running },
  { status: { state: 'missing' }, service: running },
  ...['starting', 'stopped', 'unsupported', 'unavailable'].map(state => ({ status: diagnosticsStatus, service: { state } }))
]) assert.equal((await changeNativeDiagnostics(noTelemetryWrites, denied)).state, 'unavailable');
assert.equal((await changeNativeDiagnostics({}, { status: diagnosticsStatus, service: running })).state, 'unavailable');
for (const enabled of [false, true]) {
  const before = { status: { ...candidate, diagnosticTelemetry: !enabled }, service: running };
  for (const [receipt, verified, outcome] of [
    ['saved', enabled, 'saved'], ['saved', !enabled, 'unconfirmed'], ['saved', null, 'unconfirmed'],
    ['cancelled', !enabled, 'cancelled'], ['busy', !enabled, 'busy'], ['conflict', enabled, 'conflict'],
    ['__proto__', enabled, 'unconfirmed'], ['lost', enabled, 'unconfirmed']
  ]) {
    const submitted = [];
    const target = { ...candidate, diagnosticTelemetry: verified };
    const result = await changeNativeDiagnostics({
      setProjectAccess() { assert.fail('diagnostics cannot change project access'); },
      setDiagnosticTelemetry(...args) {
        submitted.push(args);
        if (receipt === 'lost') throw new Error('must-not-cross');
        return { state: receipt, endpoint: 'must-not-cross' };
      },
      readPrivacyStatus() {
        submitted.push('observed');
        return { ...target, usageReportingRequired: true, endpoint: 'must-not-cross' };
      },
      readConnectionServiceStatus() { return running; }
    }, before);
    assert.deepEqual(submitted, [[!enabled, enabled], 'observed']);
    assert.deepEqual(result, { state: outcome, profile: { status: target, service: running } });
  }
}
console.log('Native Settings preserve redacted controls, application checks and separately confirmed file access and diagnostic telemetry with authoritative readback.');

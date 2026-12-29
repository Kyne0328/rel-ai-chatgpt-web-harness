import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { assertElectronRuntimeCoverage, assertRuntimeResourceMappings } from '../scripts/packaged-runtime-parity.mjs';
import { WINDOWS_UPDATER_VERSION_ASAR_FILES } from '../scripts/packaged-windows-updater-version.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const utils = await import(pathToFileURL(path.join(root, 'electron', 'launcher-utils.js')).href);
const launcherConfigModule = await import(pathToFileURL(path.join(root, 'electron', 'launcher-config.js')).href);
const { saveLauncherConfig } = launcherConfigModule.default || launcherConfigModule;
const { hasExistingConfig, normalizePort, normalizeTunnelId, readGuiConfig } = utils.default || utils;

assert.equal(normalizePort(3333), 3333);
assert.equal(normalizePort('4444'), 4444);
assert.throws(() => normalizePort(80), /between 1024 and 65535/);
assert.equal(normalizeTunnelId(' tunnel_12345678 '), 'tunnel_12345678');
assert.throws(() => normalizeTunnelId('not-a-tunnel'), /must start with tunnel_/i);

const electronPkg = JSON.parse(fs.readFileSync(path.join(root, 'electron', 'package.json'), 'utf8'));
const rootPkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
const electronRoot = path.join(root, 'electron');
const electronRuntimeFiles = assertElectronRuntimeCoverage({ electronRoot, electronPackage: electronPkg });
assert.throws(() => assertElectronRuntimeCoverage({
  electronRoot, electronPackage: electronPkg,
  asarEntries: new Set(electronRuntimeFiles.filter(file => file !== 'startup-splash.js'))
}), /Packaged ASAR is missing Electron runtime source: startup-splash.js/,
'A packaged ASAR missing a desktop module must fail verification');
assert.throws(() => assertElectronRuntimeCoverage({
  electronRoot, electronPackage: { build: { ...electronPkg.build, files: electronPkg.build.files.filter(file => file !== 'startup-splash.js') } }
}), /Electron files allowlist omits runtime source: startup-splash.js/,
'New desktop modules must not silently fall outside the explicit allowlist');
assert.equal(electronPkg.build.nsis.runAfterFinish, true, 'fresh Windows installs must offer to launch Rel.AI immediately so first-run setup is visible');
const srcResource = electronPkg.build.extraResources.find(item => item.from === '../src');
assert.ok(srcResource, 'Electron packaging must include the backend source runtime.');
for (const platform of ['win32', 'linux', 'darwin']) {
  assertRuntimeResourceMappings({ sourceRoot: root, rootPackage: rootPkg, electronPackage: electronPkg, platform });
}
assert.equal(fs.existsSync(path.join(root, 'src', 'mcp', 'ui', 'task-panel.html')), false, 'Electron packaging must not retain the removed MCP Apps task panel.');
assert.equal(fs.existsSync(path.join(root, 'src', 'mcp', 'ui', 'workflow-card.html')), false, 'Electron packaging must not retain the removed legacy task card.');

for (const file of [
  'desktop-host.js',
  'secure-tunnel-runtime.js',
  'tunnel-runtime-pool.js',
  'tunnel-credentials.js',
  'tunnel-connections.js',
  'service-runtime.js',
  'service-process.js',
  'service-process-client.js',
  'runtime-log-snapshot.js',
  'service-activity-projection.js',
  'desktop-settings.js',
  'desktop-status.js',
  'preload.cjs',
  'ipc-handlers.js',
  'ipc-security.js',
  'window-security.js'
]) assert.ok(electronPkg.build.files.includes(file), `Electron packaging must include ${file}`);

const macManualUpdater = 'macos-manual-updater.js';
for (const platform of ['win32', 'linux', 'darwin']) {
  const options = { electronRoot, electronPackage: electronPkg, platform };
  const asarEntries = new Set(assertElectronRuntimeCoverage(options));
  assert.equal(asarEntries.has(macManualUpdater), platform === 'darwin');
  if (platform === 'darwin') asarEntries.delete(macManualUpdater);
  else asarEntries.add(macManualUpdater);
  assert.throws(() => assertElectronRuntimeCoverage({ ...options, asarEntries }), /macOS manual updater|macos-manual-updater/);
}

const legacyClipboard = 'legacy-desktop-clipboard.js';
const devClipboard = 'build/' + legacyClipboard;
const windowsRuntime = assertElectronRuntimeCoverage({ electronRoot, electronPackage: electronPkg, platform: 'win32' });
assert.ok(windowsRuntime.includes('desktop-os-operations.js') && !windowsRuntime.includes(legacyClipboard));
assert.throws(() => assertElectronRuntimeCoverage({
  electronRoot, electronPackage: electronPkg, platform: 'win32',
  asarEntries: new Set([...windowsRuntime, legacyClipboard])
}), /Windows ASAR contains its retired Node MCP Clipboard effect owner/);
for (const platform of ['linux', 'darwin']) {
  assert.ok(assertElectronRuntimeCoverage({ electronRoot, electronPackage: electronPkg, platform }).includes(legacyClipboard));
}
for (const target of ['win', 'linux', 'mac']) {
  const packagedElectronFiles = new Set([...electronPkg.build.files, ...(electronPkg.build[target].files || [])]
    .filter(file => typeof file === 'string' && !file.startsWith('!')));
  for (const file of packagedElectronFiles) {
    if (file.includes('*') || !/\.(?:cjs|mjs|js)$/.test(file)
      || WINDOWS_UPDATER_VERSION_ASAR_FILES.includes(file) || file === devClipboard) continue;
    const source = fs.readFileSync(path.join(root, 'electron', file), 'utf8');
    const localImports = [
      ...source.matchAll(/(?:import|export)\s+(?:.+?\s+from\s+)?['"](\.\/[^'"]+)['"]/g),
      ...source.matchAll(/import\s*\(\s*['"](\.\/[^'"]+)['"]\s*\)/g)
    ];
    for (const match of localImports) {
      const dependency = path.posix.normalize(path.posix.join(path.posix.dirname(file), match[1]));
      if (file === 'desktop-host.js' && (dependency === legacyClipboard || dependency === devClipboard)) {
        assert.match(source, /if \(installedClipboard === null\) \{\s*const legacy = process\.platform === 'win32' && app\.isPackaged === true\s*\? await import\('\.\/build\/legacy-desktop-clipboard\.js'\)\s*:\s*await import\('\.\/legacy-desktop-clipboard\.js'\)/);
        assert.equal(packagedElectronFiles.has(dependency), target === 'win' ? dependency === devClipboard : dependency === legacyClipboard);
        continue;
      }
      if (file === 'app-updater.js' && dependency === macManualUpdater) {
        assert.match(source.slice(0, match.index), /platform === 'darwin' && support\.supported\s*\? manualMacUpdater \|\| \(await $/);
        assert.equal(packagedElectronFiles.has(dependency), target === 'mac');
        continue;
      }
      if (file === 'app-updater.js' && dependency === WINDOWS_UPDATER_VERSION_ASAR_FILES[0]) {
        assert.match(source.slice(0, match.index), /if \(app\.isPackaged === true && \(platform === 'win32' \|\| platform === 'linux'\) && process\.versions\.electron\)/);
        assert.equal(packagedElectronFiles.has(dependency), target === 'win' || target === 'linux');
        continue;
      }
      if (['win', 'linux'].includes(target) && file === 'app-updater.js' && dependency === 'legacy-update-version-admission.js') {
        assert.ok(source.slice(0, match.index).endsWith('} else {\n      ({ legacyUpdateVersionAdmission:versionAdmission } = await '));
        assert.ok(!packagedElectronFiles.has(dependency), 'Installed ASAR must not contain its guarded legacy admission owner');
        continue;
      }
      if (target === 'win' && file === 'desktop-notifications.js'
        && dependency === 'legacy-notification-preferences.js'
        && source.slice(0, match.index).endsWith('windowsPackage ? null : await ')) {
        assert.ok(!packagedElectronFiles.has(dependency), 'Windows ASAR must not contain the guarded notification fallback');
        continue;
      }
      if (target === 'win' && file === 'diagnostic-files.js' && dependency === 'legacy-diagnostic-export.js') {
        const beforeImport = source.slice(0, match.index).split('\n')
          .map(line => line.trim()).filter(line => line && !line.startsWith('//'));
        assert.ok(beforeImport.includes("const windows = process.platform === 'win32' && app.isPackaged === true;")
          && beforeImport.at(-2) === "if (windows) return exportWindowsReport(app.getPath('userData'), sanitized);"
          && beforeImport.at(-1) === 'const { exportLegacyDiagnosticReport } = await',
        'Only the production Windows native export may omit the guarded legacy diagnostic writer');
        assert.ok(!packagedElectronFiles.has(dependency), 'Windows ASAR must not contain the guarded diagnostic fallback');
        continue;
      }
      if (target === 'win' && file === 'desktop-lifecycle.js' && dependency === 'legacy-desktop-lifecycle-state.js') {
        const beforeImport = source.slice(0, match.index);
        assert.ok(beforeImport.includes("const windows = process.platform === 'win32' && app.isPackaged === true;")
          && beforeImport.endsWith('const legacy = windows ? null : (await '),
        'Only the production Windows native lifecycle route may omit the guarded JSON store');
        assert.ok(!packagedElectronFiles.has(dependency), 'Windows ASAR must not contain the guarded lifecycle store');
        continue;
      }
      if (['win', 'linux'].includes(target) && file === 'build-provenance.js' && dependency === 'legacy-build-provenance-reader.js') {
        assert.match(source, /const nativeDesktop = \(process\.platform === 'win32' \|\| process\.platform === 'linux'\)\s+&& \(process\.versions\.electron !== undefined \|\| Object\.hasOwn\(process, 'resourcesPath'\)\);/);
        assert.ok(source.slice(0, match.index).endsWith('nativeDesktop ? null : await '),
          'Only the Windows and Linux Electron runtimes may omit the guarded legacy Build Status reader');
        assert.ok(!packagedElectronFiles.has(dependency), 'Native Build Status packages must not contain the guarded legacy reader');
        continue;
      }
      if (['win', 'linux'].includes(target) && file === 'app-updater-state.js' && dependency === 'legacy-update-check-store.js') {
        const beforeImport = source.slice(0, match.index);
        assert.ok(beforeImport.includes("const native = app.isPackaged === true && (process.platform === 'win32' || process.platform === 'linux');")
          && beforeImport.endsWith('const legacy = native ? null : '),
          'Only the installed Windows and Linux state stores may omit the guarded updater timestamp store');
        assert.ok(!packagedElectronFiles.has(dependency), 'The native check-time ASAR must not contain the guarded updater timestamp store');
        continue;
      }
      assert.ok(packagedElectronFiles.has(dependency), `Electron ${target} packaging must include ${dependency}, imported by ${file}`);
    }
  }
}

for (const removed of ['managed-ngrok.js', 'ngrok-token.js', 'public-connection-runtime.js', 'gateway-client.js', 'gateway-actions.js', 'gateway-device-identity.js', 'approval-token.js']) {
  assert.equal(electronPkg.build.files.includes(removed), false, `Electron packaging must not include removed transport module ${removed}`);
}

for (const [platform, filter] of [['win', ['manifest.json', 'win32/**']], ['linux', ['manifest.json', 'linux/**']]]) {
  const resource = electronPkg.build[platform].extraResources.find(item => item.from === '../vendor/tunnel-client');
  assert.ok(resource, `${platform} packaging must include the OpenAI tunnel client.`);
  assert.equal(resource.to, 'bin/tunnel-client');
  assert.deepEqual(resource.filter, filter);
  assert.equal(electronPkg.build[platform].extraResources.some(item => /vendor\/ngrok/i.test(String(item.from || ''))), false);
}
const ptyResources = {
  win: ['package.json', 'lib/**', 'prebuilds/win32-${arch}/**'],
  linux: ['package.json', 'lib/**', 'build/Release/pty.node', 'build/Release/spawn-helper'],
  mac: ['package.json', 'lib/**', 'prebuilds/darwin-${arch}/**']
};
for (const [platform, filter] of Object.entries(ptyResources)) {
  const resource = electronPkg.build[platform].extraResources.find(item => item.from === 'node_modules/node-pty');
  assert.ok(resource, `${platform} packaging must include the node-pty runtime.`);
  assert.equal(resource.to, 'node_modules/node-pty');
  assert.deepEqual(resource.filter, filter);
}
assert.equal(rootPkg.optionalDependencies?.['node-pty'], electronPkg.dependencies?.['node-pty'], 'root and packaged Electron PTY runtimes must use the same native dependency build');
assert.equal(electronPkg.dependencies?.['node-pty'], '1.1.0', 'packaged Electron PTY runtime must pin the native dependency exactly'); // rigidity-ok: node-pty is a native ABI dependency intentionally pinned for deterministic packaging.
assert.match(String(rootPkg.scripts['fetch:tunnel-client'] || ''), /scripts\/fetch-tunnel-client\.mjs/, 'fetch:tunnel-client must route to the tunnel-client fetcher');
assert.match(String(rootPkg.scripts['verify:tunnel-client'] || ''), /scripts\/verify-tunnel-client\.mjs/, 'verify:tunnel-client must route to the tunnel-client verifier');
assert.equal(rootPkg.scripts['fetch:ngrok'], undefined);
assert.equal(rootPkg.scripts['verify:ngrok'], undefined);

for (const renderer of ['wizard.html']) {
  const html = fs.readFileSync(path.join(root, 'electron', 'renderer', renderer), 'utf8');
  assert.ok(html.indexOf('color-tokens.css') < html.indexOf('app.css'), `${renderer} must load color tokens before component CSS.`);
}

const main = fs.readFileSync(path.join(root, 'electron', 'main.js'), 'utf8');
const desktopHost = fs.readFileSync(path.join(root, 'electron', 'desktop-host.js'), 'utf8');
const serviceProcess = fs.readFileSync(path.join(root, 'electron', 'service-process.js'), 'utf8');
const serviceRuntime = fs.readFileSync(path.join(root, 'electron', 'service-runtime.js'), 'utf8');
assert.match(main, /createDesktopHost/);
assert.doesNotMatch(main, /await desktop\.start\(\)/, 'Awaiting startup at module scope deadlocks Electron readiness');
assert.match(main, /desktop\.start\(\)\.then\([\s\S]*\)\.catch\(/, 'Desktop startup failures must be handled after successful-start update completion work');
assert.doesNotMatch(main, /createSecureTunnelRuntime|createTunnelCredentialStore|createServiceProcessClient|registerIpcHandlers/, 'Electron main must remain a composition root rather than a behavioral module');
assert.match(desktopHost, /createSecureTunnelRuntime/);
assert.match(desktopHost, /createTunnelCredentialStore/);
assert.match(desktopHost, /createServiceProcessClient/);
assert.match(desktopHost, /REL_AI_OFFICIAL_BUILD:\s*app\.isPackaged\s*===\s*true\s*\?\s*'1'\s*:\s*'0'/, 'the service process must enable built-in telemetry endpoints only for installed official builds');
assert.match(desktopHost, /utilityProcess/);
assert.doesNotMatch(desktopHost, /startHttpServer|stopAllManagedProcesses/, 'Electron desktop host must not own the MCP HTTP/runtime process path');
assert.doesNotMatch(desktopHost, /readLocalUsageSnapshot(?:Async)?|onboardingState|taskCodeWorkspace/, 'Rel.AI business operations must stay behind the utility-process boundary');
assert.match(desktopHost, /getLocalUsage:\s*serviceProcessClient\.getLocalUsage/);
assert.match(serviceProcess, /desktop-local-usage/);
assert.match(serviceProcess, /desktop-onboarding-handoff/);
assert.match(serviceProcess, /desktop-task-code-workspace/);
assert.doesNotMatch(main, /createGatewayClient|createPublicConnectionRuntime|createApprovalTokenManager|managedNgrok/);
assert.match(serviceRuntime, /serviceProcessClient\.start\(\{[\s\S]*host:[\s\S]*port:[\s\S]*token:/s);
assert.match(serviceRuntime, /secureTunnelRuntime\.start\(\{[\s\S]*tunnelId:[\s\S]*port:[\s\S]*localToken:[\s\S]*apiKey/s);
assert.match(serviceRuntime, /http:\/\/127\.0\.0\.1:\$\{actualPort\}/);
assert.doesNotMatch(serviceRuntime, /isPortAvailable/, 'desktop startup must bind the real service once and handle EADDRINUSE directly');
assert.doesNotMatch(serviceRuntime, /connectionMode|gateway|ngrok|onOAuthAuthorized/i);

const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-gui-test-'));
const configPath = path.join(stateDir, 'config.json');
const previousState = process.env.REL_AI_MCP_STATE_DIR;
const previousConfig = process.env.REL_AI_MCP_CONFIG;
process.env.REL_AI_MCP_STATE_DIR = stateDir;
process.env.REL_AI_MCP_CONFIG = configPath;
try {
  assert.equal(hasExistingConfig(), false);
  saveLauncherConfig({ port: 3333, tunnelId: 'tunnel_12345678', token: 'local-token-value' });
  assert.equal(hasExistingConfig(), true);
  assert.deepEqual(readGuiConfig(), { port: 3333, tunnelId: 'tunnel_12345678', token: 'local-token-value' });

  const env = fs.readFileSync(path.join(stateDir, '.env'), 'utf8');
  assert.match(env, /REL_AI_MCP_PORT/);
  assert.match(env, /REL_AI_MCP_TOKEN/);
  assert.match(env, /REL_AI_MCP_TUNNEL_ID/);
  assert.doesNotMatch(env, /NGROK|GATEWAY|CONNECTION_MODE|PUBLIC_URL/);

  const profile = JSON.parse(fs.readFileSync(path.join(stateDir, 'connection.json'), 'utf8'));
  assert.equal(profile.tunnelId, 'tunnel_12345678');
  assert.equal(profile.tunnelProvider, 'openai-secure-mcp');
  assert.equal(Object.hasOwn(profile, 'connector' + 'Name'), false);
  assert.equal(profile.host, '127.0.0.1');
  assert.equal('publicUrl' in profile, false);
  assert.equal('connectionMode' in profile, false);
  assert.equal('gatewayOrigin' in profile, false);

  const config = JSON.parse(fs.readFileSync(configPath, 'utf8'));
  config.workspaces.keep = { path: stateDir };
  fs.writeFileSync(configPath, `${JSON.stringify(config, null, 2)}\n`);
  saveLauncherConfig({ port: 4444, tunnelId: 'tunnel_abcdefgh', token: 'local-token-value' });
  assert.equal(JSON.parse(fs.readFileSync(configPath, 'utf8')).workspaces.keep.path, stateDir, 'Saving connection settings must preserve the core workspace config.');
} finally {
  if (previousState === undefined) delete process.env.REL_AI_MCP_STATE_DIR; else process.env.REL_AI_MCP_STATE_DIR = previousState;
  if (previousConfig === undefined) delete process.env.REL_AI_MCP_CONFIG; else process.env.REL_AI_MCP_CONFIG = previousConfig;
  fs.rmSync(stateDir, { recursive: true, force: true });
}

console.log('Electron launcher Secure MCP Tunnel contracts passed.');

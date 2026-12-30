import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { extractFile, listPackage } from '@electron/asar';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { electronPlatformSpec, normalizeElectronArch, normalizeElectronPlatform } from './electron-platform.mjs';
import { resolvePackagedDirectory } from './packaged-directory.mjs';
import { assertElectronRuntimeCoverage, assertPackagedRuntimeParity } from './packaged-runtime-parity.mjs';
import { BUNDLE_INVENTORY_NAME, verifyBundleInventory } from './dashboard-bundle-inventory.mjs';
import { buildIdFromFingerprint, normalizeBuildProvenance } from '../src/buildProvenance.js';
import { assertPackagedSevenZipExecutable } from './packaged-seven-zip.mjs';
import {
  buildSystemGitProbe, SYSTEM_GIT_PROBE_BINARY_PATH, SYSTEM_GIT_PROBE_MANIFEST_PATH, verifySystemGitProbe
} from './build-system-git-probe.mjs';
import { desktopWasmPaths } from './build-runtime-wasm.mjs';
import { desktopBackendAssetPath } from './build-desktop-backend.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const argv = process.argv.slice(2);
const platform = normalizeElectronPlatform(valueAfter(argv, '--platform', process.platform));
const targetArch = normalizeElectronArch(process.env.REL_AI_TARGET_ARCH || process.arch);
const spec = electronPlatformSpec(platform, targetArch);
const linuxReleaseFlags = argv.filter(arg => arg === '--linux-release');
const linuxRelease = linuxReleaseFlags.length > 0;
assert.ok(linuxReleaseFlags.length < 2 && (!linuxRelease
  || (platform === 'linux' && targetArch === 'x64' && process.platform === 'linux' && process.arch === 'x64')),
'--linux-release requires verification on a native Linux x64 host.');
const packageDirectory = resolvePackagedDirectory(root, argv, { platform });
const resourcesDirectory = String(spec.resourcesDirectory || 'resources').replaceAll('\\', '/');
const resourcePath = (...parts) => path.posix.join(resourcesDirectory, ...parts);
const resourcesRoot = path.join(packageDirectory, spec.resourcesDirectory || 'resources');
const libnutPlatformPackage = `libnut-${platform}`;

assert.ok(fs.existsSync(packageDirectory), `Packaged application directory does not exist: ${packageDirectory}`);
assert.ok(fs.statSync(packageDirectory).isDirectory(), `Packaged application path is not a directory: ${packageDirectory}`);

const fusesEntry = path.join(root, 'electron', 'node_modules', '@electron', 'fuses', 'dist', 'index.js');
assert.ok(fs.existsSync(fusesEntry), `Electron fuse inspector is missing: ${fusesEntry}`);
const { getCurrentFuseWire, FuseV1Options } = await import(pathToFileURL(fusesEntry).href);
const executablePath = path.join(packageDirectory, spec.executableName);
assert.ok(fs.existsSync(executablePath), `Packaged application executable does not exist: ${executablePath}`);
assertExecutable(executablePath, platform);
const fuseWire = await getCurrentFuseWire(executablePath);
const browserSpecificSnapshotEnabled = Number(fuseWire[FuseV1Options.LoadBrowserProcessSpecificV8Snapshot]) === 49;
if (browserSpecificSnapshotEnabled) {
  const browserSnapshot = path.join(packageDirectory, 'browser_v8_context_snapshot.bin');
  assert.ok(fs.existsSync(browserSnapshot), 'LoadBrowserProcessSpecificV8Snapshot is enabled, but browser_v8_context_snapshot.bin is missing.');
  assert.ok(fs.statSync(browserSnapshot).isFile() && fs.statSync(browserSnapshot).size > 0, 'browser_v8_context_snapshot.bin must be a non-empty file when its fuse is enabled.');
}

const tunnelClientRelativePath = resourcePath('bin', 'tunnel-client', spec.tunnelClientDirectory, spec.tunnelClientFile);
const sourceTunnelManifest = JSON.parse(fs.readFileSync(path.join(root, 'vendor', 'tunnel-client', 'manifest.json'), 'utf8'));
const sourceZoektManifest = JSON.parse(fs.readFileSync(path.join(root, 'vendor', 'zoekt', 'manifest.json'), 'utf8'));
const sourceTreeSitterManifest = JSON.parse(fs.readFileSync(path.join(root, 'vendor', 'tree-sitter', 'manifest.json'), 'utf8'));
const sourceZoektPlatformSpec = sourceZoektManifest.platforms?.[platform];
const sourceZoektSpec = sourceZoektPlatformSpec?.architectures?.[targetArch] || sourceZoektPlatformSpec;
assert.ok(sourceZoektSpec, `Zoekt provenance manifest does not support ${platform}/${targetArch}.`);
const zoektSearchRelativePath = resourcePath('bin', 'zoekt', platform, sourceZoektSpec.search.file);
const zoektIndexRelativePath = resourcePath('bin', 'zoekt', platform, sourceZoektSpec.index.file);
const requiredFiles = [
  spec.executableName,
  resourcePath('app.asar'),
  resourcePath('app-icon.png'),
  resourcePath('node_modules', '@modelcontextprotocol', 'server', 'package.json'),
  resourcePath('node_modules', '@modelcontextprotocol', 'node', 'package.json'),
  resourcePath('node_modules', '@modelcontextprotocol', 'core', 'package.json'),
  resourcePath('node_modules', '@streamparser', 'json', 'package.json'),
  resourcePath('node_modules', '@streamparser', 'json', 'dist', 'mjs', 'index.js'),
  resourcePath('node_modules', '@midscene', 'computer', 'package.json'),
  resourcePath('node_modules', '@midscene', 'core', 'package.json'),
  resourcePath('node_modules', '@midscene', 'shared', 'package.json'),
  resourcePath('node_modules', '@computer-use', 'libnut', 'package.json'),
  resourcePath('node_modules', '@computer-use', libnutPlatformPackage, 'package.json'),
  resourcePath('node_modules', '@computer-use', libnutPlatformPackage, 'build', 'Release', 'libnut.node'),
  resourcePath('node_modules', 'screenshot-desktop', 'package.json'),
  resourcePath('node_modules', '@opentelemetry', 'api', 'package.json'),
  resourcePath('node_modules', '@opentelemetry', 'exporter-trace-otlp-http', 'package.json'),
  resourcePath('node_modules', '@opentelemetry', 'resources', 'package.json'),
  resourcePath('node_modules', '@opentelemetry', 'sdk-trace', 'package.json'),
  resourcePath('node_modules', '@opentelemetry', 'context-async-hooks', 'package.json'),
  resourcePath('node_modules', '@opentelemetry', 'core', 'package.json'),
  resourcePath('node_modules', 'typescript', 'bin', 'tsc'),
  resourcePath('node_modules', '@typescript', `typescript-${platform}-${targetArch}`, 'lib', platform === 'win32' ? 'tsc.exe' : 'tsc'),
  resourcePath('node_modules', '@opentelemetry', 'semantic-conventions', 'package.json'),
  resourcePath('node_modules', '@hono', 'node-server', 'package.json'),
  resourcePath('node_modules', 'hono', 'package.json'),
  resourcePath('node_modules', 'zod', 'package.json'),
  resourcePath('node_modules', 'yauzl', 'package.json'),
  resourcePath('node_modules', '7zip-bin', 'package.json'),
  resourcePath('node_modules', '7zip-bin', 'index.js'),
  resourcePath('node_modules', '7zip-bin', platform === 'win32' ? 'win' : platform === 'darwin' ? 'mac' : 'linux', targetArch, platform === 'win32' ? '7za.exe' : '7za'),
  resourcePath('node_modules', 'tar', 'package.json'),
  resourcePath('node_modules', '@isaacs', 'fs-minipass', 'package.json'),
  resourcePath('node_modules', 'chownr', 'package.json'),
  resourcePath('node_modules', 'minizlib', 'package.json'),
  resourcePath('node_modules', 'pend', 'package.json'),
  resourcePath('node_modules', 'web-tree-sitter', 'package.json'),
  resourcePath('node_modules', 'web-tree-sitter', 'web-tree-sitter.js'),
  resourcePath('node_modules', 'web-tree-sitter', 'web-tree-sitter.wasm'),
  resourcePath('vendor', 'tree-sitter', 'manifest.json'),
  // Required even if missing from the source tree; runtime parity below verifies their SHA-256 digests.
  ...desktopWasmPaths.map(asset => resourcePath(asset)),
  resourcePath(desktopBackendAssetPath(platform)),
  ...(linuxRelease ? [
    resourcePath(SYSTEM_GIT_PROBE_BINARY_PATH), resourcePath(SYSTEM_GIT_PROBE_MANIFEST_PATH)
  ] : []),
  resourcePath('bin', 'rel-ai-mcp-http.js'),
  resourcePath('bin', 'relai-extension.js'),
  resourcePath('public', 'dashboard.js'),
  resourcePath('public', 'dashboard-app.js'),
  resourcePath('public', 'dashboard-react.js'),
  resourcePath('public', 'dashboard.css'),
  resourcePath('package.json'),
  resourcePath('src', 'tools', 'composition.js'),
  resourcePath('src', 'tools', 'compositionWorker.js'),
  resourcePath('node_modules', 'quickjs-emscripten-core', 'package.json'),
  resourcePath('node_modules', '@jitl', 'quickjs-ffi-types', 'package.json'),
  resourcePath('node_modules', '@jitl', 'quickjs-wasmfile-release-sync', 'dist', 'emscripten-module.wasm'),
  resourcePath('build-provenance.json'),
  resourcePath('CHANGELOG.md'),
  resourcePath('LICENSE'),
  resourcePath('NOTICE'),
  resourcePath('bin', 'tunnel-client', 'manifest.json'),
  tunnelClientRelativePath,
  resourcePath('bin', 'zoekt', 'manifest.json'),
  resourcePath('bin', 'zoekt', 'LICENSE'),
  zoektSearchRelativePath,
  zoektIndexRelativePath
];

for (const relativePath of requiredFiles) {
  const file = path.join(packageDirectory, relativePath);
  assert.ok(fs.existsSync(file), `Packaged application is missing: ${relativePath}`);
  assert.ok(fs.statSync(file).isFile(), `Packaged application entry is not a file: ${relativePath}`);
  assert.ok(fs.statSync(file).size > 0, `Packaged application file is empty: ${relativePath}`);
}
assertExecutable(path.join(packageDirectory, tunnelClientRelativePath), platform);
assertExecutable(path.join(packageDirectory, zoektSearchRelativePath), platform);
assertExecutable(path.join(packageDirectory, zoektIndexRelativePath), platform);
assertPackagedSevenZipExecutable(resourcesRoot, platform, targetArch);

assert.deepEqual(fs.readFileSync(path.join(resourcesRoot, 'app-icon.png')),
  fs.readFileSync(path.join(root, 'electron', 'build', 'icon.png')),
  'Packaged runtime icon must match the configured Electron icon.');
const asarPath = path.join(resourcesRoot, 'app.asar');
const asarEntries = new Set(listPackage(asarPath).map(entry => entry.replaceAll('\\', '/').replace(/^\//, '')));
const electronPackage = JSON.parse(fs.readFileSync(path.join(root, 'electron', 'package.json'), 'utf8'));
assertElectronRuntimeCoverage({ electronRoot: path.join(root, 'electron'), electronPackage, asarEntries, platform });
for (const relativePath of ['preload.cjs', 'chatgpt-goal-helper.js', 'startup-background.js', 'secure-tunnel-runtime.js', 'tunnel-credentials.js', 'service-process.js', 'service-process-client.js', 'runtime-log-snapshot.js', 'service-activity-projection.js', 'renderer/app.css', 'renderer/color-tokens.css', 'renderer/splash.html', 'renderer/wizard.html']) {
  assert.ok(asarEntries.has(relativePath), `Packaged ASAR is missing: ${relativePath}`);
}

const rootPackage = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
const parityOptions = { sourceRoot: root, resourcesRoot, rootPackage, electronPackage, platform,
  ...(platform === 'win32' ? { publicToolCatalog:true, windowsLocalMcpBearer:true, windowsRuntimeBuildStatus:true } : {}),
  ...(platform === 'linux' ? { publicToolCatalog:true, linuxLocalMcpBearer:true, linuxRuntimeBuildStatus:true } : {}) };
const systemGitProbeDirectory = path.posix.dirname(SYSTEM_GIT_PROBE_BINARY_PATH);
assert.ok(!fs.lstatSync(path.join(root, systemGitProbeDirectory), { throwIfNoEntry: false }),
  'The source bin tree must not contain generated Linux native resources.');
const runtimeParity = linuxRelease ? verifyLinuxReleaseRuntimeParity() : assertPackagedRuntimeParity(parityOptions);
const packagedBuildProvenance = normalizeBuildProvenance(JSON.parse(fs.readFileSync(path.join(resourcesRoot, 'build-provenance.json'), 'utf8')));
assert.ok(packagedBuildProvenance, 'Packaged build provenance must be valid.');
assert.equal(packagedBuildProvenance.version, rootPackage.version, 'Packaged build provenance has the wrong application version.');
assert.match(buildIdFromFingerprint(packagedBuildProvenance.sourceFingerprint), /^[a-f0-9]{12}$/, 'Packaged build provenance must provide a valid build ID.');
// Execute only the verified, target-native payload. A path-shaped selector
// is never an alias; this smoke cannot open the desktop or observe a real profile.
if (platform === process.platform && targetArch === process.arch) {
  const profile = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'relai-package-project-folder-')));
  try {
    const config = path.join(profile, 'config.json');
    fs.writeFileSync(config, JSON.stringify({ version:7, workspaces:{} }), { flag:'wx', mode:0o600 });
    const env = { HOME:profile, USERPROFILE:profile, REL_AI_MCP_CONFIG:config };
    if (process.platform === 'win32' && process.env.SystemRoot) env.SystemRoot = process.env.SystemRoot;
    const check = spawnSync(path.join(resourcesRoot, desktopBackendAssetPath(platform)),
      ['--desktop-open-project', 'not/an/alias'], { cwd:profile, env, encoding:'utf8', timeout:15000, maxBuffer:2048, windowsHide:true });
    assert.equal(check.status, 0, 'Packaged canonical desktop project command did not run.');
    assert.equal(check.stderr, '', 'Unexpected output from private desktop command.');
    assert.deepEqual(JSON.parse(check.stdout), { state:'notFound' }, 'Path input must not be opened as a project.');
    let loadUpdateState;
    if (platform === 'win32' || platform === 'linux') {
      // Import the audited ASAR check-time adapter with only its live dependencies.
      const checkAdapter = path.join(profile, 'packaged-update-check', 'app');
      fs.mkdirSync(checkAdapter, { recursive:true });
      const adapterRoot = path.dirname(checkAdapter);
      fs.writeFileSync(path.join(adapterRoot, 'package.json'), '{"type":"module"}', { flag:'wx' });
      const adapterSrc = path.join(adapterRoot, 'src');
      fs.mkdirSync(adapterSrc);
      fs.copyFileSync(path.join(resourcesRoot, 'src', 'runtimeLifecycle.js'),
        path.join(adapterSrc, 'runtimeLifecycle.js'), fs.constants.COPYFILE_EXCL);
      for (const entry of ['app-updater-state.js', 'app-updater-status.js', 'update-install-marker.js']) {
        const bytes = extractFile(asarPath, entry);
        assert.deepEqual(bytes, fs.readFileSync(path.join(root, 'electron', entry)));
        fs.writeFileSync(path.join(checkAdapter, entry), bytes, { flag:'wx' });
      }
      loadUpdateState = () => import(pathToFileURL(path.join(checkAdapter, 'app-updater-state.js')).href);
    }
    if (platform === 'win32') {
      // Exercise the exact ASAR adapter and the already-verified Windows
      // backend. No installer, updater network, or user profile is involved.
      for (const entry of ['main.js', 'desktop-host.js', 'build-provenance.js',
        'app-updater.js', 'app-updater-events.js', 'desktop-notifications.js', 'desktop-lifecycle.js',
        'diagnostic-files.js', 'ipc-security.js', 'ipc-handlers.js', 'ipc-handlers-dashboard.js']) {
        assert.deepEqual(extractFile(asarPath, entry), fs.readFileSync(path.join(root, 'electron', entry)));
      }
      const { verifyUpdateHandoff } = await import('../test/update-install-marker-race-unit.mjs');
      const unchanged = fs.readFileSync(config);
      await verifyUpdateHandoff(resourcesRoot, profile, loadUpdateState);
      const { verifyInstalledUpdaterVersionAdmission } = await import('../test/helpers/installed-updater-version.mjs');
      await verifyInstalledUpdaterVersionAdmission({ root, resourcesRoot, profile, asarPath, platform });
      await verifyDesktopBuildStatus(profile, packagedBuildProvenance);
      await verifyWindowsDiagnosticExport(profile);
      await verifyWindowsNotificationPreferences(profile);
      await verifyWindowsLifecycleState(profile);
      assert.deepEqual(fs.readFileSync(config), unchanged);
      console.log('RELAI_WINDOWS_UPDATE_HANDOFF=rust preparing stopping closing installing updated-launch terminal stale disposable-profile fresh-preflight');
    } else {
      if (platform === 'linux') {
        for (const entry of ['desktop-host.js', 'build-provenance.js', 'app-updater.js', 'app-updater-events.js']) {
          assert.deepEqual(extractFile(asarPath, entry), fs.readFileSync(path.join(root, 'electron', entry)));
        }
        const { verifyLinuxUpdateCheck } = await import('../test/update-install-marker-race-unit.mjs');
        const unchanged = fs.readFileSync(config);
        await verifyDesktopBuildStatus(profile, packagedBuildProvenance);
        await verifyLinuxUpdateCheck(resourcesRoot, profile, loadUpdateState);
        const { verifyInstalledUpdaterVersionAdmission } = await import('../test/helpers/installed-updater-version.mjs');
        await verifyInstalledUpdaterVersionAdmission({ root, resourcesRoot, profile, asarPath, platform });
        assert.deepEqual(fs.readFileSync(config), unchanged);
      }
      for (const verb of ['--desktop-update-handoff', '--desktop-build-status', '--desktop-export-diagnostics']) {
        const absent = spawnSync(path.join(resourcesRoot, desktopBackendAssetPath(platform)), [verb],
          { input:'{"op":"read"}', cwd:profile, env, encoding:'utf8', timeout:15000, maxBuffer:2048, windowsHide:true });
        assert.equal(absent.status, 1);
        assert.match(absent.stderr, /Usage: relai-mcp --stdio/);
        assert.equal(absent.stdout, '', 'Windows-only commands must not ship in other desktop payloads');
      }
    }
  } finally { fs.rmSync(profile, { recursive:true }); }
  if (platform === 'linux') {
    // Source dashboard/auth adapter against the exact verified package binary.
    // Only the test's private directory-handler association can receive the synthetic path.
    const probe = spawnSync(process.execPath, [path.join(root, 'test', 'desktop-project-folder-integration.mjs'),
      path.join(resourcesRoot, desktopBackendAssetPath(platform))], { encoding:'utf8', timeout:30000, maxBuffer:65536 });
    assert.equal(probe.status, 0, probe.stderr || probe.error?.message || 'Packaged project folder routing failed.');
  }
}

verifyBundleInventory(path.join(resourcesRoot, 'public'), JSON.parse(fs.readFileSync(path.join(resourcesRoot, 'public', BUNDLE_INVENTORY_NAME), 'utf8')));
const packagedPackage = JSON.parse(fs.readFileSync(path.join(resourcesRoot, 'package.json'), 'utf8')); 
assert.equal(packagedPackage.name, rootPackage.name, 'Packaged package metadata has the wrong product name.');
assert.equal(packagedPackage.version, rootPackage.version, 'Packaged package metadata has the wrong version.');
const rootOpenTelemetryDirectory = path.join(root, 'node_modules', '@opentelemetry');
const packagedOpenTelemetryDirectory = path.join(resourcesRoot, 'node_modules', '@opentelemetry');
const rootOpenTelemetryPackages = fs.readdirSync(rootOpenTelemetryDirectory, { withFileTypes: true })
  .filter(entry => entry.isDirectory())
  .map(entry => entry.name)
  .sort();
const packagedOpenTelemetryPackages = fs.readdirSync(packagedOpenTelemetryDirectory, { withFileTypes: true })
  .filter(entry => entry.isDirectory())
  .map(entry => entry.name)
  .sort();
assert.deepEqual(packagedOpenTelemetryPackages, rootOpenTelemetryPackages, 'Packaged application must include the complete OpenTelemetry runtime dependency scope.');
const packagedTreeSitterManifest = JSON.parse(fs.readFileSync(path.join(resourcesRoot, 'vendor', 'tree-sitter', 'manifest.json'), 'utf8')); 
assert.deepEqual(packagedTreeSitterManifest, sourceTreeSitterManifest, 'Packaged vendored Tree-sitter manifest must match the reviewed source manifest.');
for (const grammar of Object.values(sourceTreeSitterManifest.grammars || {})) {
  const sourceFile = path.join(root, 'vendor', 'tree-sitter', grammar.file);
  const packagedFile = path.join(resourcesRoot, 'vendor', 'tree-sitter', grammar.file);
  assert.ok(fs.existsSync(sourceFile), `Vendored Tree-sitter source grammar is missing: ${grammar.file}`);
  assert.ok(fs.existsSync(packagedFile), `Packaged vendored Tree-sitter grammar is missing: ${grammar.file}`);
  const sourceBytes = fs.readFileSync(sourceFile);
  const packagedBytes = fs.readFileSync(packagedFile);
  assert.equal(sourceBytes.length, Number(grammar.bytes), `Vendored Tree-sitter grammar size mismatch: ${grammar.file}`);
  assert.equal(packagedBytes.length, Number(grammar.bytes), `Packaged vendored Tree-sitter grammar size mismatch: ${grammar.file}`);
  assert.equal(crypto.createHash('sha256').update(sourceBytes).digest('hex'), grammar.sha256, `Vendored Tree-sitter grammar checksum mismatch: ${grammar.file}`);
  assert.equal(crypto.createHash('sha256').update(packagedBytes).digest('hex'), grammar.sha256, `Packaged vendored Tree-sitter grammar checksum mismatch: ${grammar.file}`);
}
const tunnelManifest = JSON.parse(fs.readFileSync(path.join(resourcesRoot, 'bin', 'tunnel-client', 'manifest.json'), 'utf8'));
assert.deepEqual(tunnelManifest, sourceTunnelManifest, 'Packaged OpenAI tunnel-client manifest must match the reviewed source manifest.');
assert.equal(tunnelManifest.releaseTag, `v${tunnelManifest.version}`, 'Packaged OpenAI tunnel-client release tag must match its version.');
assert.equal(tunnelManifest.distribution, 'full', 'Packaged OpenAI tunnel-client must use the reviewed full distribution.');
const tunnelPlatformSpec = tunnelManifest.platforms[platform];
const tunnelSpec = tunnelPlatformSpec?.architectures?.[targetArch] || tunnelPlatformSpec;
assert.ok(tunnelSpec, `Packaged OpenAI tunnel-client manifest does not support ${platform}/${targetArch}.`);
const packagedTunnelClientPath = path.join(packageDirectory, tunnelClientRelativePath);
const packagedTunnelClient = fs.readFileSync(packagedTunnelClientPath);
assert.equal(packagedTunnelClient.length, tunnelSpec.size, 'Packaged OpenAI tunnel-client size does not match the provenance manifest.');
assert.equal(crypto.createHash('sha256').update(packagedTunnelClient).digest('hex'), tunnelSpec.sha256, 'Packaged OpenAI tunnel-client SHA-256 does not match the provenance manifest.');
if (platform === process.platform && targetArch === normalizeElectronArch(process.arch)) {
  const versionCheck = spawnSync(packagedTunnelClientPath, ['--version'], { encoding: 'utf8', windowsHide: true, timeout: 15_000 });
  assert.equal(versionCheck.status, 0, `Packaged OpenAI tunnel-client --version must succeed: ${versionCheck.stderr || versionCheck.error?.message || ''}`);
  assert.match(`${versionCheck.stdout || ''}${versionCheck.stderr || ''}`, new RegExp(`(?:^|\\D)${tunnelManifest.version.replaceAll('.', '\\.')}\\b`), 'Packaged OpenAI tunnel-client must report the reviewed version.');
}
const packagedZoektManifest = JSON.parse(fs.readFileSync(path.join(resourcesRoot, 'bin', 'zoekt', 'manifest.json'), 'utf8')); 
assert.deepEqual(packagedZoektManifest, sourceZoektManifest, 'Packaged Zoekt provenance manifest must match the reviewed source manifest.');
for (const [key, relativePath] of [['search', zoektSearchRelativePath], ['index', zoektIndexRelativePath]]) {
  const artifact = sourceZoektSpec[key];
  const binaryPath = path.join(packageDirectory, relativePath);
  const bytes = fs.readFileSync(binaryPath);
  assert.equal(bytes.length, Number(artifact.size), `Packaged Zoekt ${key} size does not match provenance.`);
  assert.equal(crypto.createHash('sha256').update(bytes).digest('hex'), artifact.sha256, `Packaged Zoekt ${key} SHA-256 does not match provenance.`);
  if (platform === process.platform && targetArch === normalizeElectronArch(process.arch)) {
    const help = spawnSync(binaryPath, ['-h'], { encoding: 'utf8', windowsHide: true, timeout: 15_000 });
    assert.equal(help.status, 0, `Packaged Zoekt ${key} binary must execute successfully.`);
  }
}
const packagedTypeScript = collectFiles(path.join(resourcesRoot, 'node_modules')).filter(file => /\.(?:ts|cts|mts)$/i.test(file));
assert.deepEqual(packagedTypeScript, [], 'Packaged runtime dependencies must exclude TypeScript sources and non-runtime declarations.');

const forbiddenPackagedPaths = [
  resourcePath('bin', 'ngrok'),
  resourcePath('bin', 'tunnel-client', spec.tunnelClientDirectory, 'cloudflared'),
  resourcePath('bin', 'tunnel-client', spec.tunnelClientDirectory, 'cloudflared.exe'),
  resourcePath('gateway'),
  resourcePath('node_modules', 'wrangler'),
  resourcePath('node_modules', '@cloudflare'),
  resourcePath('node_modules', 'miniflare'),
  resourcePath('node_modules', '@computer-use', 'nut-js'),
  resourcePath('node_modules', '@computer-use', 'shared'),
  resourcePath('node_modules', '@jimp'),
  resourcePath('node_modules', 'jimp'),
  resourcePath('node_modules', 'file-type')
];
for (const relativePath of forbiddenPackagedPaths) {
  assert.equal(fs.existsSync(path.join(packageDirectory, relativePath)), false, `Packaged desktop must exclude obsolete or peer-only runtime path: ${relativePath}`);
}
const packagedFiles = collectFiles(packageDirectory);
for (const sensitiveName of ['privateJwk', 'recoverySecret']) {
  assert.equal(packagedFiles.some(file => file.toLowerCase().includes(sensitiveName.toLowerCase())), false, `Packaged desktop must not contain secret-state file names matching ${sensitiveName}.`);
}
assert.equal(fs.existsSync(path.join(resourcesRoot, '.env')), false, 'Runtime credentials must not be materialized in the packaged application.');

async function verifyDesktopBuildStatus(profile, provenance) {
  assert.equal(process.versions.electron, undefined);
  const previous = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
  const use = value => Object.defineProperty(process, 'resourcesPath', { value, configurable:true });
  const app = { isPackaged:true, getVersion:() => rootPackage.version };
  const expected = {
    state:'recorded', version:provenance.version, buildId:buildIdFromFingerprint(provenance.sourceFingerprint),
    builtAt:provenance.builtAt, sourceRevision:provenance.sourceRevision,
    sourceFingerprint:provenance.sourceFingerprint, sourceDirty:provenance.dirty
  };
  const unavailable = { state:'unavailable' };
  const windows = platform === 'win32';
  const backend = desktopBackendAssetPath(platform);
  const executable = path.join(resourcesRoot, backend);
  const receipt = path.join(resourcesRoot, 'build-provenance.json');
  const original = fs.readFileSync(receipt);
  try {
    use(resourcesRoot);
    // Run the byte-verified ASAR adapter from a directory with no legacy reader.
    const adapter = path.join(profile, 'packaged-build-provenance.mjs');
    fs.writeFileSync(adapter, extractFile(asarPath, 'build-provenance.js'), { flag:'wx' });
    const { readBuildStatus } = await import(pathToFileURL(adapter).href);
    const recorded = readBuildStatus({ app });
    assert.deepEqual(recorded, expected, 'Packaged Rust status must match independently verified provenance.');
    assert.ok(Object.isFrozen(recorded));
    assert.deepEqual(readBuildStatus({ app:{ ...app, getVersion:() => 'other' } }), unavailable);
    assert.deepEqual(readBuildStatus({ app:{ isPackaged:false } }), { state:'development' });
    const command = windows ? ['--desktop-build-status'] : ['--desktop-window-session', 'build-status'];
    const direct = (cwd, ...args) => spawnSync(executable, [...command, ...args], {
      cwd, env:windows ? { SystemRoot:process.env.SystemRoot } : {}, encoding:'utf8',
      timeout:15000, maxBuffer:2048, windowsHide:true
    });
    const cwd = windows ? profile : resourcesRoot;
    const native = direct(cwd);
    assert.equal(native.status, 0);
    assert.equal(native.stderr, '');
    assert.deepEqual(JSON.parse(native.stdout), expected, 'The installed executable must select its own provenance.');
    const runtimeOwner = path.join(resourcesRoot, 'src', 'runtimeBuildIdentity.js');
    const { runtimeBuildIdentity } = await import(pathToFileURL(runtimeOwner).href);
    const identity = runtimeBuildIdentity('packaged-build-identity');
    assert.ok(Number.isFinite(Date.parse(identity.startedAt)));
    assert.deepEqual(identity, { state:recorded.state, buildId:recorded.buildId,
      sourceRevision:recorded.sourceRevision, dirty:recorded.sourceDirty,
      sourceFingerprint:recorded.sourceFingerprint, builtAt:recorded.builtAt, startedAt:identity.startedAt,
      schemaDigest:'packaged-build-identity', provenanceSchemaVersion:1 });
    assert.equal(runtimeBuildIdentity('different'), identity, 'The launched runtime must retain its first identity.');
    if (!windows) {
      const wrongRoot = direct(profile);
      assert.equal(wrongRoot.status, 1);
      assert.equal(wrongRoot.stdout, '');
      assert.match(wrongRoot.stderr, /Desktop build status unavailable/);
    }
    const extra = direct(cwd, receipt);
    assert.equal(extra.status, 1);
    if (windows) assert.match(extra.stderr, /Usage: relai-mcp --stdio/);
    assert.equal(extra.stdout, '');

    // Withhold only in a disposable copy: a valid document must not
    // activate the old JS reader, even when given a second resource root.
    const detached = path.join(profile, 'Detached Package', 'resources');
    const binary = path.join(detached, backend);
    const file = path.join(detached, 'build-provenance.json');
    fs.mkdirSync(path.dirname(binary), { recursive:true });
    fs.writeFileSync(file, original, { flag:'wx' });
    use(detached);
    assert.deepEqual(readBuildStatus({ app, resourcesPath:resourcesRoot }), unavailable);
    const detachedSrc = path.join(detached, 'src');
    fs.mkdirSync(detachedSrc);
    fs.copyFileSync(runtimeOwner, path.join(detachedSrc, 'runtimeBuildIdentity.js'));
    fs.copyFileSync(path.join(resourcesRoot, 'src', 'packageMetadata.js'), path.join(detachedSrc, 'packageMetadata.js'));
    fs.copyFileSync(path.join(resourcesRoot, 'package.json'), path.join(detached, 'package.json'));
    const detachedOwner = await import(pathToFileURL(path.join(detachedSrc, 'runtimeBuildIdentity.js')).href);
    const unavailableRuntime = detachedOwner.runtimeBuildIdentity('packaged-build-identity');
    assert.deepEqual(unavailableRuntime, { state:'unavailable', buildId:null, sourceRevision:null, dirty:null,
      sourceFingerprint:null, builtAt:null, startedAt:unavailableRuntime.startedAt,
      schemaDigest:'packaged-build-identity', provenanceSchemaVersion:null },
    'A valid legacy document cannot replace unavailable Rust.');
    if (!windows) {
      // Even a second real resources directory with valid proof cannot
      // select the installed backend's receipt.
      assert.equal(direct(detached).status, 1);
    }
    fs.copyFileSync(executable, binary, fs.constants.COPYFILE_EXCL);
    assert.ok(fs.readFileSync(binary).equals(fs.readFileSync(executable)), 'Detached desktop backend differs.');
    assert.deepEqual(readBuildStatus({ app }), expected);
    const link = path.join(profile, 'duplicate.json');
    fs.linkSync(file, link);
    assert.deepEqual(readBuildStatus({ app }), unavailable);
    fs.unlinkSync(link);
    if (!windows) {
      fs.renameSync(file, link);
      fs.symlinkSync(link, file);
      assert.deepEqual(readBuildStatus({ app }), unavailable);
      fs.unlinkSync(file);
      fs.renameSync(link, file);
      assert.deepEqual(readBuildStatus({ app }), expected);
    }
    for (const bad of ['{', JSON.stringify({ ...provenance, version:'other' }), Buffer.concat([original, Buffer.alloc(4096, 32)])]) {
      fs.writeFileSync(file, bad);
      assert.deepEqual(readBuildStatus({ app }), unavailable);
    }
    fs.unlinkSync(file);
    assert.deepEqual(readBuildStatus({ app }), unavailable);
    use(resourcesRoot);
    assert.deepEqual(readBuildStatus({ app }), expected);
    assert.deepEqual(fs.readFileSync(receipt), original);
    const platformName = windows ? 'WINDOWS' : 'LINUX';
    console.log('RELAI_' + platformName + '_BUILD_STATUS=rust verified-package version-bound fixed-input owner-withheld no-fallback restored');
    console.log('RELAI_' + platformName + '_RUNTIME_BUILD_IDENTITY=rust cached owner-withheld no-fallback node-provenance-absent');
  } finally {
    if (previous) Object.defineProperty(process, 'resourcesPath', previous);
    else delete process.resourcesPath;
  }
}

async function verifyWindowsDiagnosticExport(profile) {
  // Existing dashboard-only contract and exact ASAR sources; no user profile,
  // external service, live crash dump or raw diagnostic input is involved.
  const previous = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
  const use = value => Object.defineProperty(process, 'resourcesPath', { value, configurable:true });
  const owner = path.join(profile, 'Diagnostic session Ω');
  const directory = path.join(owner, 'diagnostics');
  const crashes = path.join(directory, 'crashes');
  fs.mkdirSync(crashes, { recursive:true });
  const dump = path.join(crashes, 'fixture.dmp');
  fs.writeFileSync(dump, 'synthetic', { flag:'wx' });
  const metadata = [{ name:'fixture.dmp', bytes:9, modifiedAt:fs.statSync(dump).mtime.toISOString() }];
  try {
    use(resourcesRoot);
    const { createDiagnosticFiles, fileTimestamp } = await import('../electron/diagnostic-files.js');
    const { registerDiagnosticsIpc } = await import('../electron/ipc-handlers-dashboard.js');
    const { createContractIpcRegistrar } = await import('../electron/ipc-security.js');
    const { DESKTOP_IPC, DESKTOP_IPC_INPUT_CONTRACT } =
      await import(pathToFileURL(path.join(resourcesRoot, 'src/contracts/desktop.ts')));
    const app = { isPackaged:true, getPath(key) {
      assert.ok(key === 'userData' || key === 'crashDumps');
      return key === 'userData' ? owner : crashes;
    } };
    const files = createDiagnosticFiles({ app, shell:{ openPath:() => assert.fail('No shell launch') } });
    const handlers = new Map(), dashboard = {};
    const ipc = createContractIpcRegistrar({
      ipcMain:{ handle:(key, fn) => handlers.set(key, fn), on:() => assert.fail('Unexpected listener') },
      BrowserWindow:{ fromWebContents:sender => sender.window }, windowGetters:{ dashboard:() => dashboard },
      contract:DESKTOP_IPC_INPUT_CONTRACT
    });
    registerDiagnosticsIpc({ ipc, channels:DESKTOP_IPC, exportDiagnosticState:files.exportReport });
    const invoke = handlers.get('desktop:diagnostics:export');
    const send = report => invoke({ sender:{ window:dashboard } }, report);
    assert.throws(() => invoke({ sender:{ window:{} } }, {}), /not available to this renderer/);
    assert.deepEqual(fs.readdirSync(directory), ['crashes']);
    const report = { token:'fixture secret', nested:{ password:'fixture pass', visible:'Ω' },
      path:'../not-a-selector', desktopCrashDumps:['forged'] };
    const expected = { token:'[redacted]', nested:{ password:'[redacted]', visible:'Ω' },
      path:'../not-a-selector', desktopCrashDumps:metadata };
    const saved = await send(report);
    const text = fs.readFileSync(saved.path, 'utf8');
    const { exportedAt } = JSON.parse(text);
    const filename = 'relai-diagnostic-state-' + fileTimestamp(new Date(exportedAt)) + '.json';
    assert.deepEqual(saved, { ok:true, directory, path:path.join(directory, filename), filename });
    assert.equal(text, JSON.stringify({ schemaVersion:1, exportedAt, report:expected }, null, 2));
    assert.equal(fs.existsSync(path.join(owner, 'not-a-selector')), false);
    assert.equal(fs.readFileSync(dump, 'utf8'), 'synthetic');

    // The sanitized input fits in the pipe; only the native envelope exceeds
    // two MiB. Neither this nor a missing owner may change a previous export.
    const edge = { pad:'' };
    for (let i = 0; i < 521; i++) edge['sample' + i] = 'x'.repeat(4000);
    const padding = 2 * 1024 * 1024 - Buffer.byteLength(JSON.stringify({ ...edge, desktopCrashDumps:metadata }, null, 2));
    assert.ok(padding >= 0 && padding <= 4000);
    edge.pad = 'x'.repeat(padding);
    await assert.rejects(send(edge), /exceeds the 2 MiB safety limit/);
    use(path.join(profile, 'missing-export-backend'));
    await assert.rejects(send(report), /Desktop diagnostic export unavailable/);
    assert.deepEqual(fs.readdirSync(directory).sort(), ['crashes', filename]);
    assert.equal(fs.readFileSync(saved.path, 'utf8'), text);

    const rejected = path.join(profile, 'linked-session');
    const outside = path.join(profile, 'untouched');
    fs.mkdirSync(rejected); fs.mkdirSync(outside);
    fs.symlinkSync(outside, path.join(rejected, 'diagnostics'), 'junction');
    const binary = path.join(resourcesRoot, desktopBackendAssetPath('win32'));
    for (const args of [[], [outside]]) {
      const denied = spawnSync(binary, ['--desktop-export-diagnostics', ...args], {
        cwd:args.length ? owner : rejected, env:{ SystemRoot:process.env.SystemRoot }, windowsHide:true,
        input:JSON.stringify(expected, null, 2), encoding:'utf8', timeout:10000, maxBuffer:2048
      });
      assert.equal(denied.status, 1);
      assert.equal(denied.stdout, '');
      assert.match(denied.stderr, args.length ? /Usage: relai-mcp --stdio/ : /Desktop diagnostic export unavailable/);
    }
    assert.deepEqual(fs.readdirSync(outside), []);
    assert.equal(fs.readFileSync(saved.path, 'utf8'), text);
    use(resourcesRoot);
    assert.equal((await send(report)).ok, true);
    console.log('RELAI_WINDOWS_DIAGNOSTIC_EXPORT=rust dashboard-only redacted metadata-only bounded fixed-target no-junction owner-withheld restored');
  } finally {
    if (previous) Object.defineProperty(process, 'resourcesPath', previous);
    else delete process.resourcesPath;
  }
}

async function verifyWindowsNotificationPreferences(profile) {
  const previous = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
  const use = value => Object.defineProperty(process, 'resourcesPath', { value, configurable:true });
  const dir = path.join(profile, 'Notification controls Ω');
  fs.mkdirSync(dir);
  const file = path.join(dir, 'desktop-notifications.json');
  const backup = file + '.bak';
  const app = { isPackaged:true, getPath(key) { assert.equal(key, 'userData'); return dir; } };
  const logs = [];
  try {
    use(resourcesRoot);
    const { createDesktopNotifications, DEFAULT_NOTIFICATION_PREFERENCES:defaults } =
      await import('../electron/desktop-notifications.js');
    const { registerDesktopSettingsIpc } = await import('../electron/ipc-handlers-dashboard.js');
    const { createContractIpcRegistrar } = await import('../electron/ipc-security.js');
    const { DESKTOP_IPC:channels, DESKTOP_IPC_INPUT_CONTRACT:contract } =
      await import(pathToFileURL(path.join(resourcesRoot, 'src/contracts/desktop.ts')));
    const dashboard = {};
    const sender = { sender:{ window:dashboard } };
    const open = () => {
      const settings = createDesktopNotifications({ app, isReady:() => false,
        onLog:(line, meta) => logs.push({ line, meta }) });
      const handlers = new Map();
      const ipc = createContractIpcRegistrar({
        ipcMain:{ handle:(key, fn) => handlers.set(key, fn), on:() => assert.fail('Unexpected listener') },
        BrowserWindow:{ fromWebContents:contents => contents.window }, windowGetters:{ dashboard:() => dashboard },
        contract
      });
      registerDesktopSettingsIpc({ ipc, channels, getNotificationPreferences:settings.getPreferences,
        updateNotificationPreferences:settings.updatePreferences, setNotificationsEnabled:settings.setEnabled });
      return { read:handlers.get(channels.DESKTOP_NOTIFICATION_PREFERENCES_GET),
        save:handlers.get(channels.DESKTOP_NOTIFICATION_PREFERENCES_SET),
        master:handlers.get(channels.DESKTOP_NOTIFICATIONS_SET) };
    };
    const first = open();
    assert.deepEqual(first.read(sender), { ok:true, preferences:defaults });
    for (const fn of Object.values(first)) {
      assert.throws(() => fn({ sender:{ window:{} } }, {}), /not available to this renderer/);
    }
    assert.deepEqual(fs.readdirSync(dir), []);
    const muted = { ...defaults, enabled:false, connectionStatus:false, ignoredUpdateVersion:'1.4.0' };
    assert.deepEqual(first.save(sender, { enabled:false, errors:'yes', connectionStatus:false,
      ignoredUpdateVersion:' 1.4.0  ', path:'../not-a-selector' }), { ok:true, preferences:muted });
    const expected = JSON.stringify(muted, null, 2) + '\n';
    assert.equal(fs.readFileSync(file, 'utf8'), expected);
    assert.equal(fs.existsSync(path.join(profile, 'not-a-selector')), false);
    const second = open();
    assert.deepEqual(second.read(sender).preferences, muted);
    assert.deepEqual(second.master(sender, true), { ok:true, enabled:true });
    assert.deepEqual(second.read(sender).preferences, { ...muted, enabled:true });
    assert.equal(fs.readFileSync(backup, 'utf8'), expected);
    assert.deepEqual(logs, []);
    fs.writeFileSync(file, '{');
    const recovered = open();
    assert.deepEqual(recovered.read(sender).preferences, muted);
    assert.equal(fs.readFileSync(file, 'utf8'), expected);
    assert.equal(logs.length, 1);
    assert.equal(logs[0].meta.reason, 'malformed_json');
    assert.equal(logs[0].meta.level, 'warning');
    const linked = path.join(profile, 'second-link');
    fs.linkSync(backup, linked);
    assert.equal(recovered.save(sender, { enabled:true }).ok, false);
    assert.equal(fs.readFileSync(linked, 'utf8'), expected);
    fs.unlinkSync(linked);
    const exe = path.join(resourcesRoot, desktopBackendAssetPath('win32'));
    for (const input of [{ op:'read', path:'../config.json' }, { op:'show' }]) {
      const denied = spawnSync(exe, ['--desktop-window-session', 'notification-preferences'], {
        input:JSON.stringify(input), cwd:dir, encoding:'utf8', timeout:10000, windowsHide:true,
        env:{ SystemRoot:process.env.SystemRoot }, maxBuffer:2048
      });
      assert.equal(denied.status, 1);
      assert.equal(denied.stdout, '');
      assert.match(denied.stderr, /Desktop notification preferences unavailable/);
    }
    use(path.join(profile, 'withheld-preference-owner'));
    const outage = open();
    assert.deepEqual(outage.read(sender).preferences, { ...defaults, enabled:false });
    assert.equal(outage.save(sender, { enabled:true }).ok, false, 'never save an invented default snapshot');
    assert.match(logs.at(-2).line, /could not be read/);
    const denied = recovered.save(sender, { enabled:true });
    assert.equal(denied.ok, false);
    assert.deepEqual(denied.preferences, muted);
    assert.equal(logs.at(-1).meta.code, 'notification_preferences_save_failed');
    assert.throws(() => recovered.master(sender, true), /could not be saved/);
    assert.deepEqual(recovered.read(sender).preferences, muted);
    assert.equal(fs.readFileSync(file, 'utf8'), expected);
    assert.equal(fs.readFileSync(backup, 'utf8'), expected);
    use(resourcesRoot);
    assert.deepEqual(outage.read(sender).preferences, muted, 'the existing session can rehydrate after owner recovery');
    assert.deepEqual(open().read(sender).preferences, muted);
    assert.deepEqual(fs.readdirSync(dir).sort(), ['desktop-notifications.json', 'desktop-notifications.json.bak']);
    // A malformed pair is the documented default policy, not an owner outage.
    fs.writeFileSync(file, '{');
    fs.writeFileSync(backup, '[');
    assert.deepEqual(open().read(sender).preferences, defaults);
    assert.equal(fs.readFileSync(file, 'utf8'), '{');
    assert.equal(fs.readFileSync(backup, 'utf8'), '[');
    console.log('RELAI_WINDOWS_NOTIFICATION_PREFERENCES=rust dashboard-only muted atomic-backup recovered owner-withheld no-fallback restored');
  } finally {
    if (previous) Object.defineProperty(process, 'resourcesPath', previous);
    else delete process.resourcesPath;
  }
}

async function verifyWindowsLifecycleState(profile) {
  const previous = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
  const use = value => Object.defineProperty(process, 'resourcesPath', { value, configurable:true });
  const dir = path.join(profile, 'Launch recovery Ω');
  fs.mkdirSync(dir);
  const file = path.join(dir, 'desktop-lifecycle.json'), backup = file + '.bak';
  const read = () => JSON.parse(fs.readFileSync(file, 'utf8'));
  const release = 'release-manifest.json';
  const bytes = fs.readFileSync(path.join(resourcesRoot, release));
  assert.deepEqual(bytes, fs.readFileSync(path.join(root, release)));
  const manifest = JSON.parse(bytes);
  const revision = [manifest.protocolVersion, manifest.toolSurfaceVersion, manifest.toolCount,
    manifest.manifestHash, manifest.schemaVersion].join(':');
  const app = {
    isPackaged:true, getPath(key) { assert.equal(key, 'userData'); return dir; },
    getVersion:() => manifest.applicationVersion, getLoginItemSettings:() => ({ openAtLogin:false }),
    setLoginItemSettings:() => assert.fail('Never change login settings')
  };
  const messages = [];
  try {
    use(resourcesRoot);
    // Execute the real ASAR adapter without the retired JS state module.
    // The ordinary ASAR inventory check already enforces its absence.
    const adapter = path.join(profile, 'packaged-desktop-lifecycle.mjs');
    fs.writeFileSync(adapter, extractFile(asarPath, 'desktop-lifecycle.js'), { flag:'wx', mode:0o600 });
    const { createDesktopLifecycleManager } = await import(pathToFileURL(adapter).href);
    const session = () => createDesktopLifecycleManager({
      app, env:{}, argv:[], now:() => '2026-07-25T08:00:00.123Z',
      onLog:(line, meta) => messages.push({ line, meta })
    });
    const first = await session();
    assert.equal((await first.start()).firstLaunch, true);
    const launched = read();
    assert.equal(launched.running, true);
    assert.equal(launched.launchCount, 1);
    assert.equal(launched.version, app.getVersion());
    assert.equal(launched.connectorRevision, revision);
    assert.equal(launched.pendingConnectorRefreshRevision, '');
    assert.match(launched.launchId, /^[a-f0-9-]{36}$/);
    assert.equal(fs.existsSync(backup), false);
    assert.deepEqual(messages.filter(entry => entry.meta.level === 'warning'), []);
    const [theme, pulse, closed] = await Promise.all([
      first.setPreferences({ themePreference:'dark', autoDownloadUpdates:false }),
      first.setPreferences({ pulseEnabled:false }), first.markCleanShutdown()
    ]);
    assert.ok(theme.ok && pulse.ok);
    const clean = read();
    assert.deepEqual(clean, { ...launched, running:false, lastCleanExitAt:closed.lastCleanExitAt,
      themePreference:'dark', pulseEnabled:false, autoDownloadUpdates:false });
    const saved = Buffer.from(JSON.stringify(clean, null, 2) + '\n');
    assert.deepEqual(fs.readFileSync(file), saved);
    assert.deepEqual(JSON.parse(fs.readFileSync(backup,'utf8')), { ...clean, running:true, lastCleanExitAt:'' });
    assert.equal((await first.resumeAfterShutdown()).launchCount, 1);
    assert.equal(read().running, true);
    assert.deepEqual(fs.readFileSync(backup), saved);
    // The installed identity remains untouched. Simulate only the durable
    // pre-upgrade state, including an unchanged app version.
    fs.writeFileSync(file, JSON.stringify({ ...read(), connectorRevision:'prior' }));
    const second = await session();
    const restarted = await second.start();
    assert.equal(restarted.recoveredAfterUncleanShutdown, true);
    assert.equal(restarted.pendingConnectorRefreshRevision, revision);
    assert.equal(restarted.launchCount, 2);
    assert.equal(restarted.themePreference, 'dark');
    const before = fs.readFileSync(file), beforeBackup = fs.readFileSync(backup);
    // Negative controls use copies in this disposable fixture, never modify
    // the app under verification. A failed identity read must not consume
    // the notice or restore/replace either state file.
    const exe = path.join(resourcesRoot, desktopBackendAssetPath('win32'));
    const detached = path.join(profile, 'Detached connector', 'resources');
    const copied = path.join(detached, desktopBackendAssetPath('win32'));
    fs.mkdirSync(path.dirname(copied), { recursive:true });
    fs.copyFileSync(exe, copied);
    assert.deepEqual(fs.readFileSync(copied), fs.readFileSync(exe));
    use(detached);
    const detachedRelease = path.join(detached, release);
    for (const change of [null, { applicationVersion:'0.0.1' }, { manifestHash:'changed' }]) {
      if (change) fs.writeFileSync(detachedRelease, JSON.stringify({ ...manifest, ...change }, null, 2) + '\n');
      await assert.rejects(async () => (await session()).start(), { code:'lifecycle_state_failed' });
      assert.equal((await second.acknowledgeConnectorRefresh()).ok, false);
      assert.equal(second.getStatus().pendingConnectorRefreshRevision, revision);
      assert.deepEqual(fs.readFileSync(file), before);
      assert.deepEqual(fs.readFileSync(backup), beforeBackup);
    }
    fs.writeFileSync(detachedRelease, bytes);
    const restored = spawnSync(copied, ['--desktop-window-session', 'lifecycle-state'], {
      input:'{"op":"read"}', cwd:dir, encoding:'utf8', timeout:10000, windowsHide:true,
      env:{ SystemRoot:process.env.SystemRoot }, maxBuffer:32 * 1024
    });
    assert.equal(restored.status, 0);
    assert.equal(restored.stderr, '');
    const receipt = JSON.parse(restored.stdout);
    assert.equal(receipt.connectorRevision, revision);
    assert.equal(receipt.state.firstLaunch, false);
    assert.equal(receipt.state.updated, false);
    assert.equal(receipt.state.recoveredAfterUncleanShutdown, true);
    assert.equal(receipt.state.pendingConnectorRefreshRevision, revision);
    assert.equal(Object.hasOwn(receipt.state, 'running'), false);
    assert.equal(Object.hasOwn(receipt.state, 'connectorRevision'), false);
    assert.deepEqual(fs.readFileSync(file), before);
    assert.deepEqual(fs.readFileSync(backup), beforeBackup);
    use(path.join(profile, 'withheld-lifecycle-owner'));
    await assert.rejects(async () => (await session()).start(), { code:'lifecycle_state_failed' });
    assert.equal((await second.acknowledgeConnectorRefresh()).ok, false);
    assert.equal(second.getStatus().connectorRefreshRequired, true);
    assert.equal((await second.setPreferences({ pulseEnabled:true })).ok, false);
    assert.equal(second.getStatus().pulseEnabled, false);
    await assert.rejects(second.markCleanShutdown(), /clean shutdown state could not be saved/);
    assert.equal(messages.at(-1).meta.code, 'lifecycle_state_failed');
    assert.equal(messages.at(-1).meta.level, 'warning');
    assert.deepEqual(fs.readFileSync(file), before);
    assert.deepEqual(fs.readFileSync(backup), beforeBackup);

    use(resourcesRoot);
    assert.equal((await second.acknowledgeConnectorRefresh()).ok, true);
    const link = path.join(profile, 'retained-lifecycle-backup');
    fs.linkSync(backup, link);
    assert.equal((await second.setKeepAwake(true)).ok, false);
    assert.equal(second.getStatus().keepAwake, false);
    assert.deepEqual(fs.readFileSync(link), before);
    fs.unlinkSync(link);
    await second.markCleanShutdown();
    assert.equal(read().running, false);
    assert.equal(read().pendingConnectorRefreshRevision, '');

    // An older release lacked pendingConnectorRefreshRevision; retain this
    // distinction after recovery instead of defaulting to an acknowledged value.
    const legacy = read();
    delete legacy.pendingConnectorRefreshRevision;
    fs.writeFileSync(backup, JSON.stringify(legacy, null, 2) + '\n');
    fs.writeFileSync(file, '{');
    const third = await session();
    const migrated = await third.start();
    assert.equal(migrated.launchCount, 3);
    assert.equal(migrated.recoveredAfterUncleanShutdown, false);
    assert.equal(migrated.connectorRefreshRequired, true);
    assert.deepEqual(JSON.parse(fs.readFileSync(backup, 'utf8')), legacy);
    await third.markCleanShutdown();

    // The notice must survive a normal close until it is acknowledged.
    const pending = await session();
    const cleanRestart = await pending.start();
    assert.equal(cleanRestart.connectorRefreshRequired, true);
    assert.equal(cleanRestart.recoveredAfterUncleanShutdown, false);
    assert.equal((await pending.acknowledgeConnectorRefresh()).ok, true);
    await pending.markCleanShutdown();
    const acknowledged = await session();
    assert.equal((await acknowledged.start()).connectorRefreshRequired, false);
    await acknowledged.markCleanShutdown();

    // Only the disposable *previous* state changes. A version transition
    // from a pre-revision installation is an update, not a crash.
    const prior = { ...read(), version:'0.20.7', running:true };
    delete prior.connectorRevision;
    fs.writeFileSync(file, JSON.stringify(prior));
    const upgrade = await session();
    const updated = await upgrade.start();
    assert.equal(updated.firstLaunch, false);
    assert.equal(updated.updated, true);
    assert.equal(updated.previousVersion, prior.version);
    assert.equal(updated.recoveredAfterUncleanShutdown, false);
    assert.equal(updated.pendingConnectorRefreshRevision, revision);
    assert.equal(updated.launchCount, 6);
    await upgrade.markCleanShutdown();
    const final = fs.readFileSync(file);
    for (const request of [{ op:'read', path:'../config.json' }, { op:'login' },
      { op:'save', state:{ ...read(), connectorRevision:'incorrect' } },
      { op:'save', state:{ ...read(), launchAtLogin:true } }]) {
      const denied = spawnSync(exe, ['--desktop-window-session', 'lifecycle-state'], {
        input:JSON.stringify(request), cwd:dir, encoding:'utf8', timeout:10000, windowsHide:true,
        env:{ SystemRoot:process.env.SystemRoot }, maxBuffer:2048
      });
      assert.equal(denied.status, 1);
      assert.equal(denied.stdout, '');
      assert.match(denied.stderr, /Desktop lifecycle state unavailable/);
    }
    assert.deepEqual(fs.readFileSync(file), final);
    assert.deepEqual(fs.readdirSync(dir).sort(), ['desktop-lifecycle.json', 'desktop-lifecycle.json.bak']);
    console.log('RELAI_WINDOWS_STARTUP_RECOVERY=rust fresh unclean clean upgrade migration pending acknowledged owner-withheld no-fallback restored');
    console.log('RELAI_WINDOWS_CONNECTOR_REVISION=rust packaged-manifest exact-version notice migration missing changed no-fallback restored');
    console.log('RELAI_WINDOWS_LIFECYCLE_STATE=rust serialized launch shutdown resume rollback recovered no-login owner-withheld no-fallback restored');
  } finally {
    if (previous) Object.defineProperty(process, 'resourcesPath', previous);
    else delete process.resourcesPath;
  }
}

function verifyLinuxReleaseRuntimeParity() {
  // Rebuild from the same checkout with the pinned offline toolchain; never trust the packaged manifest alone.
  const systemGitProbeSource = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-verify-system-git-'));
  try {
    const receipt = buildSystemGitProbe({ rootDir: root, outputRoot: systemGitProbeSource });
    verifySystemGitProbe(resourcesRoot, receipt);
    return assertPackagedRuntimeParity({ ...parityOptions, systemGitProbeSource });
  } finally {
    fs.rmSync(systemGitProbeSource, { recursive: true, force: true });
  }
}

function collectFiles(directory) {
  const files = [];
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const target = path.join(directory, entry.name);
    if (entry.isDirectory()) files.push(...collectFiles(target));
    else if (entry.isFile()) files.push(path.relative(packageDirectory, target).replaceAll('\\', '/'));
  }
  return files;
}

function valueAfter(args, name, fallback) {
  const index = args.indexOf(name);
  if (index < 0) return fallback;
  const value = args[index + 1];
  if (!value || value.startsWith('--')) throw new Error(`${name} requires a value.`);
  return value;
}

function assertExecutable(file, targetPlatform) {
  if (targetPlatform === 'win32') return;
  assert.notEqual(fs.statSync(file).mode & 0o111, 0, `${targetPlatform} packaged executable lacks execute permissions: ${file}`);
}

console.log(`Packaged ${platform} application layout verified for v${packagedPackage.version}: ${requiredFiles.length} required files are present; ${runtimeParity.reduce((total, entry) => total + entry.files, 0)} runtime files match their source SHA-256.`);

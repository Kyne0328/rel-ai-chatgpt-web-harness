import { createHash } from 'node:crypto';
import { createWriteStream, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync } from 'node:fs';
import { mkdtemp, rename, rm, mkdir, cp, chmod, unlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const scriptRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const manifestPath = join(scriptRoot, 'vendor', 'node-runtime', 'manifest.json');

function fail(message) {
  throw new Error(`[node-runtime] ${message}`);
}

function readManifest() {
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  if (manifest.schemaVersion !== 1 || typeof manifest.nodeVersion !== 'string' || !manifest.targets) {
    fail('invalid pinned runtime manifest');
  }
  return manifest;
}

function targetKey(platform, arch) {
  const key = `${platform}/${arch}`;
  if (!readManifest().targets[key]) fail(`unsupported Node runtime target ${key}`);
  return key;
}

function sha256(path) {
  return createHash('sha256').update(readFileSync(path)).digest('hex');
}

async function download(url, destination) {
  const response = await fetch(url, { redirect: 'error' });
  if (!response.ok || !response.body) fail(`pinned runtime download failed (${response.status}): ${url}`);
  await mkdir(dirname(destination), { recursive: true });
  const temporary = `${destination}.${process.pid}.part`;
  try {
    await pipeline(response.body, createWriteStream(temporary, { flags: 'wx' }));
    await rename(temporary, destination);
  } catch (error) {
    await rm(temporary, { force: true });
    throw error;
  }
}

function archivePath(platform, arch) {
  const target = readManifest().targets[targetKey(platform, arch)];
  return join(scriptRoot, 'vendor', 'node-runtime', 'archives', target.archive);
}

async function ensureArchive(platform, arch) {
  const manifest = readManifest();
  const target = manifest.targets[targetKey(platform, arch)];
  const archive = archivePath(platform, arch);
  if (!existsSync(archive)) {
    await download(`${manifest.releaseBaseUrl}${target.archive}`, archive);
  }
  const actual = sha256(archive);
  if (actual !== target.archiveSha256) {
    await rm(archive, { force: true });
    fail(`archive hash mismatch for ${target.archive}: expected ${target.archiveSha256}, got ${actual}`);
  }
  return { manifest, target, archive };
}

function extractArchive(archive, destination) {
  mkdirSync(destination, { recursive: true });
  if (archive.endsWith('.zip')) {
    if (process.platform === 'win32') {
      // The hosted Windows image provides tar.exe, but keep a PowerShell
      // fallback so staging does not depend on an ambient Unix unzip binary.
      try {
        execFileSync('tar.exe', ['-xf', archive, '-C', destination], { stdio: 'inherit' });
      } catch {
        execFileSync('powershell.exe', [
          '-NoLogo', '-NoProfile', '-NonInteractive', '-Command',
          '$ErrorActionPreference = "Stop"; Expand-Archive -LiteralPath $env:RELAI_NODE_ARCHIVE_PATH -DestinationPath $env:RELAI_NODE_DESTINATION_PATH -Force'
        ], {
          stdio: 'inherit',
          env: {
            ...process.env,
            RELAI_NODE_ARCHIVE_PATH: archive,
            RELAI_NODE_DESTINATION_PATH: destination
          }
        });
      }
    } else {
      execFileSync('unzip', ['-q', archive, '-d', destination], { stdio: 'inherit' });
    }
  } else {
    execFileSync('tar', ['-xf', archive, '-C', destination], { stdio: 'inherit' });
  }
}

async function stagePinnedNode(destination, platform, arch, { licenseDestination } = {}) {
  const { manifest, target, archive } = await ensureArchive(platform, arch);
  const temporary = await mkdtemp(join(tmpdir(), 'relai-node-runtime-'));
  try {
    extractArchive(archive, temporary);
    const extracted = join(temporary, target.nodePath);
    const license = join(temporary, target.licensePath);
    if (!existsSync(extracted) || !existsSync(license)) {
      fail(`pinned archive did not contain the expected Node files for ${platform}/${arch}`);
    }
    await mkdir(dirname(destination), { recursive: true });
    await cp(extracted, destination, { force: true });
    await chmod(destination, platform === 'win32' ? 0o644 : 0o755);
    if (licenseDestination) {
      await mkdir(dirname(licenseDestination), { recursive: true });
      await cp(license, licenseDestination, { force: true });
      await chmod(licenseDestination, 0o644);
    }
    return { nodeVersion: manifest.nodeVersion, archive: target.archive, archiveSha256: target.archiveSha256 };
  } finally {
    await rm(temporary, { recursive: true, force: true });
  }
}

function verifyStagedNode(path, platform, arch) {
  const { manifest, target, archive } = (() => {
    const m = readManifest();
    const t = m.targets[targetKey(platform, arch)];
    return { manifest: m, target: t, archive: archivePath(platform, arch) };
  })();
  if (!existsSync(path)) fail(`staged Node binary is missing: ${path}`);
  const bytes = readFileSync(path);
  if (bytes.length === 0 || bytes[0] === 0) {
    fail('staged Node binary is empty');
  }
  if (platform === 'win32' && (bytes[0] !== 0x4d || bytes[1] !== 0x5a)) {
    fail('staged Windows Node binary is not a PE executable');
  }
  if (existsSync(archive) && sha256(archive) !== target.archiveSha256) {
    fail(`cached Node archive hash changed for ${target.archive}`);
  }
  return { nodeVersion: manifest.nodeVersion, archive: target.archive, archiveSha256: target.archiveSha256 };
}

// These are runtime inputs to the locked TypeScript 7.0.2 language server,
// not project sources. Pin the exact Linux x64 set by hashing each sorted
// basename, NUL, lowercase file SHA-256, LF from the lock-verified tarball.
function linuxTypeScriptLibraries(provider) {
  const directory = join(provider, 'lib');
  if (!lstatSync(directory).isDirectory()) fail('invalid TypeScript library directory');
  const names = readdirSync(directory).filter(name => /^lib(?:\.[a-z0-9]+)*\.d\.ts$/.test(name)).sort();
  const digest = createHash('sha256');
  for (const name of names) {
    const file = join(directory, name);
    const info = lstatSync(file);
    if (!info.isFile() || (info.mode & 0o111)) fail('invalid TypeScript runtime library');
    digest.update(name + '\0' + sha256(file) + '\n');
  }
  if (digest.digest('hex') !== '695b1a050726102ebc57984bce1c132b8b970b9ddf78c4f670ba66a2a68f5981') {
    fail('Linux TypeScript runtime libraries do not match the locked provider');
  }
  return names;
}

function omittedPackageResource(path, { packageName, platform, arch } = {}) {
  const normalized = path.replaceAll('\\', '/');
  // The native HTTP service serves Monaco as browser data from min/vs.
  // Preserve that tree and the package notices, not alternative build trees.
  if (packageName === 'monaco-editor') {
    return /^node_modules\/monaco-editor\/(dev|esm)(\/|$)/.test(normalized);
  }
  if (packageName !== 'node-pty') return false;
  // Darwin native payloads are staged exclusively by the Rust receipt owner.
  if (platform === 'darwin') return /(^|\/)prebuilds(\/|$)/.test(normalized);
  const prebuildMarker = normalized.indexOf('prebuilds/');
  if (prebuildMarker < 0) return false;
  const prebuildPath = normalized.slice(prebuildMarker);
  const targetDirectory = platform === 'win32' ? `prebuilds/win32-${arch}` : null;
  // Match the target directory itself as well as its contents: the tree
  // walker checks directories before recursing. Linux ships its source build.
  return !targetDirectory ||
    (prebuildPath !== targetDirectory && !prebuildPath.startsWith(`${targetDirectory}/`));
}

// The locked dependency's entry uses these only when process.platform is
// win32. Keep the Linux wrapper, Unix JS, native addon and all package notices.
const DEB_WINDOWS_PTY_JS = new Map([
  ['lib/windowsTerminal.js', 'c3a65716f53fed0135a8a633373d5f9c2ab092544d651f27ef0a67096dd3bcd9'],
  ['lib/windowsPtyAgent.js', '8636d16b38266112204061a22b135734177c242837982fd3a4055be726efa64a']
]);

async function retireDebianNodePtyWindowsJs(destination, lock) {
  const key = 'node_modules/node-pty';
  const root = join(destination, key);
  const entry = lock.packages?.[key];
  const manifest = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
  if (entry?.version !== '1.1.0'
      || entry.integrity !== 'sha512-20JqtutY6JPXTUnL0ij1uad7Qe1baT46lyolh2sSENDd4sTzKZ4nmAFkeAARDKwmlLjPx6XKRlwRUxwjOy+lUg=='
      || manifest.name !== 'node-pty' || manifest.version !== entry.version || manifest.main !== './lib/index.js'
      || sha256(join(root, manifest.main)) !== 'c1b82c92c4c63aaa8e8441fc5a291c4727cd3f3550666d2fec7250e0f6d4b173'
      || sha256(join(root, 'lib/unixTerminal.js')) !== 'a62e3a60c3bc1b0e7261f58284856df748dcee6761a2bc7a5a5ba98b22660473') {
    fail('the locked Linux node-pty import boundary changed');
  }
  const paths = [];
  for (const [relative, hash] of DEB_WINDOWS_PTY_JS) {
    const path = join(root, relative);
    if (!lstatSync(path).isFile() || sha256(path) !== hash) fail('unexpected Windows-only node-pty module');
    paths.push(path);
  }
  for (const path of paths) await unlink(path);
}

// Only the fully selected Linux Git admissions may drop this locked closure.
const RETIRED_GIT_ADMISSION = new Set([
  'simple-git', '@kwsites/file-exists', '@kwsites/promise-deferred',
  '@simple-git/args-pathspec', '@simple-git/argv-parser'
]);

function retiredGitAdmissionPath(path) {
  return [...RETIRED_GIT_ADMISSION].some(name => `/${path}/`.includes(`/node_modules/${name}/`));
}

function withoutLegacyGitAdmission(manifest, lock) {
  const packages = lock.packages;
  const roots = manifest.bundleDependencies;
  if (!Array.isArray(roots) || !roots.includes('simple-git')
      || manifest.dependencies?.['simple-git'] !== '^4.0.2'
      || packages?.['']?.dependencies?.['simple-git'] !== '^4.0.2'
      || packages['node_modules/simple-git']?.version !== '4.0.2') {
    fail('legacy Git admission root differs from the verified lock');
  }
  const retiredPaths = new Set([...RETIRED_GIT_ADMISSION].map(name => `node_modules/${name}`));
  for (const path of retiredPaths) {
    if (!packages[path]) fail('incomplete legacy Git admission closure');
  }
  for (const [path, item] of Object.entries(packages)) {
    if (retiredGitAdmissionPath(path) && !retiredPaths.has(path)) fail('unexpected nested legacy Git admission dependency');
    for (const field of ['dependencies','optionalDependencies','peerDependencies']) {
      for (const name of Object.keys(item[field] || {})) {
        if (RETIRED_GIT_ADMISSION.has(name) && !retiredPaths.has(path)
            && !(path === '' && field === 'dependencies' && name === 'simple-git')) {
          fail('another locked package requires the legacy Git admission dependency');
        }
      }
    }
  }
  for (const field of ['dependencies','optionalDependencies','peerDependencies','devDependencies']) {
    if (Object.keys(manifest[field] || {}).some(name => RETIRED_GIT_ADMISSION.has(name)
        && !(field === 'dependencies' && name === 'simple-git'))) {
      fail('unexpected manifest root needs legacy Git admission');
    }
  }
  if (roots.some(name => RETIRED_GIT_ADMISSION.has(name) && name !== 'simple-git')) {
    fail('unexpected bundled root needs legacy Git admission');
  }
  const dependencies = { ...manifest.dependencies };
  delete dependencies['simple-git'];
  return { ...manifest, dependencies, bundleDependencies: roots.filter(name => name !== 'simple-git') };
}

// The signed native Mac app has no Electron utility or IPC dispatcher.
// Remove its orphaned adapter, private registrations and unreachable clipboard bridge;
// ordinary HTTP still uses the underlying analytics, onboarding and task code.
async function retireMacElectronDesktopOperations(destination, rootDir) {
  const staged = ['src/core/desktop-operations.ts', 'src/core/index.ts', 'src/core/package.json', 'src/desktopManager.ts']
    .map(relative => {
      const path = join(destination, relative);
      const info = lstatSync(path);
      if (!info.isFile() || info.nlink !== 1 || (info.mode & 0o111) || info.size < 1 || info.size > 16 * 1024
          || realpathSync(path) !== path) {
        fail('expected ordinary Mac desktop adapter and registration inputs');
      }
      const bytes = readFileSync(path);
      if (bytes.length !== info.size || !bytes.equals(readFileSync(join(rootDir, relative)))) {
        fail('expected exact Mac desktop adapter and registration inputs');
      }
      return { path, bytes };
    });
  const [adapter, barrel, metadata, dispatcher] = staged;
  // Only Electron's service-process registers this bridge. Preserve the
  // existing null-bridge refusal after cancellation and Computer policy,
  // including all four non-clipboard calls, just like native Debian.
  if (createHash('sha256').update(dispatcher.bytes).digest('hex')
      !== '11191649582951b72f76bc12ac38edbde587886b19d8f03c2bab09a25c78e9fd') {
    fail('expected the stock desktop dispatcher before Mac bridge retirement');
  }
  const stock = dispatcher.bytes.toString('utf8');
  const nativeDispatcher = stock.slice(0, stock.indexOf('type NativeDesktopResult ='))
    .replace("import { assertDesktopClipboardSize } from './contracts/desktopValidation.js';\n", '')
    + stock.slice(stock.indexOf('async function runDesktopAction('), stock.indexOf('  const base ='))
      .replace('  const bridge = nativeDesktopBridge;\n', '')
      .replaceAll('context, bridge', 'context, null')
      .replace('if (!bridge) ', '')
    + '}\n\n' + stock.slice(stock.indexOf('function resolveDesktopPath('), stock.indexOf('function normalizeClipboardText('))
    + 'export { runDesktopAction };\n';
  const nativeBarrel = "export { createRelaiCoreRuntime } from './runtime.ts';\n"
    + "export type { CoreShutdownResult, RelaiCoreRuntime, RelaiCoreRuntimeOptions } from './runtime.ts';\n";
  const stockBarrel = barrel.bytes.toString('utf8');
  if (!stockBarrel.startsWith(nativeBarrel)
      || !/^export \{\n(?: {2}[A-Za-z][A-Za-z0-9]*,?\n)+\} from '\.\/desktop-operations\.ts';\n$/u
        .test(stockBarrel.slice(nativeBarrel.length))) {
    fail('expected only the stock Mac desktop adapter barrel export');
  }
  const info = JSON.parse(metadata.bytes.toString('utf8'));
  const options = info.exports;
  if (info.name !== '@rel-ai/core' || info.private !== true || info.type !== 'module'
      || !options || Object.keys(options).length !== 3 || options['.'] !== './index.ts'
      || options['./runtime'] !== './runtime.ts' || options['./desktop-operations'] !== './desktop-operations.ts') {
    fail('expected only the stock Mac desktop adapter package export');
  }
  delete options['./desktop-operations'];
  await writeFile(dispatcher.path, nativeDispatcher);
  await writeFile(barrel.path, nativeBarrel);
  await writeFile(metadata.path, JSON.stringify(info, null, 2) + '\n');
  await unlink(adapter.path);
}

// The standalone Node runtime has no Electron resourcesPath. Neither the
// signed Mac role nor the release DEB stages a build-provenance.json receipt.
async function retireNativeNodeBuildProvenance(destination, rootDir) {
  const identity = 'src/runtimeBuildIdentity.js';
  const legacy = 'src/buildProvenance.js';
  const owner = join(destination, identity);
  if (lstatSync(join(destination, 'build-provenance.json'), { throwIfNoEntry:false })) {
    fail('unexpected recorded build provenance in the native package');
  }
  for (const relative of [identity, legacy]) {
    const staged = join(destination, relative);
    const info = lstatSync(staged);
    if (!info.isFile() || info.nlink !== 1 || (info.mode & 0o111) || info.size < 1 || info.size > 32 * 1024
        || realpathSync(staged) !== staged
        || !readFileSync(staged).equals(readFileSync(join(rootDir, relative)))) {
      fail('expected the exact stock build identity inputs');
    }
  }
  let removed = 0;
  const selected = readFileSync(owner, 'utf8')
    .replace("import fs from 'node:fs';\n", '')
    .replace("import { normalizeBuildProvenance, readRepositoryBuildState } from './buildProvenance.js';\n", '')
    .replace("import { packageMetadata, packageRoot } from './packageMetadata.js';\n", '')
    .replace(/^\/\/ relai-package: legacy-build-(identity|comparison-setup|comparison) begin\n[\s\S]*?^\/\/ relai-package: legacy-build-\1 end\n/gmu, (_, role) => {
      removed += 1;
      return role === 'identity' ? 'const runtimeBuildIdentity = snapshotBuildIdentity(null, PROCESS_STARTED_AT);\n' : '';
    })
    .replace('cachedRepositoryBuildState, compareRuntimeBuildToRepository, createRuntimeBuildIdentityReader, runtimeBuildIdentity',
      'cachedRepositoryBuildState, runtimeBuildIdentity');
  if (removed !== 3 || !selected.includes('const runtimeBuildIdentity = snapshotBuildIdentity(null, PROCESS_STARTED_AT);')
      || /legacy-build-|buildProvenance\.js|build-provenance\.json|compareRuntimeBuildToRepository|createRuntimeBuildIdentityReader|node:fs/u.test(selected)) {
    fail('the native build identity still contains a legacy reader');
  }
  await writeFile(owner, selected);
  await unlink(join(destination, legacy));
}

// Native macOS keeps the shared TypeScript facade, but none of its Windows
// PowerShell implementations are reachable on Darwin.
const MAC_WINDOWS_COMPUTER_ONLY = Object.freeze([
  'src/computer/windows-app-capture.ps1',
  'src/computer/windows-app-targets.ps1',
  'src/computer/windows-graphics-capture.ps1',
  'src/computer/windows-uia-helper.ps1'
]);

async function retireMacWindowsComputerAssets(destination, rootDir) {
  const files = MAC_WINDOWS_COMPUTER_ONLY.map(relative => {
    const path = join(destination, relative);
    const info = lstatSync(path);
    if (!info.isFile() || info.nlink !== 1 || (info.mode & 0o111) || info.size < 1 || info.size > 32 * 1024
        || realpathSync(path) !== path) {
      fail('expected an ordinary Windows-only Computer input before native Mac staging');
    }
    const bytes = readFileSync(path);
    if (bytes.length !== info.size || !bytes.equals(readFileSync(join(rootDir, relative)))) {
      fail('expected exact Windows-only Computer inputs before native Mac staging');
    }
    return path;
  });
  for (const path of files) await unlink(path);
}

// Only the sealed Mac service omits these Windows executable inputs. The
// runtime JS, cross-platform receipt recovery, and all notices remain staged.
async function retireMacWindowsJobArtifacts(destination, rootDir) {
  const artifacts = [
    'src/windows-process-job-host.exe',
    'src/windows-process-job.ps1',
    'src/windows-process-job-host.cs',
    'src/windows-process-job-host.csproj',
    'src/windows-process-job-host.manifest.json',
  ].map(relative => {
    const path = join(destination, relative);
    const staged = lstatSync(path);
    if (!staged.isFile() || staged.nlink !== 1 || (staged.mode & 0o111)
        || staged.size < 1 || staged.size > 4 * 1024 * 1024 || realpathSync(path) !== path
        || !readFileSync(path).equals(readFileSync(join(rootDir, relative)))) {
      fail('expected exact staged Windows job inputs before Mac release omission');
    }
    return path;
  });
  for (const path of artifacts) await unlink(path);
}

const NATIVE_NODE_CONNECTOR_PUBLISH_MODULES = Object.freeze({
  'src/httpServer.ts': 3,
  'src/connectionProfile.js': 2
});

// The native desktop's Rust owner publishes the connector on first setup.
// Its listener still reads the saved profile and launch credential. Trim only
// the marked stock mutations and fail closed if that source boundary moves.
function trimNativeNodeConnectorPublish(relative, source) {
  if (!Object.hasOwn(NATIVE_NODE_CONNECTOR_PUBLISH_MODULES, relative)) {
    fail('unexpected native connector publisher module');
  }
  let count = 0;
  // Package and independent verification can use different Git line-ending
  // settings. Only the staged native copies use this canonical LF form.
  const selected = source.replaceAll('\r\n', '\n').replace(
    /^ *\/\/ relai-package: legacy-connection-publish begin\n[\s\S]*?^ *\/\/ relai-package: legacy-connection-publish end\n/gmu,
    () => { count += 1; return ''; }
  );
  if (count !== NATIVE_NODE_CONNECTOR_PUBLISH_MODULES[relative]
      || /legacy-connection-publish|writeConnectionProfile|writeLaunchEnv|clearConnectionState|const writeProfile\b/u.test(selected)) {
    fail('the native HTTP resources still contain a legacy connector writer or logout effect');
  }
  return selected;
}

// The signed native Mac launches the one-server CLI through its Rust service
// owner. Remove only Electron's alternate in-process listener, not the core.
function trimMacElectronHttpEntry(source) {
  const body = "function startHttpServer(options: HttpServerOptions = {}): RelaiHttpServer {\n"
    + "  return createHttpServer(options,false);\n"
    + "}\n\n";
  const exports = "export { resolveHttpRequestTimeoutMs, startHttpServer, startStandaloneHttpServer };\n";
  if (source.split(body).length !== 2 || source.split(exports).length !== 2) {
    fail('expected exact Electron HTTP entry and export before native Mac staging');
  }
  const selected = source.replace(body, '')
    .replace(exports, "export { resolveHttpRequestTimeoutMs, startStandaloneHttpServer };\n");
  if (/\bstartHttpServer\b/u.test(selected)) fail('the native Mac release retained the Electron HTTP listener');
  return selected;
}

const MAC_DASHBOARD_BOOTSTRAP_INPUTS = Object.freeze([
  ['src/http/auth.ts', 'de67c22dbf9ba34c0ec6cf0f643f1a96ad48d59f9aaabf0a1cb69f110e03f7bf'],
  ['src/http/dashboardSessions.ts', 'eccc1b68fae8a9027356280db1c952f2d5b739b56dafa2b652ed0205d816ebf4']
]);

function macStandaloneDashboardModules(auth, sessions) {
  if (![auth, sessions].every((bytes, index) =>
    createHash('sha256').update(bytes).digest('hex') === MAC_DASHBOARD_BOOTSTRAP_INPUTS[index][1])) {
    fail('expected the exact stock browser and dashboard bootstrap owners');
  }
  const authorization = auth.toString('utf8').replace(
    "  const bootstrap = parsed.searchParams.get('bootstrap');\n"
      + "  const queryToken = parsed.searchParams.get('token');\n"
      + "  const sessionId = bootstrap\n"
      + "    ? dashboardSessions.consumeDashboardBootstrap(bootstrap, options.token)\n"
      + "    : dashboardSessions.createDashboardSession(queryToken, options.token);\n",
    "  if (parsed.searchParams.get('bootstrap')) return false;\n"
      + "  const sessionId = dashboardSessions.createDashboardSession(parsed.searchParams.get('token'), options.token);\n"
  );
  const original = sessions.toString('utf8');
  const begin = original.indexOf('function createDashboardBootstrap(');
  const end = original.indexOf('function createDashboardSession(');
  if (begin < 0 || end <= begin) fail('missing stock one-time dashboard bootstrap');
  const state = (original.slice(0, begin) + original.slice(end))
    .replace('const BOOTSTRAP_TTL_MS = 60 * 1000;\n', '')
    .replace('const bootstraps = new LRUCache<string, SessionRecord>({ max: 512, ttl: BOOTSTRAP_TTL_MS });\n', '')
    .replace('  bootstraps.clear();\n', '')
    .replace('  consumeDashboardBootstrap,\n  createDashboardBootstrap,\n', '');
  if (/BOOTSTRAP_TTL_MS|bootstraps|(?:create|consume)DashboardBootstrap/u.test(authorization + state)) {
    fail('the native Mac release retained Electron dashboard bootstrap code');
  }
  return [authorization, state];
}

async function retireMacElectronDashboardBootstrap(destination, rootDir) {
  const staged = MAC_DASHBOARD_BOOTSTRAP_INPUTS.map(([relative]) => {
    const path = join(destination, relative);
    const meta = lstatSync(path);
    if (!meta.isFile() || meta.nlink !== 1 || (meta.mode & 0o111) || meta.size < 1 || meta.size > 4096
        || realpathSync(path) !== path) fail('expected an ordinary native Mac dashboard resource');
    const bytes = readFileSync(path);
    if (bytes.length !== meta.size || !bytes.equals(readFileSync(join(rootDir, relative)))) {
      fail('expected exact stock dashboard resources before native Mac staging');
    }
    return { path, bytes };
  });
  const reduced = macStandaloneDashboardModules(...staged.map(item => item.bytes));
  for (const [index, item] of staged.entries()) await writeFile(item.path, reduced[index]);
}

function darwinNodePtySpawnHelper(arch) {
  return `node_modules/node-pty/prebuilds/darwin-${arch}/spawn-helper`;
}

function sevenZipRuntimeDirectory(platform) {
  if (platform === 'win32') return 'win';
  if (platform === 'darwin') return 'mac';
  if (platform === 'linux') return 'linux';
  fail(`unsupported 7zip runtime platform ${platform}`);
}

export {
  archivePath,
  sevenZipRuntimeDirectory,
  darwinNodePtySpawnHelper,
  linuxTypeScriptLibraries,
  omittedPackageResource,
  retiredGitAdmissionPath,
  retireDebianNodePtyWindowsJs,
  retireMacElectronDashboardBootstrap,
  retireMacElectronDesktopOperations,
  retireNativeNodeBuildProvenance,
  retireMacWindowsComputerAssets,
  retireMacWindowsJobArtifacts,
  NATIVE_NODE_CONNECTOR_PUBLISH_MODULES,
  trimNativeNodeConnectorPublish,
  trimMacElectronHttpEntry,
  withoutLegacyGitAdmission,
  manifestPath,
  readManifest,
  stagePinnedNode,
  targetKey,
  verifyStagedNode
};

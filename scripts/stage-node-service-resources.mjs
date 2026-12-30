import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, readFileSync, readdirSync, realpathSync, statSync } from 'node:fs';
import { chmod, cp, mkdir, readFile, readdir, unlink, writeFile } from 'node:fs/promises';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  linuxTypeScriptLibraries, NATIVE_NODE_CONNECTOR_PUBLISH_MODULES, omittedPackageResource,
  retiredGitAdmissionPath, retireDebianNodePtyWindowsJs,
  retireMacElectronDashboardBootstrap, retireMacElectronDesktopOperations, retireNativeNodeBuildProvenance,
  retireMacWindowsComputerAssets, retireMacWindowsJobArtifacts, sevenZipRuntimeDirectory, stagePinnedNode,
  targetKey, trimMacElectronHttpEntry, trimNativeNodeConnectorPublish, withoutLegacyGitAdmission
} from './node-runtime-utils.mjs';
import { stageNativeWindowsLocalMcpBearer } from './packaged-local-mcp-bearer.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const manifest = JSON.parse(readFileSync(join(root, 'vendor/node-runtime/service-resources.json'), 'utf8'));

function fail(message) {
  throw new Error(`[service-resources] ${message}`);
}

function parseArgs() {
  const args = new Map();
  for (let i = 2; i < process.argv.length; i += 1) {
    const key = process.argv[i];
    if (!key.startsWith('--')) fail(`unexpected argument ${key}`);
    args.set(key.slice(2), process.argv[i + 1] ?? true);
    if (process.argv[i + 1] && !process.argv[i + 1].startsWith('--')) i += 1;
  }
  const platform = args.get('platform') || process.platform;
  const arch = args.get('arch') || (process.arch === 'arm64' ? 'arm64' : 'x64');
  targetKey(platform, arch);
  const destination = args.get('destination');
  if (!destination || typeof destination !== 'string') fail('use --destination <directory>');
  const dependencyProfile = args.get('dependency-profile');
  if (dependencyProfile !== undefined && (dependencyProfile !== 'deb-release-native-git'
      || platform !== 'linux' || arch !== 'x64')) fail('unsupported selected release dependency profile');
  return { platform, arch, destination: resolve(destination), retireGitAdmission: dependencyProfile !== undefined };
}

function sha256(path) {
  return createHash('sha256').update(readFileSync(path)).digest('hex');
}

function isSymlink(path) {
  try { return lstatSync(path).isSymbolicLink(); } catch { return false; }
}

function omitted(path, { omitTypes = true } = {}) {
  const normalized = path.replaceAll('\\', '/');
  return normalized.endsWith('.map') || (omitTypes && (normalized.endsWith('.ts') || normalized.endsWith('.cts') || normalized.endsWith('.mts'))) ||
    /(^|\/)\.?tests?(\/|$)/.test(normalized) || /(^|\/)\.bin(\/|$)/.test(normalized);
}

function omittedResource(path, options) {
  const normalized = path.replaceAll('\\', '/');
  return omitted(normalized, options) || manifest.omitResourcePaths.some(prefix =>
    normalized === prefix || normalized.startsWith(`${prefix}/`));
}

function targetNativePackage(name, platform, arch) {
  const platformName = platform === 'darwin' ? 'darwin' : platform;
  const archName = arch === 'x64' ? 'x64' : arch;
  if (name.startsWith('@computer-use/libnut-')) {
    return name.endsWith(`-${platformName}`);
  }
  if (name.startsWith('@img/sharp-') || name.startsWith('@img/sharp-libvips-')) {
    return name.includes(`-${platformName}-${archName}`);
  }
  return true;
}

async function copyFile(source, destination) {
  await mkdir(dirname(destination), { recursive: true });
  await cp(source, destination, { force: true });
  const mode = statSync(source).mode & 0o777;
  await chmod(destination, mode || 0o644);
}

async function copyTree(source, destination, {
  prefix = '',
  platform,
  arch,
  omitTypes = true,
  skipNestedModules = false,
  packageName = null
} = {}) {
  const info = lstatSync(source);
  if (info.isSymbolicLink()) fail(`symlink is not permitted in resource input: ${source}`);
  if (info.isFile()) {
    if (!omittedResource(prefix, { omitTypes })) await copyFile(source, destination);
    return;
  }
  if (!info.isDirectory()) fail(`special file is not permitted in resource input: ${source}`);
  await mkdir(destination, { recursive: true });
  for (const name of (await readdir(source)).sort()) {
    const childPrefix = prefix ? `${prefix}/${name}` : name;
    // A package's nested node_modules is not part of the package's own file
    // set. Copying it here would silently bypass the explicit dependency
    // closure below, including its lock/target-native filtering. Nested
    // packages are reached and staged separately through their manifests.
    if (skipNestedModules && name === 'node_modules') continue;
    if (omittedResource(childPrefix, { omitTypes }) ||
        omittedPackageResource(childPrefix, { packageName, platform, arch })) continue;
    const child = join(source, name);
    if (isSymlink(child)) {
      // npm uses .bin symlinks for command aliases. They are not needed by the
      // service and retaining them would make the installed resource tree
      // depend on a host workspace.
      if (childPrefix.includes('/.bin/') || childPrefix.startsWith('.bin/')) continue;
      fail(`symlink is not permitted in resource input: ${child}`);
    }
    await copyTree(child, join(destination, name), {
      prefix: childPrefix,
      platform,
      arch,
      omitTypes,
      skipNestedModules,
      packageName
    });
  }
}

function packageJson(path) {
  try { return JSON.parse(readFileSync(join(path, 'package.json'), 'utf8')); } catch { return null; }
}

function locatePackage(name, start) {
  let current = resolve(start);
  while (true) {
    const candidate = join(current, 'node_modules', name);
    if (existsSync(join(candidate, 'package.json'))) return candidate;
    const parent = dirname(current);
    if (parent === current) return null;
    current = parent;
  }
}

function packageRelativePath(path) {
  const value = relative(root, path).replaceAll(sep, '/');
  if (!value || value.startsWith('../')) fail(`dependency resolved outside repository: ${path}`);
  return value;
}

function dependencyNames(data) {
  return [
    ...Object.keys(data.dependencies || {}).map(name => ({ name, optional: false })),
    ...Object.keys(data.optionalDependencies || {}).map(name => ({ name, optional: true })),
    ...Object.keys(data.peerDependencies || {}).map(name => ({ name, optional: true }))
  ];
}

async function stageDependencies(destination, platform, arch, packageRoot, retireGitAdmission) {
  const sourceRoot = join(root, 'node_modules');
  if (!existsSync(sourceRoot)) fail('node_modules is absent; install the locked root dependencies before staging');
  const queue = dependencyNames(packageRoot).map(item => ({ ...item, start: root }));
  const visited = new Set();
  const copied = new Set();
  while (queue.length) {
    const item = queue.shift();
    const packagePath = locatePackage(item.name, item.start);
    if (!packagePath) {
      if (item.optional) continue;
      fail(`locked production dependency is not installed: ${item.name}`);
    }
    const packageManifest = packageJson(packagePath);
    if (!packageManifest || packageManifest.name === 'electron' || packageManifest.name?.startsWith('@electron/')) {
      fail(`forbidden Electron package resolved in production dependency closure: ${item.name}`);
    }
    if (!targetNativePackage(item.name, platform, arch)) continue;
    const logicalPath = packageRelativePath(packagePath);
    if (retireGitAdmission && retiredGitAdmissionPath(logicalPath)) fail('selected release retained legacy Git admission');
    const visitKey = `${logicalPath}:${packageManifest.version || ''}`;
    if (visited.has(visitKey)) continue;
    visited.add(visitKey);
    const destinationPath = join(destination, logicalPath);
    if (item.name === '7zip-bin') {
      const files = ['package.json', 'index.js', 'index.d.ts', 'LICENSE.txt', '7x.sh'];
      for (const file of files) {
        if (existsSync(join(packagePath, file))) await copyFile(join(packagePath, file), join(destinationPath, file));
      }
      const targetDir = sevenZipRuntimeDirectory(platform);
      const targetBinary = platform === 'win32' ? '7za.exe' : '7za';
      const targetBinaryPath = join(packagePath, targetDir, arch, targetBinary);
      if (!existsSync(targetBinaryPath)) fail(`target 7zip binary is missing: ${targetDir}/${arch}/${targetBinary}`);
      // On macOS the same Rust owner as the PTY pair copies the pinned
      // Mach-O executable before producing the sealed file inventory.
      if (platform !== 'darwin') await copyFile(targetBinaryPath, join(destinationPath, targetDir, arch, targetBinary));
    } else {
      await copyTree(packagePath, destinationPath, {
        prefix: logicalPath,
        platform,
        arch,
        skipNestedModules: true,
        packageName: item.name
      });
    }
    // Preserve only the native provider's pinned standard library inputs.
    // The normal type, test, source-map and nested-package exclusions stand.
    if (platform === 'linux' && arch === 'x64' && item.name === '@typescript/typescript-linux-x64'
        && logicalPath === 'node_modules/@typescript/typescript-linux-x64') {
      for (const name of linuxTypeScriptLibraries(packagePath)) {
        await copyFile(join(packagePath, 'lib', name), join(destinationPath, 'lib', name));
      }
    }
    if (copied.has(logicalPath)) continue;
    copied.add(logicalPath);
    for (const dependency of dependencyNames(packageManifest)) {
      queue.push({ ...dependency, start: packagePath });
    }
  }
}

async function listFiles(directory) {
  const result = [];
  async function walk(current) {
    for (const name of (await readdir(current)).sort()) {
      const path = join(current, name);
      const info = lstatSync(path);
      if (info.isSymbolicLink()) fail(`staged resource contains symlink: ${path}`);
      if (info.isDirectory()) await walk(path);
      else if (info.isFile()) result.push(relative(directory, path).replaceAll(sep, '/'));
      else fail(`staged resource contains special file: ${path}`);
    }
  }
  await walk(directory);
  return result;
}

function forbiddenImport(text) {
  return /(?:from\s*|require\s*\(|import\s*\()\s*["'](?:electron|@electron)(?:["'/])/.test(text);
}

async function scanForElectron(destination, files) {
  const offenders = [];
  for (const file of files) {
    // Playwright's in-process bundle contains an optional Electron protocol
    // surface even when only chromium is imported. The native service uses
    // chromium, and the separate Electron loader is excluded above. Keep the
    // upstream bundle intact rather than editing vendor code, but reject every
    // actual Electron package/import outside this known inert bundle.
    if (file === 'node_modules/playwright-core/lib/coreBundle.js') continue;
    if (!/\.(?:cjs|js|mjs|cts|mts|ts)$/.test(file) || file === 'package-lock.json' || omittedResource(file, { omitTypes: false })) continue;
    const text = await readFile(join(destination, file), 'utf8');
    if (forbiddenImport(text)) offenders.push(file);
  }
  if (offenders.length) fail(`Electron imports remain in staged service: ${offenders.join(', ')}`);
}

function nodePtyArtifact(platform, arch) {
  if (platform === 'linux') return 'node_modules/node-pty/build/Release/pty.node';
  if (platform !== 'win32') fail('unexpected legacy PTY target');
  return `node_modules/node-pty/prebuilds/win32-${arch}/pty.node`;
}

function verifyNativeDependencyPaths(files, platform, arch) {
  const artifact = nodePtyArtifact(platform, arch);
  if (!files.includes(artifact)) fail(`pinned node-pty native artifact is missing: ${artifact}`);
  const prebuilds = files.filter(file => file.startsWith('node_modules/node-pty/prebuilds/'));
  if (platform === 'linux' && prebuilds.length) fail('non-target node-pty prebuilds are present in the Linux closure');
  if (platform !== 'linux') {
    const targetPrefix = artifact.slice(0, artifact.lastIndexOf('/') + 1);
    if (prebuilds.some(file => !file.startsWith(targetPrefix))) fail('non-target node-pty prebuilds are present');
  }
}

// Called only by the existing same-ID macOS release-input role. Replace the
// pristine admission policy before the Electron scan and Rust receipt, never
// rewrite an inventory or supply a runtime switch to the installed service.
async function stageMacWorkspaceQueue(destination) {
  const { buildWorkspaceQueueWasm, workspaceQueueOwnerDeclaration, WORKSPACE_QUEUE_WASM_PATH } =
    await import('./build-work-history-wasm.mjs');
  const relativeOwner = 'src/workspaceQueueState.js';
  const owner = join(destination, relativeOwner);
  const info = lstatSync(owner);
  const asset = join(destination, WORKSPACE_QUEUE_WASM_PATH);
  if (!info.isFile() || info.nlink !== 1 || (info.mode & 0o111) || realpathSync(owner) !== owner ||
      sha256(owner) !== sha256(join(root, relativeOwner)) ||
      lstatSync(dirname(asset), { throwIfNoEntry: false })) {
    fail('expected only the pristine workspace scheduler before macOS release staging');
  }
  const built = buildWorkspaceQueueWasm({ outputRoot: destination });
  if (built.assetPath !== WORKSPACE_QUEUE_WASM_PATH || built.abiVersion !== 1 ||
      built.sha256 !== sha256(asset) || built.size !== lstatSync(asset).size) {
    fail('macOS workspace scheduler does not match its Rust build');
  }
  await writeFile(owner, workspaceQueueOwnerDeclaration(built.sha256));
}

// The existing desktop-runtime build supplies the import-free ABI 2 module.
// Bind the byte-identical staged copy before the Rust inventory and seal.
async function stageMacMutationHealth(destination) {
  const { DIAGNOSTICS_WASM_PATH, MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES, verifyDiagnosticsPresentationWasm } =
    await import('./build-work-history-wasm.mjs');
  const { MUTATION_HEALTH_OWNER, mutationHealthOwnerDeclaration } = await import('./packaged-mutation-health.mjs');
  const readOrdinary = (path, limit) => {
    const info = lstatSync(path);
    if (!info.isFile() || info.nlink !== 1 || (info.mode & 0o111) || info.size < 1 || info.size > limit
        || realpathSync(path) !== path) fail('unexpected macOS mutation health resource');
    const bytes = readFileSync(path);
    if (bytes.length !== info.size) fail('macOS mutation health resource changed during staging');
    return bytes;
  };
  const owner = join(destination, MUTATION_HEALTH_OWNER);
  const asset = join(destination, DIAGNOSTICS_WASM_PATH);
  if (!readOrdinary(owner, 16 * 1024).equals(readOrdinary(join(root, MUTATION_HEALTH_OWNER), 16 * 1024))
      || readdirSync(dirname(asset)).join('\n') !== 'project.wasm') {
    fail('expected the stock mutation health classifier and a sole diagnostics asset before macOS release staging');
  }
  const bytes = readOrdinary(asset, MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES);
  if (!bytes.equals(readOrdinary(join(root, DIAGNOSTICS_WASM_PATH), MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES))) {
    fail('staged macOS mutation health asset differs from the desktop-runtime build');
  }
  const receipt = verifyDiagnosticsPresentationWasm(bytes);
  if (receipt.assetPath !== DIAGNOSTICS_WASM_PATH || receipt.abiVersion !== 2 || receipt.size !== bytes.length) {
    fail('macOS mutation health owner requires the verified diagnostics ABI 2');
  }
  await writeFile(owner, mutationHealthOwnerDeclaration(receipt.sha256, 'macos-native'), { mode:0o644 });
}

async function retireMacNodeLocalSetup(destination) {
  // The sealed CLI does not import the stock initializer or the npm-only
  // registration/adapter. Do not drop localSetupClaim.js: stateDatabase.ts
  // imports it through the ordinary HTTP runtime even on macOS.
  const owners = ['src/localSetup.js', 'src/localSetupOwner.js', 'src/mcp/installedPlainLocalSetup.js'];
  const entry = join(destination, manifest.serviceEntry);
  const source = readFileSync(join(root, manifest.serviceEntry));
  if (!readFileSync(entry).equals(source) || !owners.every(relative =>
    readFileSync(join(destination, relative)).equals(readFileSync(join(root, relative))))) {
    fail('expected the exact stock HTTP CLI and local bootstrap modules before macOS release staging');
  }
  let count = 0;
  const selected = source.toString('utf8').replace(
    /^ *\/\/ relai-package: legacy-local-setup begin\n[\s\S]*?^ *\/\/ relai-package: legacy-local-setup end\n/gmu,
    () => { count += 1; return ''; }
  );
  if (count !== 3
      || /legacy-local-setup|initializeLocal|initializePlainLocalHttpSetup|--initialize-local|--fresh-work-writer|localSetup(?:Owner)?\.js|installedPlainLocalSetup\.js/u.test(selected)) {
    fail('the macOS HTTP CLI still contains a legacy local bootstrap route');
  }
  // The ordinary native app commits its own profile before creating this
  // listener. Other package roles still need their original bootstrap modules.
  await writeFile(entry, selected);
  for (const relative of owners) await unlink(join(destination, relative));
}

async function retireNativeNodeConnectorPublish(destination, { trimElectronHttpEntry = false } = {}) {
  const selected = [];
  for (const relative of Object.keys(NATIVE_NODE_CONNECTOR_PUBLISH_MODULES)) {
    const staged = join(destination, relative);
    const source = readFileSync(join(root, relative));
    if (!readFileSync(staged).equals(source)) fail('expected the exact stock connector publisher before native release staging');
    const bytes = trimNativeNodeConnectorPublish(relative, source.toString('utf8'));
    selected.push([staged, trimElectronHttpEntry && relative === 'src/httpServer.ts' ? trimMacElectronHttpEntry(bytes) : bytes]);
  }
  for (const [staged, bytes] of selected) await writeFile(staged, bytes);
}

async function main() {
  const { platform, arch, destination, retireGitAdmission } = parseArgs();
  const sourcePackage = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
  const selectedDebianLock = retireGitAdmission
    ? JSON.parse(readFileSync(join(root, manifest.dependencyLock), 'utf8')) : null;
  const packageRoot = selectedDebianLock
    ? withoutLegacyGitAdmission(sourcePackage, selectedDebianLock) : sourcePackage;
  if (existsSync(destination) && readdirSync(destination).length) fail(`destination must be absent or empty: ${destination}`);
  await mkdir(destination, { recursive: true, ...(platform === 'darwin' && { mode: 0o700 }) });
  // Keep the manifest's cross-platform logical path while preserving the
  // native Windows executable suffix in the installed tree.  The desktop
  // runtime owns resources/node-runtime/node.exe, never a PATH lookup.
  const nodeExecutable = platform === 'win32' ? `${manifest.nodeExecutable}.exe` : manifest.nodeExecutable;
  const node = join(destination, nodeExecutable);
  const nodeReceipt = await stagePinnedNode(node, platform, arch, {
    licenseDestination: join(destination, manifest.nodeLicense)
  });
  for (const file of manifest.topLevelFiles) {
    const source = join(root, file);
    if (!existsSync(source)) fail(`required service file is missing: ${file}`);
    if (retireGitAdmission && file === 'package.json') {
      await writeFile(join(destination, file), `${JSON.stringify(packageRoot, null, 2)}\n`, { flag:'wx', mode:0o644 });
    } else await copyFile(source, join(destination, file));
  }
  const serviceSource = join(root, manifest.serviceEntry);
  await copyFile(serviceSource, join(destination, manifest.serviceEntry));
  for (const directory of manifest.topLevelDirectories) {
    const source = join(root, directory);
    if (!existsSync(source)) fail(`required service directory is missing: ${directory}`);
    await copyTree(source, join(destination, directory), { platform, arch, omitTypes: false });
  }
  const treeSource = join(root, manifest.vendorTreeSitter.source);
  for (const file of [manifest.vendorTreeSitter.include[0]]) {
    await copyFile(join(treeSource, file), join(destination, manifest.vendorTreeSitter.source, file));
  }
  for (const file of (await listFiles(treeSource)).filter(item => item.endsWith('.wasm'))) {
    await copyFile(join(treeSource, file), join(destination, manifest.vendorTreeSitter.source, file));
  }
  await stageDependencies(destination, platform, arch, packageRoot, retireGitAdmission);
  if (selectedDebianLock) {
    await retireDebianNodePtyWindowsJs(destination, selectedDebianLock);
    // Only the ordinary DEB selects this profile, not AppImage or candidate.
    await retireNativeNodeBuildProvenance(destination, root);
  }
  if (platform === 'linux') {
    // Dashboard extension installs cannot chmod a read-only AppImage or
    // a root-owned DEB. Prepare only the staged helper before the receipt.
    const { preparePackagedSevenZipExecutable } = await import('./packaged-seven-zip.mjs');
    preparePackagedSevenZipExecutable(destination, platform, arch);
  }
  // Both native Windows packages consume this Windows-only service stage.
  // The Electron and npm packages do not use it.
  if (platform === 'win32') {
    await retireNativeNodeConnectorPublish(destination);
    stageNativeWindowsLocalMcpBearer(destination, {rootDir:root});
  }
  if (platform === 'darwin' && process.env.RELAI_BUILD_MACOS_RELEASE_INPUT === '1') {
    await stageMacWorkspaceQueue(destination);
    await stageMacMutationHealth(destination);
    await retireMacNodeLocalSetup(destination);
    await retireNativeNodeConnectorPublish(destination, { trimElectronHttpEntry: true });
    // The native WebView uses the embedded dashboard, not Electron's
    // one-time URL bootstrap. Keep standalone browser token and cookies.
    await retireMacElectronDashboardBootstrap(destination, root);
    await retireMacWindowsJobArtifacts(destination, root);
    const { LOCAL_MCP_BEARER_WASM_PATH, PUBLIC_TOOL_CATALOG_WASM_PATH } =
      await import('./build-work-history-wasm.mjs');
    const { stageConfiguredLocalBearer } = await import('./packaged-local-mcp-bearer.mjs');
    const { stagePublicToolCatalog, stageDashboardToolCatalog } = await import('./packaged-public-tool-catalog.mjs');
    if (lstatSync(dirname(join(destination, LOCAL_MCP_BEARER_WASM_PATH)), { throwIfNoEntry: false })) {
      fail('expected no prebuilt local MCP bearer owner before macOS release staging');
    }
    if (lstatSync(dirname(join(destination, PUBLIC_TOOL_CATALOG_WASM_PATH)), { throwIfNoEntry: false })) {
      fail('expected no prebuilt public tool catalog before macOS release staging');
    }
    stageConfiguredLocalBearer(destination, { rootDir: root });
    stagePublicToolCatalog(destination, { rootDir: root });
    stageDashboardToolCatalog(destination, { rootDir: root });
    // Native Settings uses desktop_git_status. The old Node bridge is only
    // imported by packaged Linux Electron, never by the standalone service.
    await unlink(join(destination, 'src/core/desktopGitVersionProbe.js'));
    // Native Projects reads file access and opens its configured folder via
    // embedded Rust. Only the Electron utility imports this adapter.
    await unlink(join(destination, 'src/http/desktop-project-rust-bridge.js'));
    // Only the Electron main process registers channels from this registry.
    await unlink(join(destination, 'src/contracts/desktop.ts'));
    await retireMacElectronDesktopOperations(destination, root);
    await retireNativeNodeBuildProvenance(destination, root);
    await retireMacWindowsComputerAssets(destination, root);
  }
  const files = await listFiles(destination);
  await scanForElectron(destination, files);
  for (const file of files) {
    if (manifest.forbiddenResourcePaths.some(forbidden => file === forbidden || file.startsWith(`${forbidden}/`))) {
      fail(`forbidden resource path is present: ${file}`);
    }
    if (manifest.omitResourcePaths.some(omittedPath => file === omittedPath || file.startsWith(`${omittedPath}/`))) {
      fail(`omitted resource path is present: ${file}`);
    }
  }
  if (platform === 'darwin') {
    // Keep the generic locked download, dependency closure and Electron scan.
    // The Mac owner adds the pinned PTY pair and 7za, then publishes the receipt.
    execFileSync('cargo', [
      '+1.95.0', 'run', '--quiet', '--release', '--locked', '--offline',
      '--manifest-path', join(root, 'crates/relai-appimage-feed/Cargo.toml'), '--',
      '--mac-service-stage', destination, arch
    ], { cwd: root, stdio: ['ignore', 'inherit', 'inherit'] });
    return;
  }
  verifyNativeDependencyPaths(files, platform, arch);
  const nativePtyPath = nodePtyArtifact(platform, arch);
  const lockPath = join(destination, manifest.dependencyLock);
  const receipt = {
    schemaVersion: 1,
    packageIdentity: manifest.packageIdentity,
    platform,
    arch,
    node: { path: nodeExecutable, license: manifest.nodeLicense, version: nodeReceipt.nodeVersion, archive: nodeReceipt.archive, archiveSha256: nodeReceipt.archiveSha256 },
    serviceEntry: manifest.serviceEntry,
    dependencyLock: { path: manifest.dependencyLock, sha256: sha256(lockPath) },
    sourceManifestSha256: sha256(join(root, 'vendor/node-runtime/service-resources.json')),
    electronImports: [],
    nativeDependencies: [{
      package: 'node-pty',
      path: nativePtyPath,
      bytes: statSync(join(destination, nativePtyPath)).size,
      sha256: sha256(join(destination, nativePtyPath))
    }],
    files: files.filter(file => file !== 'relai-service-runtime.json').map(file => ({
      path: file,
      bytes: statSync(join(destination, file)).size,
      sha256: sha256(join(destination, file)),
      executable: Boolean(statSync(join(destination, file)).mode & 0o111)
    }))
  };
  await writeFile(join(destination, 'relai-service-runtime.json'), `${JSON.stringify(receipt, null, 2)}\n`, 'utf8');
  console.log(`RELAI_NODE_SERVICE_STAGED platform=${platform} arch=${arch} files=${receipt.files.length} bytes=${receipt.files.reduce((sum, item) => sum + item.bytes, 0)}`);
}

await main();

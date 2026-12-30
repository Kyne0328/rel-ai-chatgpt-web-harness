import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { SYSTEM_GIT_PROBE_BINARY_PATH, SYSTEM_GIT_PROBE_MANIFEST_PATH } from './build-system-git-probe.mjs';
import { LOCAL_MCP_BEARER_OWNER, verifyLinuxDesktopLocalMcpBearer, verifyPackagedWindowsLocalMcpBearer } from './packaged-local-mcp-bearer.mjs';
import {
  PUBLIC_TOOL_CATALOG_COMPACTOR, PUBLIC_TOOL_CATALOG_OWNER, verifyPackagedPublicToolCatalog
} from './packaged-public-tool-catalog.mjs';
import { WINDOWS_RUNTIME_BUILD_IDENTITY, WINDOWS_RUNTIME_BUILD_STATUS_HTTP, WINDOWS_RETIRED_BUILD_PROVENANCE,
  verifyLinuxRuntimeBuildStatus, verifyWindowsRuntimeBuildStatus } from './packaged-windows-runtime-build-status.mjs';
import { WINDOWS_UPDATER_VERSION_ASAR_FILES } from './packaged-windows-updater-version.mjs';

// These package roots are authoring/type surfaces, not Electron runtime trees.
const NON_ELECTRON_ROOTS = new Set(['examples', 'types']);
const PLATFORM_KEYS = { win32: 'win', linux: 'linux', darwin: 'mac' };

function relativeRoot(value) {
  assert.equal(typeof value, 'string', 'Package file roots must be strings.');
  const relative = value.replace(/\/$/, '');
  assert.ok(relative && !relative.includes('\\') && !path.posix.isAbsolute(relative)
    && !/[:*?![\]{}]/.test(relative) && relative.split('/').every(part => part && part !== '.' && part !== '..'),
  `Package file root must be a literal contained path: ${value}`);
  return relative;
}

function declaredDirectories(sourceRoot, rootPackage) {
  assert.ok(Array.isArray(rootPackage.files), 'Root package must declare its runtime file roots.');
  return rootPackage.files.map(value => ({ value, relative: relativeRoot(value) }))
    .filter(({ value, relative }) => value.endsWith('/') || fs.statSync(path.join(sourceRoot, relative), { throwIfNoEntry: false })?.isDirectory())
    .map(({ relative }) => relative);
}

function assertRuntimeResourceMappings({ sourceRoot, rootPackage, electronPackage, platform }) {
  const platformKey = PLATFORM_KEYS[platform];
  assert.ok(platformKey, `Unsupported runtime parity platform: ${platform}`);
  const common = electronPackage.build?.extraResources || [];
  const platformResources = electronPackage.build?.[platformKey]?.extraResources || [];
  const resources = [...common, ...platformResources];
  for (const resource of resources) relativeRoot(resource.to);
  const declared = declaredDirectories(sourceRoot, rootPackage);
  assert.equal(new Set(declared).size, declared.length, 'Root package must not declare duplicate runtime roots.');
  const mappings = [];
  for (const relative of declared) {
    const matches = common.filter(item => item.from === `../${relative}` && item.to === relative);
    if (NON_ELECTRON_ROOTS.has(relative)) {
      assert.equal(resources.some(item => item.from === `../${relative}` || item.to === relative
        || String(item.to || '').startsWith(`${relative}/`)), false,
      `Non-Electron package root must stay explicitly excluded: ${relative}`);
      continue;
    }
    assert.equal(matches.length, 1, `Declared runtime root needs exactly one Electron mapping: ${relative}`);
    const resource = matches[0];
    // Vendored grammar assets retain their existing manifest-driven selection and validation.
    const filter = relative === 'vendor/tree-sitter' ? ['manifest.json', '**/*.wasm'] : ['**/*'];
    assert.deepEqual(resource.filter, filter, `Electron runtime root must use its complete-tree contract: ${relative}`);
    mappings.push({ relative, resource, filter, additions: [] });
  }

  const bin = mappings.find(mapping => mapping.relative === 'bin');
  if (bin) {
    for (const [name, filter] of [
      ['tunnel-client', ['manifest.json', `${platform}/**`]],
      ['zoekt', ['manifest.json', 'LICENSE', `${platform}/**`]]
    ]) {
      const matches = platformResources.filter(item => item.from === `../vendor/${name}` && item.to === `bin/${name}`);
      assert.equal(matches.length, 1, `Packaged bin requires exactly one declared vendor mapping: ${name}`);
      assert.deepEqual(matches[0].filter, filter, `Unexpected vendor packaging filter: ${name}`);
      bin.additions.push({ relative: `vendor/${name}`, resource: matches[0], filter });
    }
  }

  // No other resource may inject files into a verified tree.
  for (const mapping of mappings) {
    const allowed = new Set([mapping.resource, ...mapping.additions.map(addition => addition.resource)]);
    for (const resource of resources) {
      if (resource.to === mapping.relative || resource.to.startsWith(`${mapping.relative}/`)
        || mapping.relative.startsWith(`${resource.to}/`)) {
        assert.ok(allowed.has(resource), `Unreviewed resource overlaps runtime root ${mapping.relative}: ${resource.to}`);
      }
    }
  }
  return mappings;
}

function collectTree(directory, prefix = '') {
  assert.ok(fs.lstatSync(directory).isDirectory(), `Runtime tree is not a directory: ${directory}`);
  const files = [];
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const relative = prefix ? `${prefix}/${entry.name}` : entry.name;
    const target = path.join(directory, entry.name);
    assert.ok(!entry.isSymbolicLink(), `Runtime tree must not contain symbolic links: ${target}`);
    if (entry.isDirectory()) files.push(...collectTree(target, relative));
    else {
      assert.ok(entry.isFile(), `Runtime tree entry must be a regular file: ${target}`);
      files.push(relative);
    }
  }
  return files.sort();
}

function selectedFiles(directory, filter) {
  if (filter.length === 1 && filter[0] === '**/*') return collectTree(directory);
  return collectTree(directory).filter(file => filter.some(pattern => path.matchesGlob(file, pattern)));
}

function containedDirectory(root, relative) {
  let directory = path.resolve(root);
  const rootEntry = fs.lstatSync(directory);
  assert.ok(!rootEntry.isSymbolicLink() && rootEntry.isDirectory(),
    `Runtime root must be a real directory: ${directory}`);
  for (const part of relativeRoot(relative).split('/')) {
    directory = path.join(directory, part);
    const entry = fs.lstatSync(directory);
    assert.ok(!entry.isSymbolicLink() && entry.isDirectory(),
      `Runtime root must contain only real directories: ${directory}`);
  }
  return directory;
}

function digest(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function assertPackagedRuntimeParity(options) {
  const { sourceRoot, resourcesRoot, systemGitProbeSource, publicToolCatalog,
    windowsLocalMcpBearer, linuxLocalMcpBearer, windowsRuntimeBuildStatus, linuxRuntimeBuildStatus } = options;
  const mappings = assertRuntimeResourceMappings(options);
  if (systemGitProbeSource !== undefined) {
    assert.ok(options.platform === 'linux' && path.isAbsolute(systemGitProbeSource)
      && mappings.some(mapping => mapping.relative === 'bin'), 'System Git probe parity requires an isolated Linux bin resource tree.');
  }
  if (publicToolCatalog !== undefined) {
    assert.ok(publicToolCatalog === true && ['win32', 'linux'].includes(options.platform)
      && ['src', 'bin'].every(name => mappings.some(mapping => mapping.relative === name)),
    'Public catalog substitution requires the exact Windows or Linux runtime trees.');
  }
  if (windowsLocalMcpBearer !== undefined) {
    assert.ok(windowsLocalMcpBearer === true && options.platform === 'win32'
      && ['src', 'bin'].every(name => mappings.some(mapping => mapping.relative === name)),
    'Local MCP bearer substitution requires the exact Windows runtime trees.');
  }
  if (linuxLocalMcpBearer !== undefined) {
    assert.ok(linuxLocalMcpBearer === true && options.platform === 'linux'
      && ['src', 'bin'].every(name => mappings.some(mapping => mapping.relative === name)),
    'Local MCP bearer substitution requires the exact Linux runtime trees.');
  }
  if (windowsRuntimeBuildStatus !== undefined) {
    assert.ok(windowsRuntimeBuildStatus === true && options.platform === 'win32'
      && mappings.some(mapping => mapping.relative === 'src'),
    'Native build status substitution requires the exact Windows source resource tree.');
  }
  if (linuxRuntimeBuildStatus !== undefined) {
    assert.ok(linuxRuntimeBuildStatus === true && options.platform === 'linux'
      && mappings.some(mapping => mapping.relative === 'src'),
    'Native build status substitution requires the exact Linux source resource tree.');
  }
  const catalog = publicToolCatalog ? verifyPackagedPublicToolCatalog(resourcesRoot, sourceRoot) : null;
  const bearer = windowsLocalMcpBearer ? verifyPackagedWindowsLocalMcpBearer(resourcesRoot, sourceRoot)
    : linuxLocalMcpBearer ? verifyLinuxDesktopLocalMcpBearer(resourcesRoot, sourceRoot) : null;
  const buildStatus = windowsRuntimeBuildStatus ? verifyWindowsRuntimeBuildStatus(resourcesRoot, sourceRoot)
    : linuxRuntimeBuildStatus ? verifyLinuxRuntimeBuildStatus(resourcesRoot, sourceRoot) : null;
  const results = [];
  for (const mapping of mappings) {
    const expected = new Map();
    const addTree = (relative, destination, filter) => {
      const directory = containedDirectory(sourceRoot, relative);
      for (const file of selectedFiles(directory, filter)) {
        const target = destination ? `${destination}/${file}` : file;
        assert.ok(!expected.has(target), `Packaged runtime resource collision: ${mapping.relative}/${target}`);
        expected.set(target, path.join(directory, file));
      }
    };
    addTree(mapping.relative, '', mapping.filter);
    for (const addition of mapping.additions) {
      addTree(addition.relative, addition.resource.to.slice(`${mapping.relative}/`.length), addition.filter);
    }
    if (systemGitProbeSource !== undefined && mapping.relative === 'bin') {
      const directory = containedDirectory(systemGitProbeSource, path.posix.dirname(SYSTEM_GIT_PROBE_BINARY_PATH));
      for (const asset of [SYSTEM_GIT_PROBE_BINARY_PATH, SYSTEM_GIT_PROBE_MANIFEST_PATH]) {
        const relative = path.posix.relative('bin', asset);
        const source = path.join(directory, path.posix.basename(asset));
        assert.ok(fs.lstatSync(source).isFile() && !expected.has(relative),
          `Invalid or colliding Linux system Git reference: ${asset}`);
        expected.set(relative, source);
      }
    }
    if (catalog && mapping.relative === 'src') {
      assert.ok(expected.delete(path.posix.relative('src', PUBLIC_TOOL_CATALOG_COMPACTOR)),
        'Packaged public catalog must retire the source compactor.');
      const owner = path.posix.relative('src', PUBLIC_TOOL_CATALOG_OWNER);
      assert.ok(expected.has(owner), 'Packaged public catalog must replace the source owner.');
      expected.set(owner, catalog.owner);
    }
    if (catalog && mapping.relative === 'bin') {
      const asset = path.posix.relative('bin', catalog.artifact.assetPath);
      assert.ok(!expected.has(asset), 'Packaged public catalog must not originate in the source bin tree.');
      expected.set(asset, catalog.bytes);
    }
    if (bearer && mapping.relative === 'src') {
      const owner = path.posix.relative('src', LOCAL_MCP_BEARER_OWNER);
      assert.ok(expected.has(owner), 'Local MCP bearer must replace the ordinary owner declaration.');
      expected.set(owner, bearer.owner);
      for (const [relative, bytes] of bearer.modules || []) {
        const file = path.posix.relative('src', relative);
        assert.ok(expected.has(file), 'Local MCP bearer must replace an existing HTTP module.');
        expected.set(file, bytes);
      }
    }
    if (bearer && mapping.relative === 'bin') {
      const asset = path.posix.relative('bin', bearer.artifact.assetPath);
      assert.ok(!expected.has(asset), 'Local MCP bearer must not originate in the source bin tree.');
      expected.set(asset, bearer.bytes);
    }
    if (buildStatus && mapping.relative === 'src') {
      assert.ok(expected.delete(path.posix.relative('src', WINDOWS_RETIRED_BUILD_PROVENANCE)),
        'Packaged runtime identity must retire the legacy build provenance source.');
      const owner = path.posix.relative('src', WINDOWS_RUNTIME_BUILD_IDENTITY);
      assert.ok(expected.has(owner), 'Packaged runtime identity must replace the stock build owner.');
      expected.set(owner, buildStatus.identity);
      const httpEntry = path.posix.relative('src', WINDOWS_RUNTIME_BUILD_STATUS_HTTP);
      assert.ok(expected.has(httpEntry), 'Packaged HTTP must retain its exact startup entry.');
      expected.set(httpEntry, buildStatus.httpEntry);
    }
    const packagedRoot = containedDirectory(resourcesRoot, mapping.relative);
    const actual = collectTree(packagedRoot);
    const actualSet = new Set(actual);
    const missing = [...expected.keys()].filter(file => !actualSet.has(file));
    const unexpected = actual.filter(file => !expected.has(file));
    assert.deepEqual({ missing, unexpected }, { missing: [], unexpected: [] },
      `Packaged runtime file set differs: ${mapping.relative}`);
    for (const [file, source] of expected) {
      const expectedDigest = Buffer.isBuffer(source) ? crypto.createHash('sha256').update(source).digest('hex') : digest(source);
      assert.equal(digest(path.join(packagedRoot, file)), expectedDigest,
        `Packaged runtime SHA-256 differs: ${mapping.relative}/${file}`);
    }
    results.push({ root: mapping.relative, files: actual.length });
  }
  return results;
}

// Guard desktop modules and renderer assets independently of the hand-maintained
// Electron files allowlist. New source files must be packaged, not just their imports.
function assertElectronRuntimeCoverage({ electronRoot, electronPackage, asarEntries, platform = process.platform }) {
  const fileEntries = electronPackage.build?.files || [];
  const literalEntries = new Set(fileEntries.filter(value =>
    typeof value === 'string' && !value.startsWith('!') && !value.includes('*')));
  const modules = fs.readdirSync(electronRoot, { withFileTypes: true })
    .filter(entry => entry.isFile() && /\.(?:js|cjs|mjs)$/.test(entry.name))
    .map(entry => entry.name);
  const renderer = collectTree(path.join(electronRoot, 'renderer'))
    .filter(file => !file.endsWith('.map'))
    .map(file => `renderer/${file}`);
  const updateCheckStore = 'legacy-update-check-store.js';
  const updateVersionAdmission = 'legacy-update-version-admission.js';
  const buildStatusReader = 'legacy-build-provenance-reader.js';
  const macManualUpdater = 'macos-manual-updater.js';
  const macOnly = new Set([updateCheckStore, updateVersionAdmission, buildStatusReader, macManualUpdater]);
  const nonWindowsOwners = new Map([
    ['legacy-desktop-clipboard.js', ['MCP Clipboard effect', 'MCP Clipboard effect']],
    ['legacy-notification-preferences.js', ['notification preference', 'notification']],
    ['legacy-diagnostic-export.js', ['diagnostic export', 'diagnostic export']],
    ['legacy-desktop-lifecycle-state.js', ['lifecycle state', 'lifecycle state']],
    [macManualUpdater, ['macOS manual updater', 'macOS manual updater']],
    [buildStatusReader, ['build status reader', 'build status reader']],
    [updateVersionAdmission, ['update version admission', 'update version admission']],
    [updateCheckStore, ['update-check state store', 'update-check state store']]
  ]);
  // Electron Builder normalizes the shared allowlist into a separate
  // FileSet. A Windows-only negative matcher cannot subtract from it.
  const winFiles = electronPackage.build?.win?.files || [];
  const linuxFiles = electronPackage.build?.linux?.files || [];
  const devClipboard = 'build/legacy-desktop-clipboard.js';
  assert.ok(winFiles.includes(devClipboard) && !literalEntries.has(devClipboard)
    && !linuxFiles.includes(devClipboard) && !electronPackage.build?.mac?.files?.includes(devClipboard),
  'Only a Windows null-pin development ASAR may select the generated Electron MCP Clipboard effect.');
  const retired = new Set();
  for (const [file, [owner, allowlistOwner]] of nonWindowsOwners) {
    assert.ok(modules.includes(file), `Keep the legacy ${owner} owner in development.`);
    assert.ok(!literalEntries.has(file),
      `The shared Electron files allowlist must not select the retired Windows ${allowlistOwner} owner.`);
    assert.ok(!winFiles.includes(file) && !winFiles.includes('!' + file),
      `Do not select or apply a separate Windows exclusion matcher for the retired ${allowlistOwner} owner.`);
    if (macOnly.has(file)) {
      assert.ok(!linuxFiles.includes(file) && !linuxFiles.includes('!' + file),
        `Do not select a retired Linux ${allowlistOwner} or apply a separate exclusion matcher.`);
    }
    for (const target of macOnly.has(file) ? ['mac'] : ['linux', 'mac']) {
      assert.ok(electronPackage.build?.[target]?.files?.includes(file),
        `Keep the legacy ${owner} owner in the ${target} package.`);
    }
    if (platform === 'win32' || (platform === 'linux' && macOnly.has(file))) {
      retired.add(file);
      const name = platform === 'win32' ? 'Windows' : 'Linux';
      assert.ok(!asarEntries?.has(file),
        `Packaged ${name} ASAR contains its retired Node ${owner} owner.`);
    }
  }
  // The icon is installed as a filesystem-backed extraResource, not loaded from ASAR.
  // The updater helper is a Windows-only runtime dependency.
  const selectedModules = modules.filter(file => !retired.has(file));
  const runtimeFiles = [...selectedModules, ...renderer, ...(platform === 'win32' ? ['build/update-status-helper.ps1'] : [])];
  for (const file of runtimeFiles) {
    const included = nonWindowsOwners.has(file)
      ? electronPackage.build?.[PLATFORM_KEYS[platform]]?.files?.includes(file)
      : file.startsWith('renderer/') ? fileEntries.includes('renderer/**') : literalEntries.has(file);
    assert.ok(included, `Electron files allowlist omits runtime source: ${file}`);
    if (asarEntries) assert.ok(asarEntries.has(file), `Packaged ASAR is missing Electron runtime source: ${file}`);
  }
  const hasUpdaterVersionOwner = platform === 'win32' || platform === 'linux';
  for (const file of WINDOWS_UPDATER_VERSION_ASAR_FILES) {
    assert.ok(winFiles.includes(file) && linuxFiles.includes(file) && !fileEntries.includes(file)
      && !electronPackage.build?.mac?.files?.includes(file),
    'Only the Windows and Linux ASARs may package the Rust updater version owner.');
    if (asarEntries) {
      assert.equal(asarEntries.has(file), hasUpdaterVersionOwner, 'Incorrect packaged updater version owner: ' + file);
    }
  }
  if (hasUpdaterVersionOwner) runtimeFiles.push(...WINDOWS_UPDATER_VERSION_ASAR_FILES);
  return runtimeFiles.sort();
}

export { assertRuntimeResourceMappings, assertPackagedRuntimeParity, assertElectronRuntimeCoverage };

import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { list } from 'tar';
import {
  buildDiagnosticsPresentationWasm, buildExactReplaceWasm, buildReviewPresentationWasm, buildWorkHistoryWasm,
  DIAGNOSTICS_WASM_PATH, EXACT_REPLACE_WASM_PATH, MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES, MAX_EXACT_REPLACE_WASM_BYTES,
  MAX_REVIEW_PRESENTATION_WASM_BYTES, MAX_WORK_HISTORY_WASM_BYTES, WORK_HISTORY_WASM_PATH, WORK_REVIEW_WASM_PATH
} from './build-work-history-wasm.mjs';
import { stagePackagedReadSidecar, verifyPackedReadSidecar } from './packaged-read-sidecar.mjs';
import { compilePackagedRuntimeTypeScript } from './packaged-runtime-ts.mjs';

const repositoryRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function packPlugin({ rootDir = repositoryRoot, destination = path.join(repositoryRoot, 'dist'), nativeReadToolchainBin } = {}) {
  const root = path.resolve(rootDir);
  const outputDirectory = path.resolve(destination);
  const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  const stagingRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-plugin-pack-'));

  try {
    for (const entry of manifest.files || []) copyPackageEntry(root, stagingRoot, entry);
    const packagedRuntime = compilePackagedRuntimeTypeScript(stagingRoot);
    const nativeRead = stagePackagedReadSidecar({ root, stagingRoot, nativeReadToolchainBin });
    const wasmOptions = { rootDir: root, outputRoot: stagingRoot, toolchainBin: nativeReadToolchainBin };
    const workHistoryWasm = buildWorkHistoryWasm(wasmOptions);
    const reviewPresentationWasm = buildReviewPresentationWasm(wasmOptions);
    const diagnosticsPresentationWasm = buildDiagnosticsPresentationWasm(wasmOptions);
    const exactReplaceWasm = buildExactReplaceWasm(wasmOptions);
    const publishManifest = { ...manifest };
    delete publishManifest.overrides;
    const bundledRuntime = bundledRuntimeDependencies(root, manifest);
    publishManifest.dependencies = { ...manifest.dependencies, ...Object.fromEntries(bundledRuntime) };
    publishManifest.bundleDependencies = [...bundledRuntime.keys()].sort();
    fs.writeFileSync(path.join(stagingRoot, 'package.json'), `${JSON.stringify(publishManifest, null, 2)}\n`);

    stageBundledDependencies(root, stagingRoot, bundledRuntime);
    const artifactStage = path.join(stagingRoot, '.npm-artifact');
    fs.mkdirSync(artifactStage);

    const npmCli = resolveNpmCli();
    if (!npmCli) throw new Error('Could not locate the npm CLI required for plugin packaging.');
    const result = spawnSync(process.execPath, [
      npmCli,
      'pack',
      '--json',
      '--ignore-scripts',
      '--offline',
      '--pack-destination', artifactStage
    ], {
      cwd: stagingRoot,
      encoding: 'utf8',
      timeout: 10 * 60_000,
      maxBuffer: 16 * 1024 * 1024,
      shell: false,
      windowsHide: true
    });
    if (result.error) throw new Error(`Plugin package could not start: ${result.error.message}`, { cause: result.error });
    if (result.signal) throw new Error(`Plugin package was terminated by ${result.signal}.`);
    if (result.status !== 0) throw new Error(String(result.stderr || result.stdout || `npm pack failed with exit code ${result.status || 1}.`).trim());

    const parsed = JSON.parse(result.stdout || '[]');
    const metadata = Array.isArray(parsed) ? parsed[0] : Object.values(parsed)[0];
    if (!metadata?.filename) throw new Error(`npm pack returned no artifact metadata: ${result.stdout || ''}`);
    if (path.basename(metadata.filename) !== metadata.filename || !metadata.filename.endsWith('.tgz')) {
      throw new Error('npm pack returned an invalid artifact filename.');
    }
    const stagedArtifact = path.join(artifactStage, metadata.filename);
    verifyPackedReadSidecar(stagedArtifact, nativeRead);
    verifyPackedWasm(stagedArtifact, [
      { ...workHistoryWasm, cap:MAX_WORK_HISTORY_WASM_BYTES, label:'Work History' },
      { ...reviewPresentationWasm, cap:MAX_REVIEW_PRESENTATION_WASM_BYTES, label:'Git Review' },
      { ...diagnosticsPresentationWasm, cap:MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES, label:'Diagnostics' },
      { ...exactReplaceWasm, cap:MAX_EXACT_REPLACE_WASM_BYTES, label:'Exact Replace' }
    ]);
    fs.mkdirSync(outputDirectory, { recursive: true });
    const artifactPath = path.join(outputDirectory, metadata.filename);
    fs.copyFileSync(stagedArtifact, artifactPath);
    return { ...metadata, artifactPath, packagedRuntime, workHistoryWasm, reviewPresentationWasm, diagnosticsPresentationWasm,
      exactReplaceWasm, ...(nativeRead ? { nativeRead } : {}) };
  } finally {
    fs.rmSync(stagingRoot, { recursive: true, force: true });
  }
}

function copyPackageEntry(root, stagingRoot, rawEntry) {
  const relative = String(rawEntry || '').replace(/[\\/]+$/, '');
  if (!relative) return;
  const source = path.join(root, relative);
  const generated = [WORK_HISTORY_WASM_PATH, WORK_REVIEW_WASM_PATH, DIAGNOSTICS_WASM_PATH, EXACT_REPLACE_WASM_PATH].map(asset => path.join(root, asset));
  // A developer checkout may contain a local build. Never admit it as a packaging input.
  const sourceInput = input => generated.every(file => path.relative(file, input) !== '');
  if (!sourceInput(source)) return;
  if (!fs.existsSync(source)) throw new Error(`Plugin package source is missing: ${relative}`);
  const target = path.join(stagingRoot, relative);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.cpSync(source, target, { recursive: true, force: true, verbatimSymlinks: true, filter: sourceInput });
}

// Import-free modules were verified before packing. Bind their exact
// archive members to those receipts without executing archive-supplied code.
function verifyPackedWasm(archive, receipts) {
  const assets = new Map(receipts.map(receipt => {
    const file = 'package/' + receipt.assetPath;
    return [path.posix.dirname(file), { ...receipt, file, hash:createHash('sha256'), found:false, bytes:0 }];
  }));
  function assetFor(name) {
    for (const [directory, asset] of assets) {
      if (name === directory || name.startsWith(directory + '/')) return asset;
    }
    return undefined;
  }
  list({
    file: archive, sync: true, strict: true,
    filter: name => Boolean(assetFor(name)),
    onReadEntry(entry) {
      const asset = assetFor(entry.path);
      if (entry.type === 'Directory' && entry.path.replace(/\/$/u, '') === path.posix.dirname(asset.file)) return;
      if (asset.found || entry.path !== asset.file || entry.type !== 'File' ||
          !Number.isSafeInteger(entry.size) || entry.size <= 0 || entry.size > asset.cap ||
          entry.size !== asset.size) throw new Error('Unexpected ' + asset.label + ' module in npm archive.');
      asset.found = true;
      entry.on('data', chunk => {
        asset.bytes += chunk.length;
        if (asset.bytes > asset.size) throw new Error('Oversized archived ' + asset.label + ' module.');
        asset.hash.update(chunk);
      });
    }
  });
  for (const asset of assets.values()) {
    if (!asset.found) throw new Error('Required ' + asset.label + ' module missing from npm archive.');
    if (asset.bytes !== asset.size || asset.hash.digest('hex') !== asset.sha256) {
      throw new Error('Archived ' + asset.label + ' module did not match the canonical build.');
    }
  }
}

function bundledRuntimeDependencies(root, manifest) {
  const lock = JSON.parse(fs.readFileSync(path.join(root, 'package-lock.json'), 'utf8'));
  const packages = lock.packages || {};
  const queue = [];
  const seen = new Set();
  const bundled = new Map();
  for (const dependency of manifest.bundleDependencies || []) {
    const packagePath = resolveLockPackage('', dependency, packages);
    if (packagePath) queue.push(packagePath);
  }

  while (queue.length > 0) {
    const packagePath = queue.shift();
    if (!packagePath || seen.has(packagePath)) continue;
    seen.add(packagePath);
    const entry = packages[packagePath];
    if (!entry) continue;

    if (isTopLevelPackagePath(packagePath)) {
      const name = lockPackageName(packagePath, entry);
      const installedManifest = path.join(root, 'node_modules', ...name.split('/'), 'package.json');
      if (fs.existsSync(installedManifest)) bundled.set(name, String(entry.version || '*'));
    }

    const dependencies = {
      ...(entry.dependencies || {}),
      ...(entry.optionalDependencies || {}),
      ...(entry.peerDependencies || {})
    };
    for (const dependency of Object.keys(dependencies)) {
      const dependencyPath = resolveLockPackage(packagePath, dependency, packages);
      if (dependencyPath) queue.push(dependencyPath);
    }
  }
  return bundled;
}

function resolveLockPackage(packagePath, dependency, packages) {
  if (packagePath) {
    let cursor = packagePath;
    while (true) {
      const nested = `${cursor}/node_modules/${dependency}`;
      if (packages[nested]) return nested;
      const marker = cursor.lastIndexOf('/node_modules/');
      if (marker < 0) break;
      cursor = cursor.slice(0, marker);
    }
  }
  const topLevel = `node_modules/${dependency}`;
  return packages[topLevel] ? topLevel : '';
}

function isTopLevelPackagePath(packagePath) {
  return packagePath.startsWith('node_modules/')
    && !packagePath.slice('node_modules/'.length).includes('/node_modules/');
}

function lockPackageName(packagePath, entry) {
  if (entry?.name) return String(entry.name);
  const relative = packagePath.slice('node_modules/'.length);
  const parts = relative.split('/');
  return parts[0]?.startsWith('@') ? `${parts[0]}/${parts[1]}` : parts[0];
}

function stageBundledDependencies(root, stagingRoot, bundledRuntime) {
  const installedModules = path.join(root, 'node_modules');
  if (!fs.existsSync(installedModules)) throw new Error('Plugin packaging requires installed root dependencies. Run npm install first.');
  for (const dependency of bundledRuntime.keys()) {
    const source = path.join(installedModules, ...dependency.split('/'));
    if (!fs.existsSync(source)) continue;
    const target = path.join(stagingRoot, 'node_modules', ...dependency.split('/'));
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.cpSync(source, target, { recursive: true, force: true, dereference: true });
  }
}

function resolveNpmCli() {
  const candidates = [
    process.env.npm_execpath,
    path.join(path.dirname(process.execPath), 'node_modules', 'npm', 'bin', 'npm-cli.js'),
    path.resolve(path.dirname(process.execPath), '..', 'lib', 'node_modules', 'npm', 'bin', 'npm-cli.js')
  ];
  return candidates.map(value => String(value || '')).find(value => value && fs.existsSync(value)) || '';
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const destinationIndex = process.argv.indexOf('--destination');
    const destination = destinationIndex >= 0 ? process.argv[destinationIndex + 1] : path.join(repositoryRoot, 'dist');
    const nativeReadIndex = process.argv.indexOf('--native-read-toolchain-bin');
    const nativeReadToolchainBin = nativeReadIndex >= 0 ? (process.argv[nativeReadIndex + 1] ?? '') : undefined;
    const metadata = packPlugin({ destination, nativeReadToolchainBin });
    console.log(JSON.stringify(metadata, null, 2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

export { packPlugin };

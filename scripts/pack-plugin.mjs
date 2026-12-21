import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { list } from 'tar';
import { buildRuntimeWasm } from './build-runtime-wasm.mjs';
import { DIAGNOSTICS_WASM_PATH, workspaceQueueOwnerDeclaration } from './build-work-history-wasm.mjs';
import { stagePackagedReadSidecar, verifyPackedReadSidecar } from './packaged-read-sidecar.mjs';
import { compilePackagedRuntimeTypeScript } from './packaged-runtime-ts.mjs';
import { stagePublicToolCatalog } from './packaged-public-tool-catalog.mjs';
import { stageConfiguredLocalBearer } from './packaged-local-mcp-bearer.mjs';
import { retiredGitAdmissionPath, withoutLegacyGitAdmission } from './node-runtime-utils.mjs';

const repositoryRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function packPlugin({ rootDir = repositoryRoot, destination = path.join(repositoryRoot, 'dist'), nativeReadToolchainBin, installedReadOwner, installedSearchOwner } = {}) {
  const root = path.resolve(rootDir);
  const outputDirectory = path.resolve(destination);
  const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  const stagingRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-plugin-pack-'));

  try {
    for (const entry of manifest.files || []) copyPackageEntry(root, stagingRoot, entry);
    const packagedRuntime = compilePackagedRuntimeTypeScript(stagingRoot);
    const native = stagePackagedReadSidecar({ root, stagingRoot, nativeReadToolchainBin, installedReadOwner, installedSearchOwner });
    const wasmOptions = { rootDir: root, outputRoot: stagingRoot, toolchainBin: nativeReadToolchainBin,
      ...(native?.installedSearchOwnership?.selected ? { installedSearchOwner: 'rust' } : {}),
      ...(native?.installedReplayOwnership?.selected ? { installedReplayOwner: 'rust' } : {}),
      ...(native?.installedReadOwnership?.selected ? { installedReadOwner: 'rust' } : {}) };
    const wasm = buildRuntimeWasm('mcp', wasmOptions);
    const queue = wasm.workspaceQueueWasm;
    const queueOwner = queue ? materializeWorkspaceQueueOwner(stagingRoot, queue) : null;
    // The ordinary canonical Linux npm role uses the same ownership gate as
    // the workspace queue. No launch option or request can retain JS health.
    const mutationHealthOwner = queue ? materializeMutationHealthOwner(root, stagingRoot, wasm.diagnosticsPresentationWasm) : null;
    const retireGitAdmission = native?.installedReadOwnership?.selected === true;
    if (retireGitAdmission && (!native.nativeAction || ![
      native.installedDraftPrOwnership, native.installedPushOwnership, native.installedCommitOwnership,
      native.installedEditOwnership
    ].every(receipt => receipt?.selected === true))) {
      throw new Error('Legacy Git admission retirement requires all four canonical action registrations.');
    }
    const lock = JSON.parse(fs.readFileSync(path.join(root, 'package-lock.json'), 'utf8'));
    const runtimeManifest = retireGitAdmission ? withoutLegacyGitAdmission(manifest, lock) : manifest;
    const publishManifest = { ...runtimeManifest };
    delete publishManifest.overrides;
    const bundledRuntime = bundledRuntimeDependencies(root, runtimeManifest, lock);
    if (retireGitAdmission && (!bundledRuntime.has('debug')
        || [...bundledRuntime.keys()].some(name => retiredGitAdmissionPath('node_modules/' + name)))) {
      throw new Error('Selected Linux npm Git admission dependency closure is inconsistent.');
    }
    publishManifest.dependencies = { ...runtimeManifest.dependencies, ...Object.fromEntries(bundledRuntime) };
    publishManifest.bundleDependencies = [...bundledRuntime.keys()].sort();
    const manifestBytes = Buffer.from(`${JSON.stringify(publishManifest, null, 2)}\n`);
    fs.writeFileSync(path.join(stagingRoot, 'package.json'), manifestBytes);

    stageBundledDependencies(root, stagingRoot, bundledRuntime);
    // Use the separately compiled, actual staged SDK schema generator with
    // its packaged dependencies; no runtime capture or alternate tool table.
    const catalog = queue ? stagePublicToolCatalog(stagingRoot, wasmOptions) : null;
    if (catalog) wasm.publicToolCatalogWasm = catalog.artifact;
    const localBearer = queue ? stageConfiguredLocalBearer(stagingRoot, wasmOptions) : null;
    if (localBearer) wasm.localMcpBearerWasm = localBearer.artifact;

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
    verifyPackedReadSidecar(stagedArtifact, native);
    verifyPackedWasm(stagedArtifact, Object.values(wasm), [queueOwner, mutationHealthOwner, catalog?.owner, localBearer?.owner,
      retireGitAdmission && {assetPath:'package.json', bytes:manifestBytes, label:'Selected Linux npm manifest'},
      retireGitAdmission && {assetPath:'node_modules/debug/package.json',
        bytes:fs.readFileSync(path.join(stagingRoot, 'node_modules/debug/package.json')), label:'Shared debug manifest'}
    ].filter(Boolean), retireGitAdmission);
    fs.mkdirSync(outputDirectory, { recursive: true });
    const artifactPath = path.join(outputDirectory, metadata.filename);
    fs.copyFileSync(stagedArtifact, artifactPath);
    const receipts = Object.fromEntries(Object.entries(wasm).map(([key, { assetPath, sha256, size, abiVersion }]) =>
      [key, { assetPath, sha256, size, abiVersion }]));
    return { ...metadata, artifactPath, packagedRuntime, ...receipts, ...native };
  } finally {
    fs.rmSync(stagingRoot, { recursive: true, force: true });
  }
}

function copyPackageEntry(root, stagingRoot, rawEntry) {
  const relative = String(rawEntry || '').replace(/[\\/]+$/, '');
  if (!relative) return;
  const source = path.join(root, relative);
  // This entire namespace is populated by the package's verified builders.
  // Retired and unknown checkout artifacts must not become npm inputs.
  const generated = path.join(root, 'bin', 'relai-native');
  const sourceInput = input => input !== generated && !input.startsWith(generated + path.sep);
  if (!sourceInput(source)) return;
  if (!fs.existsSync(source)) throw new Error(`Plugin package source is missing: ${relative}`);
  const target = path.join(stagingRoot, relative);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.cpSync(source, target, { recursive: true, force: true, verbatimSymlinks: true, filter: sourceInput });
}

const WORKSPACE_QUEUE_OWNER = 'src/workspaceQueueState.js';

function materializeWorkspaceQueueOwner(stagingRoot, receipt) {
  const target = path.join(stagingRoot, WORKSPACE_QUEUE_OWNER);
  if (!fs.lstatSync(target).isFile() || fs.realpathSync(target) !== target) {
    throw new Error('Workspace queue source must be the exact packaged module.');
  }
  const selected = Buffer.from(workspaceQueueOwnerDeclaration(receipt.sha256));
  fs.writeFileSync(target, selected);
  return { assetPath: WORKSPACE_QUEUE_OWNER, bytes: selected };
}

const MUTATION_HEALTH_OWNER = 'src/mutationHealthOwner.js';

function materializeMutationHealthOwner(root, stagingRoot, receipt) {
  const target = path.join(fs.realpathSync(stagingRoot), MUTATION_HEALTH_OWNER);
  const entry = fs.lstatSync(target);
  if (receipt?.assetPath !== DIAGNOSTICS_WASM_PATH || receipt.abiVersion !== 2
      || !/^[a-f0-9]{64}$/u.test(receipt.sha256 ?? '')
      || !entry.isFile() || entry.nlink !== 1 || (entry.mode & 0o111) || fs.realpathSync(target) !== target
      || !fs.readFileSync(target).equals(fs.readFileSync(path.join(root, MUTATION_HEALTH_OWNER)))) {
    throw new Error('Expected the exact stock mutation health owner and verified diagnostics ABI 2.');
  }
  const bytes = Buffer.from(`// Selected Linux npm: the legacy mutation health classifier is absent.
import { projectIndependentMutationHealth as independent, projectServiceMutationHealth as service } from './bridge/diagnosticProjection.js';

const DIAGNOSTICS_SHA256 = '${receipt.sha256}';

export const projectIndependentMutationHealth = facts => independent(facts, DIAGNOSTICS_SHA256);
export const projectServiceMutationHealth = facts => service(facts, DIAGNOSTICS_SHA256);
`);
  fs.writeFileSync(target, bytes);
  return { assetPath:MUTATION_HEALTH_OWNER, bytes, label:'Mutation Health Owner' };
}

// Import-free modules were verified before packing. Bind their exact
// archive members to those receipts without executing archive-supplied code.
function verifyPackedWasm(archive, receipts, owners, retireGitAdmission) {
  const assets = new Map(receipts.map(receipt => {
    const file = 'package/' + receipt.assetPath;
    return [path.posix.dirname(file), { ...receipt, file, hash:createHash('sha256'), found:false, bytes:0 }];
  }));
  const retired = new Set();
  for (const { assetPath, bytes, omitted = [], label = 'Workspace Queue Owner' } of owners) {
    for (const relative of omitted) retired.add('package/' + relative);
    const file = 'package/' + assetPath;
    assets.set(file, { file, sha256:createHash('sha256').update(bytes).digest('hex'), size:bytes.length,
      cap:bytes.length, label, hash:createHash('sha256'), found:false, bytes:0 });
  }
  function assetFor(name) {
    for (const [directory, asset] of assets) {
      if (name === directory || name.startsWith(directory + '/')) return asset;
    }
    return undefined;
  }
  list({
    file: archive, sync: true, strict: true,
    filter: name => retired.has(name) || Boolean(assetFor(name)) || (retireGitAdmission && retiredGitAdmissionPath(name)),
    onReadEntry(entry) {
      if (retired.has(entry.path)) throw new Error('Retired public catalog computation reached the npm archive.');
      if (retireGitAdmission && retiredGitAdmissionPath(entry.path)) {
        throw new Error('Retired Git admission dependency reached the npm archive.');
      }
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

function bundledRuntimeDependencies(root, manifest, lock) {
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

export { bundledRuntimeDependencies, packPlugin };

import crypto from 'node:crypto';
import fs from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { list } from 'tar';
import { parse } from 'acorn';

const TRIPLE = 'x86_64-unknown-linux-gnu';
const DIRECTORY = path.join('bin', 'relai-native', 'linux-x64');
// Keep the two independently versioned pipe contracts distinct. Other still
// Node-owned routes use the existing helper; it is not a canonical fallback.
const nativeMembers = Object.freeze({
  nativeRead: Object.freeze({ binary: 'relai-mcp-read', receipt: 'manifest.json', protocol: 6 }),
  nativeAction: Object.freeze({ binary: 'relai-mcp', receipt: 'installed-actions.json', protocol: 2 })
});
const SEARCH_OWNER_MODULE = 'src/mcp/installedSearchOwnership.js';
const SELECTED_SEARCH_REMOVED_BRIDGES = Object.freeze([
  'src/bridge/search.js', 'src/bridge/searchPlanner.js', 'src/bridge/searchContext.js',
  'src/bridge/searchRankingProjection.js', 'src/bridge/filesystemSearchCollectorWorker.js'
]);
const SELECTED_SEARCH_REMOVED_PROJECTION = 'bin/relai-native/search-ranking';
const READ_OWNER_MODULE = 'src/mcp/installedReadOwnership.js';
const UNSELECTED_READ_OWNER = "export const INSTALLED_READ_OWNER = 'unselected';\n";
const SELECTED_READ_OWNER = "export const INSTALLED_READ_OWNER = 'linux-x64-npm-rust';\n";
const LOCAL_SETUP_OWNER = 'src/localSetupOwner.js';
const SELECTED_LOCAL_SETUP_OWNER = "export { initializePlainLocalHttpSetup } from './mcp/installedPlainLocalSetup.js';\n"
  + "export function publishPlainLocalSetup() { throw new Error('Legacy plain setup owner is absent.'); }\n";
// These exact Read replacements are emitted only after the selected
// canonical executable is verified. No legacy Read effect body enters that npm
// archive; unselected source/desktop packages retain their original modules.
const SELECTED_READ_EFFECTS = Object.freeze([
  { modulePath: 'src/bridge/legacyRead.runtime.js', sourcePath: 'src/bridge/legacyRead.ts', contents: `// Selected package only: canonical Rust owns every public Read effect.
async function relaiReadAsync() {
  throw Object.assign(new Error('Legacy Node Read owner is absent from this package.'), {
    code: 'LEGACY_READ_OWNER_REMOVED', retryable: false
  });
}

export { relaiReadAsync };
` },
  { modulePath: 'src/artifactResources.js', contents: `// Selected package only: canonical Rust owns Read artifact effects.
const ARTIFACT_RESOURCE_TEMPLATE = 'relai://artifact/{token}';

function isArtifactResourceUri(uri) {
  return String(uri || '').startsWith('relai://artifact/');
}

function legacyReadOwnerRemoved() {
  return Object.assign(new Error('Legacy Node Read artifact owner is absent from this package.'), {
    code: 'LEGACY_READ_OWNER_REMOVED', retryable: false
  });
}

async function createArtifactResourceLink() {
  throw legacyReadOwnerRemoved();
}

async function readArtifactResource() {
  throw legacyReadOwnerRemoved();
}

export {
  ARTIFACT_RESOURCE_TEMPLATE,
  createArtifactResourceLink,
  isArtifactResourceUri,
  readArtifactResource
};
` }
]);
// Only the removed legacy Read owner imported these modules. The selected
// npm build also omits their now-unreachable selection projection.
const READ_BUDGET_SOURCE = 'src/budgetResolver.ts';
const SELECTED_READ_REMOVED_MODULES = Object.freeze([
  'src/bridge/readCursor.js', 'src/bridge/readSelection.js', 'src/budgetResolver.runtime.js'
]);
const SELECTED_READ_REMOVED_PROJECTION = 'bin/relai-native/read-selection';
// Standalone npm has neither the Electron utility callbacks nor the main
// process IPC registry. Keep the source modules in Electron packages.
const ELECTRON_IPC_SOURCE = 'src/contracts/desktop.ts';
const ELECTRON_IPC_RUNTIME = 'src/contracts/desktop.runtime.js';
const ELECTRON_ONLY_BRIDGES = Object.freeze([
  'src/core/desktopGitVersionProbe.js', 'src/http/desktop-project-rust-bridge.js', ELECTRON_IPC_RUNTIME
]);
const SNAPSHOT_OWNER = 'src/mcp/installedSnapshotOwnership.js';
const UNSELECTED_SNAPSHOT = "export const INSTALLED_SNAPSHOT_OWNER = 'unselected';\n";
const SELECTED_SNAPSHOT = "export const INSTALLED_SNAPSHOT_OWNER = 'linux-x64-npm-rust';\n";
const SNAPSHOT_MANIFESTS = 'src/bridge/snapshotManifests.js';
const SELECTED_SNAPSHOT_EFFECT = Object.freeze({
  modulePath: 'src/bridge/snapshot.js',
  contents: "export async function repoSnapshot() {\n"
    + "  throw Object.assign(new Error('Legacy Node Snapshot owner is absent from this package.'), {\n"
    + "    code: 'LEGACY_SNAPSHOT_OWNER_REMOVED', retryable: false\n"
    + "  });\n}\n"
});
const PROCESS_LIST_OWNER = 'src/mcp/installedProcessListOwnership.js';
const UNSELECTED_PROCESS_LIST = "export const INSTALLED_PROCESS_LIST_OWNER = 'unselected';\n";
const SELECTED_PROCESS_LIST = "export const INSTALLED_PROCESS_LIST_OWNER = 'linux-x64-npm-rust';\n";
const SELECTED_PROCESS_LIST_EFFECT = Object.freeze({
  modulePath: 'src/bridge/legacyProcessList.js',
  contents: "export async function legacyProcessList() {\n"
    + "  throw Object.assign(new Error('Legacy Node Process List owner is absent from this package.'), {\n"
    + "    code: 'LEGACY_PROCESS_LIST_OWNER_REMOVED', retryable: false\n"
    + "  });\n}\n"
});
const PROCESS_READ_OWNER = 'src/mcp/installedProcessReadOwnership.js';
const UNSELECTED_PROCESS_READ = "export const INSTALLED_PROCESS_READ_OWNER = 'unselected';\n";
const SELECTED_PROCESS_READ = "export const INSTALLED_PROCESS_READ_OWNER = 'linux-x64-npm-rust';\n";
const SELECTED_PROCESS_READ_EFFECT = Object.freeze({
  modulePath: 'src/bridge/legacyProcessRead.js',
  contents: "export function legacyProcessRead() {\n"
    + "  throw Object.assign(new Error('Legacy Node Process Read owner is absent from this package.'), {\n"
    + "    code: 'LEGACY_PROCESS_READ_OWNER_REMOVED', retryable: false\n"
    + "  });\n}\n"
});

const REPLAY_OWNER = 'src/mcp/installedReplayOwnership.js';
const UNSELECTED_REPLAY = "export const INSTALLED_REPLAY_OWNER = 'unselected';\n";
const SELECTED_REPLAY = "export const INSTALLED_REPLAY_OWNER = 'linux-x64-npm-rust';\n";
const REPLAY_CHECKSUM = 'src/bridge/reviewReplayChecksum.js';
const REPLAY_PROJECTION = 'bin/relai-native/review-replay';
const replayRemoved = "function removed() {\n"
  + "  throw Object.assign(new Error('Legacy review replay owner is absent from this package.'), {\n"
  + "    code: 'LEGACY_REPLAY_OWNER_REMOVED', retryable: false\n"
  + "  });\n}\n";
const SELECTED_REPLAY_EFFECTS = Object.freeze([
  { modulePath: 'src/legacyReviewReplay.js', contents: replayRemoved
    + 'export { removed as replayReviewCheckpoint, removed as replayReviewCheckpointAsync };\n' },
  { modulePath: 'src/bridge/legacyNativeReplay.js', contents: replayRemoved
    + 'export function bindReplayProjection() { return removed; }\n' },
  { modulePath: 'src/reviewCheckpointIssuer.js', contents: "export function createReviewCheckpoint() {\n"
    + "  throw Object.assign(new Error('Legacy review issuer is absent from this package.'), {\n"
    + "    code: 'LEGACY_CHECKPOINT_OWNER_REMOVED', retryable: false\n"
    + "  });\n}\n" },
  { modulePath: 'src/bridge/legacyPublicDiff.js', contents: "export function legacyPublicDiff() {\n"
    + "  throw Object.assign(new Error('Legacy public Diff is absent from this package.'), {\n"
    + "    code: 'LEGACY_PUBLIC_DIFF_OWNER_REMOVED', retryable: false\n"
    + "  });\n}\n" },
  { modulePath: 'src/bridge/legacyTidyRun.js', contents: "export function legacyTidyRun() {\n"
    + "  throw Object.assign(new Error('Legacy Tidy Run is absent from this package.'), {\n"
    + "    code: 'LEGACY_TIDY_RUN_OWNER_REMOVED', retryable: false\n"
    + "  });\n}\n" },
  { modulePath: 'src/bridge/legacyTidyPlan.js', contents: "export function legacyTidyPlan() {\n"
    + "  throw Object.assign(new Error('Legacy Tidy Plan is absent from this package.'), {\n"
    + "    code: 'LEGACY_TIDY_PLAN_OWNER_REMOVED', retryable: false\n"
    + "  });\n}\n" }
]);

// A single immutable declaration selects the matched v1 issuer and replay
// reader. Neither legacy effect nor the replay WASM input is shipped.
function stagePackagedReplayOwnership({stagingRoot, nativeAction}) {
  const root = fs.realpathSync(stagingRoot);
  if (absent(path.join(root, 'src'))) return null; // inert packaging fixture
  const checked = relative => {
    const file = path.join(root, relative);
    const status = fs.lstatSync(file, {throwIfNoEntry:false});
    requireFact(status?.isFile() && fs.realpathSync(file) === file && status.nlink === 1,
      'selected Replay requires regular staged modules');
    return file;
  };
  const marker = checked(REPLAY_OWNER);
  const checksum = checked(REPLAY_CHECKSUM);
  const effects = SELECTED_REPLAY_EFFECTS.map(({modulePath,contents}) => [checked(modulePath),contents]);
  requireFact(fs.readFileSync(marker,'utf8') === UNSELECTED_REPLAY, 'Replay declaration must be unselected');
  checked(path.join(DIRECTORY,'installed-actions.json'));
  verifyPackagedOwner(root, nativeAction, 'Replay');
  for (const [file,contents] of effects) fs.writeFileSync(file,contents);
  fs.unlinkSync(checksum);
  fs.writeFileSync(marker,SELECTED_REPLAY);
  const bytes = Buffer.from(SELECTED_REPLAY);
  return {modulePath:REPLAY_OWNER,selected:true,size:bytes.length,sha256:sha256(bytes)};
}

const MAX_EXECUTABLE_BYTES = 32 * 1024 * 1024;
const MAX_BUILD_LOG_BYTES = 4 * 1024 * 1024;
// Both serial Cargo builds share the existing combined ten-minute limit.
const NATIVE_CARGO_BUDGET_MS = 10 * 60_000;

function requireFact(condition, message) {
  if (!condition) throw new Error(`Packaged Read sidecar: ${message}`);
}

function absent(file) {
  try {
    fs.lstatSync(file);
    return false;
  } catch (error) {
    if (error.code === 'ENOENT') return true;
    throw error;
  }
}

function sha256(bytes) {
  return crypto.createHash('sha256').update(bytes).digest('hex');
}

function executableBytes(file) {
  const info = fs.lstatSync(file);
  requireFact(info.isFile() && info.size >= 64 && info.size <= MAX_EXECUTABLE_BYTES,
    'the native artifact must be a bounded regular file');
  const bytes = fs.readFileSync(file);
  requireFact(bytes.length === info.size && bytes[0] === 0x7f && bytes.subarray(1, 4).toString('ascii') === 'ELF'
    && bytes[4] === 2 && bytes[5] === 1 && bytes[6] === 1 &&
    [2, 3].includes(bytes.readUInt16LE(16)) && bytes.readUInt16LE(18) === 62,
  'the native artifact is not a Linux x64 ELF executable');
  return bytes;
}

function buildNativeMembers(root, stagingRoot, toolchainBin) {
  const hostSupported = process.platform === 'linux' && process.arch === 'x64';
  requireFact(hostSupported, 'the build is available only on a native Linux x64 host');
  requireFact(typeof toolchainBin === 'string' && path.isAbsolute(toolchainBin),
    'use an absolute installed Rust toolchain bin directory; PATH is not searched');
  const directory = fs.realpathSync(toolchainBin);
  const rustc = path.join(directory, 'rustc');
  const cargo = path.join(directory, 'cargo');
  for (const file of [rustc, cargo]) {
    requireFact(fs.lstatSync(file).isFile() && fs.realpathSync(file) === file,
      'the selected toolchain must contain regular cargo and rustc executables, not symlinks');
    fs.accessSync(file, fs.constants.X_OK);
  }
  const inputs = [];
  for (const [key, member] of Object.entries(nativeMembers)) {
    const crate = path.join(root, 'crates', member.binary);
    const manifest = path.join(crate, 'Cargo.toml');
    const lock = path.join(crate, 'Cargo.lock');
    for (const file of [manifest, lock]) {
      requireFact(fs.lstatSync(file).isFile() && fs.realpathSync(file) === file,
        'the fixed checked-out crates require regular Cargo.toml and Cargo.lock files');
    }
    inputs.push({ key, ...member, manifest });
  }

  // Keep only the local cache and toolchain/build-host essentials. In
  // particular no inherited Rust compiler wrappers, additional build flags,
  // package credentials, or runtime configuration enter the native build.
  const env = { RUSTC: rustc, CARGO_INCREMENTAL: '0', CARGO_BUILD_JOBS: '1',
    CARGO_NET_OFFLINE: 'true', LC_ALL: 'C' };
  for (const key of ['HOME', 'CARGO_HOME', 'PATH', 'TMPDIR']) {
    if (process.env[key]) env[key] = process.env[key];
  }
  const cargoBudget = `${NATIVE_CARGO_BUDGET_MS / 1000}s shared budget`;
  const call = (executable, args, timeout, binary) => {
    const result = spawnSync(executable, args, {
      cwd: stagingRoot, env, timeout, maxBuffer: MAX_BUILD_LOG_BYTES, shell: false, encoding: 'utf8'
    });
    if (binary && result.error?.code === 'ETIMEDOUT') {
      throw new Error(`Read sidecar build failed: native Cargo timed out (${binary}; ${cargoBudget})`, { cause: result.error });
    }
    if (result.error) throw new Error(`Read sidecar build failed: ${result.error.message}`, { cause: result.error });
    if (result.status !== 0) throw new Error(
      `Read sidecar build failed (${result.signal || result.status}): ${String(result.stderr).trim().slice(-3000)}`
    );
    return result.stdout;
  };
  const version = call(rustc, ['--version', '--verbose'], 15_000).split(/\r?\n/);
  requireFact(version.includes('release: 1.95.0') && version.includes(`host: ${TRIPLE}`),
    'requires the native Linux x64 Rust 1.95.0 toolchain');
  const targetDir = path.join(stagingRoot, '.native-read-target');
  const deadline = performance.now() + NATIVE_CARGO_BUDGET_MS;
  return inputs.map(({ key, manifest, binary, receipt, protocol }) => {
    const remaining = Math.floor(deadline - performance.now());
    if (remaining <= 0) {
      throw new Error(`Read sidecar build failed: native Cargo budget exhausted before ${binary} (${cargoBudget})`);
    }
    call(cargo, [
      'build', '--manifest-path', manifest, '--bin', binary, '--target-dir', targetDir,
      '--target', TRIPLE, '--locked', '--offline', '--release'
    ], remaining, binary);
    return { key, binary, receipt, protocol, bytes: executableBytes(path.join(targetDir, TRIPLE, 'release', binary)) };
  });
}

// Debian verifies its own separate executable. The npm roles share this
// exact binary/receipt verification, never one another's selector.
function verifyPackagedOwner(root, nativeAction, action) {
  requireFact(process.platform === 'linux' && process.arch === 'x64' &&
    nativeAction?.platform === 'linux' && nativeAction.arch === 'x64' &&
    nativeAction.schemaVersion === 1 && nativeAction.binary === 'relai-mcp' && nativeAction.protocol === 2,
  `selected ${action} requires the built Linux x64 canonical owner`);
  const directory = path.join(root, DIRECTORY);
  const bytes = executableBytes(path.join(directory, nativeAction.binary));
  requireFact(bytes.length === nativeAction.size && sha256(bytes) === nativeAction.sha256 &&
    fs.readFileSync(path.join(directory, 'installed-actions.json'), 'utf8') === JSON.stringify(nativeAction) + '\n',
  `selected ${action} canonical executable and receipt do not match`);
}

// An explicit release input selects ownership. Building or finding either
// binary is never selection. This only writes the packer's private JS module;
// it does not change source, unsupported products, runtime env, or receipts.
function stagePackagedReadOwnership({ stagingRoot, installedReadOwner, nativeAction }) {
  requireFact(installedReadOwner === undefined || installedReadOwner === 'rust',
    'installed Read ownership requires the explicit rust release input');
  const selected = installedReadOwner === 'rust';
  const root = fs.realpathSync(stagingRoot);
  const file = path.join(root, READ_OWNER_MODULE);
  const info = fs.lstatSync(file, { throwIfNoEntry: false });
  if (!info) {
    requireFact(!selected, 'selected Read requires the checked-in ownership declaration');
    return null; // Inert package test fixtures need not contain the runtime.
  }
  requireFact(info.isFile() && fs.realpathSync(file) === file &&
    fs.readFileSync(file, 'utf8') === UNSELECTED_READ_OWNER,
  'the source ownership declaration must be regular and unselected');
  if (selected) {
    verifyPackagedOwner(root, nativeAction, 'Read');
    const effects = SELECTED_READ_EFFECTS.map(effect => {
      const target = path.join(root, effect.modulePath);
      const info = fs.lstatSync(target, { throwIfNoEntry: false });
      requireFact(info?.isFile() && fs.realpathSync(target) === target,
        'selected Read requires regular compiled legacy effect modules');
      requireFact(!effect.sourcePath || absent(path.join(root, effect.sourcePath)),
        'selected Read requires TypeScript compilation before legacy effect removal');
      return [target, effect.contents];
    });
    requireFact(absent(path.join(root, READ_BUDGET_SOURCE)),
      'selected Read requires TypeScript compilation before legacy budget removal');
    const removedModules = SELECTED_READ_REMOVED_MODULES.map(relative => {
      const target = path.join(root, relative);
      const info = fs.lstatSync(target, { throwIfNoEntry: false });
      requireFact(info?.isFile() && fs.realpathSync(target) === target,
        'selected Read requires regular legacy modules before removal');
      return target;
    });
    requireFact(absent(path.join(root, ELECTRON_IPC_SOURCE)),
      'selected npm requires TypeScript compilation before Electron IPC registry removal');
    const desktopBridges = ELECTRON_ONLY_BRIDGES.map(relative => {
      const target = path.join(root, relative);
      const info = fs.lstatSync(target, { throwIfNoEntry: false });
      const ipc = relative === ELECTRON_IPC_RUNTIME;
      const source = fs.readFileSync(new URL('../' + (ipc ? ELECTRON_IPC_SOURCE : relative), import.meta.url));
      // The registry's imports are type-only. The package compiler strips
      // them, so there are no remaining module edges to rewrite.
      const expected = ipc ? Buffer.from(stripTypeScriptTypes(source.toString('utf8'), { mode: 'strip' })) : source;
      requireFact(info?.isFile() && info.nlink === 1 && !(info.mode & 0o111) && fs.realpathSync(target) === target
        && fs.readFileSync(target).equals(expected),
      'unexpected staged Electron-only desktop bridge');
      return target;
    });
    const localOwner = path.join(root, LOCAL_SETUP_OWNER);
    const localInfo = fs.lstatSync(localOwner, {throwIfNoEntry:false});
    requireFact(localInfo?.isFile() && localInfo.nlink === 1 && fs.realpathSync(localOwner) === localOwner
      && fs.readFileSync(localOwner, 'utf8') === fs.readFileSync(new URL('../' + LOCAL_SETUP_OWNER, import.meta.url),'utf8')
        .replace("'./workWriterLifetime.ts'", '"./workWriterLifetime.runtime.js"'),
    'selected Linux npm requires the ordinary local setup registration');
    fs.writeFileSync(localOwner, SELECTED_LOCAL_SETUP_OWNER);
    for (const [target, contents] of effects) fs.writeFileSync(target, contents);
    for (const target of [...removedModules, ...desktopBridges]) fs.unlinkSync(target);
    fs.writeFileSync(file, SELECTED_READ_OWNER);
  }
  const bytes = Buffer.from(selected ? SELECTED_READ_OWNER : UNSELECTED_READ_OWNER);
  return { modulePath: READ_OWNER_MODULE, selected, size: bytes.length, sha256: sha256(bytes) };
}

// The normal Linux distribution owns Snapshot. No runtime, test, or
// Read-specific option can turn this on or fall back to the old adapter.
function stagePackagedSnapshotOwnership({ stagingRoot, nativeAction }) {
  const root = fs.realpathSync(stagingRoot);
  if (absent(path.join(root, 'src'))) return null; // inert packaging fixture
  const checked = relative => {
    const file = path.join(root, relative);
    const status = fs.lstatSync(file, {throwIfNoEntry:false});
    requireFact(status?.isFile() && fs.realpathSync(file) === file && status.nlink === 1,
      'selected Snapshot requires regular staged modules');
    return file;
  };
  const marker = checked(SNAPSHOT_OWNER);
  const effect = checked(SELECTED_SNAPSHOT_EFFECT.modulePath);
  const manifests = checked(SNAPSHOT_MANIFESTS);
  requireFact(fs.readFileSync(marker, 'utf8') === UNSELECTED_SNAPSHOT,
    'Snapshot source declaration must be unselected');
  checked(path.join(DIRECTORY, 'installed-actions.json'));
  verifyPackagedOwner(root, nativeAction, 'Snapshot');
  fs.writeFileSync(effect, SELECTED_SNAPSHOT_EFFECT.contents);
  fs.unlinkSync(manifests);
  fs.writeFileSync(marker, SELECTED_SNAPSHOT);
  const bytes = Buffer.from(SELECTED_SNAPSHOT);
  return {modulePath:SNAPSHOT_OWNER, selected:true, size:bytes.length, sha256:sha256(bytes)};
}

// The lifecycle manager is shared, but neither public effect can fall back.
function stageProcessOwnership({ stagingRoot, nativeAction }, modulePath, source, selected, tripwire, action) {
  const root = fs.realpathSync(stagingRoot);
  if (absent(path.join(root, 'src'))) return null; // inert packaging fixture
  const checked = relative => {
    const file = path.join(root, relative);
    const status = fs.lstatSync(file, {throwIfNoEntry:false});
    requireFact(status?.isFile() && fs.realpathSync(file) === file && status.nlink === 1,
      'selected ' + action + ' requires regular staged modules');
    return file;
  };
  const marker = checked(modulePath);
  const effect = checked(tripwire.modulePath);
  requireFact(fs.readFileSync(marker, 'utf8') === source,
    action + ' source declaration must be unselected');
  checked(path.join(DIRECTORY, 'installed-actions.json'));
  verifyPackagedOwner(root, nativeAction, action);
  fs.writeFileSync(effect, tripwire.contents);
  fs.writeFileSync(marker, selected);
  const bytes = Buffer.from(selected);
  return {modulePath, selected:true, size:bytes.length, sha256:sha256(bytes)};
}


function stagePackagedProcessListOwnership(input) {
  return stageProcessOwnership(input, PROCESS_LIST_OWNER, UNSELECTED_PROCESS_LIST, SELECTED_PROCESS_LIST,
    SELECTED_PROCESS_LIST_EFFECT, 'Process List');
}
function stagePackagedProcessReadOwnership(input) {
  return stageProcessOwnership(input, PROCESS_READ_OWNER, UNSELECTED_PROCESS_READ, SELECTED_PROCESS_READ,
    SELECTED_PROCESS_READ_EFFECT, 'Process Read');
}

// The semantic action, shared repository index and workflow metadata have
// separate owners. This import-free module replaces only the lexical handler.
function selectedSearchOwnership(role) {
  requireFact(['linux-x64-npm-rust','linux-x64-deb-rust'].includes(role), 'unexpected installed Search role');
  return "export const INSTALLED_SEARCH_OWNER = '" + role + "';\n" +
    "export function selectSearchHandler() {\n" +
    "  return () => { throw Object.assign(new Error('Legacy Node text Search owner is absent from this package.'), {\n" +
    "    code: 'LEGACY_SEARCH_OWNER_REMOVED', retryable: false\n" +
    "  }); };\n}\n";
}

function stagePackagedSearchOwnership({ stagingRoot, nativeAction, installedSearchOwner }) {
  if (installedSearchOwner === undefined) return null;
  requireFact(installedSearchOwner === 'rust', 'invalid installed Search release role');
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root, nativeAction, 'Search');
  const regular = name => {
    const file = path.join(root, name);
    const info = fs.lstatSync(file, {throwIfNoEntry:false});
    requireFact(info?.isFile() && info.nlink === 1 && (info.mode & 0o111) === 0 && fs.realpathSync(file) === file,
      'selected Search requires regular, private legacy modules before removal');
    return file;
  };
  const declaration = regular(SEARCH_OWNER_MODULE);
  const source = new URL('../src/mcp/installedSearchOwnership.js', import.meta.url);
  requireFact(fs.readFileSync(declaration).equals(fs.readFileSync(source)) &&
    fs.readFileSync(declaration,'utf8').includes("export const INSTALLED_SEARCH_OWNER = 'unselected';"),
  'the staged Search ownership declaration must be unselected and match the source');
  const removable = SELECTED_SEARCH_REMOVED_BRIDGES.map(name => {
    const file = regular(name);
    requireFact(fs.readFileSync(file).equals(fs.readFileSync(new URL('../' + name, import.meta.url))),
      'staged text Search bridge differs from the checked-in owner');
    return file;
  });
  const bytes = Buffer.from(selectedSearchOwnership('linux-x64-npm-rust'));
  for (const file of removable) fs.unlinkSync(file);
  fs.writeFileSync(declaration,bytes);
  return {modulePath:SEARCH_OWNER_MODULE,selected:true,size:bytes.length,sha256:sha256(bytes)};
}

// Only the ordinary Linux x64 owners use these exact bytes. Keep shared
// isolation setup/cleanup and Work history; omit the obsolete command planner,
// launch and fallback classifier. Refuse a changed export shape rather than
// blindly replacing a text range in service code.
function selectedExecEffects() {
  const isolated = 'src/isolatedExecution.js', history = 'src/tools/workHistoryProjection.js';
  const original = name => fs.readFileSync(new URL('../' + name, import.meta.url), 'utf8');
  const parseModule = source => parse(source, {ecmaVersion:'latest',sourceType:'module'}).body;
  const source = original(isolated);
  const removed = parseModule(source).filter(node => node.type === 'ExportNamedDeclaration'
    && node.declaration?.type === 'FunctionDeclaration'
    && ['isolatedDockerArguments','runIsolatedCommand'].includes(node.declaration.id.name));
  requireFact(removed.length === 2, 'expected exactly the two old isolated Exec functions');
  const runtime = removed.reverse().reduce((text,node) => text.slice(0,node.start) + text.slice(node.end),source);
  const wasm = original(history);
  const classifier = parseModule(wasm).find(node => node.type === 'FunctionDeclaration'
    && node.id.name === 'projectReadOnlyExecReceipt');
  const bindings = parseModule(wasm).find(node => node.type === 'ExportNamedDeclaration');
  requireFact(classifier && bindings?.specifiers.map(item => item.local.name).join() ===
    'loadProjection,check,unavailable,WORDS,MAX_MEMORY_BYTES,recoveryProjector,projectReadOnlyExecReceipt' && classifier.end < bindings.start
    && !wasm.slice(classifier.end,bindings.start).trim(),
  'the shared history projection contract changed');
  const projection = wasm.slice(0,classifier.start) + 'export { loadProjection, check, unavailable, WORDS, MAX_MEMORY_BYTES, recoveryProjector };\n' + wasm.slice(bindings.end);
  requireFact(!/\b(?:isolatedDockerArguments|runIsolatedCommand)\b/.test(runtime)
    && !/\bprojectReadOnlyExecReceipt\b/.test(projection), 'legacy Exec effect survived');
  parseModule(runtime);
  parseModule(projection);
  return [
    {modulePath:'src/bridge/execOwner.js',contents:"export { executeCommand, projectReceipt } from '../mcp/installedExec.js';\n"},
    {modulePath:isolated,contents:runtime},
    {modulePath:history,contents:projection}
  ];
}

const DIAGNOSTICS_ACTION = 'src/bridge/diagnosticsRunner.js';
const SELECTED_DIAGNOSTICS = "export { relaiDiagnosticsRun } from '../mcp/installedDiagnostics.js';\n";

// The same registered handler receives explicit and inferred diagnostics.
// Replace the entire historical selection, launch and parser implementation.
function stagePackagedDiagnosticsOwnership({stagingRoot, nativeAction}) {
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root, nativeAction, 'Diagnostics');
  const target = path.join(root, DIAGNOSTICS_ACTION);
  const before = fs.lstatSync(target);
  requireFact(before.isFile() && before.nlink === 1 && !(before.mode & 0o111) && fs.realpathSync(target) === target
    && fs.readFileSync(target).equals(fs.readFileSync(new URL('../' + DIAGNOSTICS_ACTION, import.meta.url))),
  'unexpected staged Diagnostics owner');
  fs.writeFileSync(target, SELECTED_DIAGNOSTICS);
  return { selected:true, modulePath:DIAGNOSTICS_ACTION, owner:'relai-mcp' };
}

const CHECKS_ACTION = 'src/bridge/validation.js';
const SELECTED_CHECKS = "export { relaiVerify } from '../mcp/installedChecks.js';\nexport { hasRequestedChecks } from './validationChecks.js';\n";

function stagePackagedChecksOwnership({stagingRoot, nativeAction}) {
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root, nativeAction, 'Checks');
  const target = path.join(root, CHECKS_ACTION);
  const before = fs.lstatSync(target);
  requireFact(before.isFile() && before.nlink === 1 && !(before.mode & 0o111) && fs.realpathSync(target) === target
    && fs.readFileSync(target).equals(fs.readFileSync(new URL('../' + CHECKS_ACTION, import.meta.url))),
  'unexpected staged Checks owner');
  fs.writeFileSync(target, SELECTED_CHECKS);
  return { selected:true, modulePath:CHECKS_ACTION, owner:'relai-mcp' };
}

const UI_STOP = 'src/computer/uiStopOwner.js';
const SELECTED_UI_STOP = "export { uiConsole, uiInteract, uiNavigate, uiNetwork, uiReload, uiScreenshot, uiSnapshot, uiStart, uiStop, uiViewport } from '../mcp/installedUiStop.js';\n";

// The stock UI coordinator imports the same policy used at startup.
// Compare only against the exact compiler rewrite of that import.
function compiledUiCoordinator(source) {
  requireFact(sha256(source) === '7d3e6a0111f52e6d9ad6432b7a9b4eb1ed6f771c1e801fdde139a3f72c20ef14',
    'unexpected UI source');
  return Buffer.from(source.toString('utf8').replace(
    "import { MAX_SNAPSHOT_CHARS, boundText, clampInteger, normalizeViewport, resolveUiRoute, timeoutFor } from './webPolicy.ts';",
    'import { MAX_SNAPSHOT_CHARS, boundText, clampInteger, normalizeViewport, resolveUiRoute, timeoutFor } from "./webPolicy.runtime.js";'));
}

function stagePackagedUiStopOwnership(options) {
  return stagePackagedRegistration(options,UI_STOP,SELECTED_UI_STOP,'UI Stop');
}

const BROWSER_STATUS = 'src/browser/statusOwner.js';
const SELECTED_BROWSER_STATUS = "export { browserStatus } from '../mcp/installedBrowserStatus.js';\n";

function stagePackagedBrowserStatusOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_STATUS,SELECTED_BROWSER_STATUS,'Browser status');
}

const BROWSER_STOP = 'src/browser/stopOwner.js';
const SELECTED_BROWSER_STOP = "export { browserStop } from '../mcp/installedBrowserStop.js';\n";

function stagePackagedBrowserStopOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_STOP,SELECTED_BROWSER_STOP,'Browser Stop');
}

const BROWSER_INTERACT = 'src/browser/interactOwner.js';
const SELECTED_BROWSER_INTERACT = "export { browserInteract } from '../mcp/installedBrowserInteract.js';\n";

function stagePackagedBrowserInteractOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_INTERACT,SELECTED_BROWSER_INTERACT,'Browser Interact');
}

const BROWSER_TABS = 'src/browser/tabsOwner.js';
const SELECTED_BROWSER_TABS = "export { browserTabs } from '../mcp/installedBrowserTabs.js';\n";

function stagePackagedBrowserTabsOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_TABS,SELECTED_BROWSER_TABS,'Browser tabs');
}

const BROWSER_OPEN_TAB = 'src/browser/openTabOwner.js';
const SELECTED_BROWSER_OPEN_TAB = "export { browserOpenTab } from '../mcp/installedBrowserOpenTab.js';\n";

function stagePackagedBrowserOpenTabOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_OPEN_TAB,SELECTED_BROWSER_OPEN_TAB,'Browser Open Tab');
}

const BROWSER_CLOSE_TAB = 'src/browser/closeTabOwner.js';
const SELECTED_BROWSER_CLOSE_TAB = "export { browserCloseTab } from '../mcp/installedBrowserCloseTab.js';\n";

function stagePackagedBrowserCloseTabOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_CLOSE_TAB,SELECTED_BROWSER_CLOSE_TAB,'Browser Close Tab');
}

const BROWSER_HANDOFF = 'src/browser/handoffOwner.js';
const SELECTED_BROWSER_HANDOFF = "export { browserHandoff } from '../mcp/installedBrowserHandoff.js';\n";

function stagePackagedBrowserHandoffOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_HANDOFF,SELECTED_BROWSER_HANDOFF,'Browser handoff');
}

const BROWSER_NAVIGATE = 'src/browser/navigateOwner.js';
const SELECTED_BROWSER_NAVIGATE = "export { browserNavigate } from '../mcp/installedBrowserNavigate.js';\n";

// Only the npm compiler's two deterministic import rewrites are accepted.
// Never derive the expected bytes from the mutable stage.
function compiledBrowserNavigate(source) {
  requireFact(sha256(source) === 'a3e1d47a8cb6339cc0f378618311fac952a63782424b2737f6770a81727dc8bf',
    'unexpected Browser navigate source');
  return Buffer.from(source.toString('utf8')
    .replace("'../abortablePromise.ts'", '"../abortablePromise.runtime.js"')
    .replace("'../computer/webPolicy.ts'", '"../computer/webPolicy.runtime.js"'));
}

function stagePackagedBrowserNavigateOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_NAVIGATE,SELECTED_BROWSER_NAVIGATE,'Browser navigate');
}

const BROWSER_SNAPSHOT = 'src/browser/snapshotOwner.js';
const SELECTED_BROWSER_SNAPSHOT = "export { browserSnapshot } from '../mcp/installedBrowserSnapshot.js';\n";

function stagePackagedBrowserSnapshotOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_SNAPSHOT,SELECTED_BROWSER_SNAPSHOT,'Browser Snapshot');
}

const BROWSER_RESUME = 'src/browser/resumeOwner.js';
const SELECTED_BROWSER_RESUME = "export { browserResume } from '../mcp/installedBrowserResume.js';\n";

function stagePackagedBrowserResumeOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_RESUME,SELECTED_BROWSER_RESUME,'Browser resume');
}

const BROWSER_START = 'src/browser/startOwner.js';
const SELECTED_BROWSER_START = "export { browserStart } from '../mcp/installedBrowserStart.js';\n";

function compiledBrowserStart(source) {
  requireFact(sha256(source) === 'd2d85849adaec05ab8d3337a7ca87cd80c3c2e0aad75923cf65055e8c76e0fce',
    'unexpected Browser Start source');
  return Buffer.from(source.toString('utf8')
    .replace("'../computer/webPolicy.ts'", '"../computer/webPolicy.runtime.js"')
    .replace("'./browserProfile.ts'", '"./browserProfile.runtime.js"'));
}

function stagePackagedBrowserStartOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_START,SELECTED_BROWSER_START,'Browser Start');
}

const BROWSER_DOWNLOAD = 'src/browser/downloadOwner.js';
const SELECTED_BROWSER_DOWNLOAD = "export { browserDownload } from '../mcp/installedBrowserDownload.js';\n";

function stagePackagedBrowserDownloadOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_DOWNLOAD,SELECTED_BROWSER_DOWNLOAD,'Browser download');
}

const BROWSER_UPLOAD = 'src/browser/uploadOwner.js';
const SELECTED_BROWSER_UPLOAD = "export { browserUpload } from '../mcp/installedBrowserUpload.js';\n";

function stagePackagedBrowserUploadOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_UPLOAD,SELECTED_BROWSER_UPLOAD,'Browser Upload');
}

const BROWSER_SCREENSHOT = 'src/browser/screenshotOwner.js';
const SELECTED_BROWSER_SCREENSHOT = "export { browserScreenshot } from '../mcp/installedBrowserScreenshot.js';\n";

function stagePackagedBrowserScreenshotOwnership(options) {
  return stagePackagedRegistration(options,BROWSER_SCREENSHOT,SELECTED_BROWSER_SCREENSHOT,'Browser screenshot');
}

const COMPUTER_STATUS = 'src/computer/statusOwner.js';
const SELECTED_COMPUTER_STATUS = "export { computerStatus, computerStop, computerApp } from '../mcp/installedComputerStatus.js';\n"
  + "export async function renderComputerStatus() { throw new Error('LEGACY_COMPUTER_STATUS_OWNER_REMOVED'); }\n";

function stagePackagedComputerStatusOwnership({stagingRoot,nativeAction}) {
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root,nativeAction,'Computer status');
  const target = path.join(root,COMPUTER_STATUS);
  const before = fs.lstatSync(target);
  requireFact(before.isFile() && before.nlink === 1 && !(before.mode & 0o111) && fs.realpathSync(target) === target
    && fs.readFileSync(target).equals(fs.readFileSync(new URL('../' + COMPUTER_STATUS,import.meta.url))),
  'unexpected staged Computer status owner');
  fs.writeFileSync(target,SELECTED_COMPUTER_STATUS);
  return {selected:true,modulePath:COMPUTER_STATUS,owner:'relai-mcp'};
}

const COMPUTER_DISPLAYS = 'src/computer/displaysOwner.js';
const SELECTED_COMPUTER_DISPLAYS = "export { computerDisplays } from '../mcp/installedComputerDisplays.js';\n";

function stagePackagedComputerDisplaysOwnership(options) {
  return stagePackagedRegistration(options,COMPUTER_DISPLAYS,SELECTED_COMPUTER_DISPLAYS,'Computer Displays');
}

const COMPUTER_BATCH = 'src/computer/batchOwner.js';
const SELECTED_COMPUTER_BATCH = "export { computerBatch } from '../mcp/installedComputerBatch.js';\n";

function stagePackagedComputerBatchOwnership(options) {
  return stagePackagedRegistration(options,COMPUTER_BATCH,SELECTED_COMPUTER_BATCH,'Computer Batch');
}

const DRAFT_PR = 'src/repo/publicDraftPr.js';
const SELECTED_DRAFT_PR = "export { draftPr } from '../mcp/installedDraftPr.js';\n";

function stagePackagedDraftPrOwnership(options) {
  return stagePackagedRegistration(options,DRAFT_PR,SELECTED_DRAFT_PR,'Local PR draft');
}

const PUSH = 'src/repo/publicPush.js';
const SELECTED_PUSH = "export { pushBranch } from '../mcp/installedPush.js';\n";

function stagePackagedPushOwnership(options) {
  return stagePackagedRegistration(options,PUSH,SELECTED_PUSH,'Git Push');
}

const COMMIT = 'src/repo/publicCommit.js';
const SELECTED_COMMIT = "export { commit } from '../mcp/installedCommit.js';\n";

// The npm runtime compiler rewrites this one TypeScript import in the
// legacy coordinator. Derive the exact expected bytes only from this
// checkout, never by normalizing the staged file being verified.
function compiledCommitCoordinator(source) {
  requireFact(sha256(source) === '01dbb98a6052b27354aba5f01da8eddd2e1f70f1d470e550997e1856c99ef263',
    'unexpected Local commit source');
  return Buffer.from(source.toString('utf8').replace(
    "import { beginGitIndexTransaction } from './gitIndexTransaction.ts';",
    'import { beginGitIndexTransaction } from "./gitIndexTransaction.runtime.js";'));
}

function stagePackagedCommitOwnership(options) {
  return stagePackagedRegistration(options,COMMIT,SELECTED_COMMIT,'Local commit');
}

const RESTORE = 'src/bridge/restore.js';
const SELECTED_RESTORE = "export { relaiRestorePaths } from '../mcp/installedRestore.js';\n";

function stagePackagedRestoreOwnership(options) {
  return stagePackagedRegistration(options,RESTORE,SELECTED_RESTORE,'Restore');
}

const EDIT_OWNER = 'src/bridge/editOwner.js';
const SELECTED_EDIT_OWNER = "export { executeEdit } from '../mcp/installedEdit.js';\n";

function stagePackagedEditOwnership(options) {
  return stagePackagedRegistration(options,EDIT_OWNER,SELECTED_EDIT_OWNER,'Edit');
}

const INSPECT_READINESS = 'src/repository/intelligence/publicReadiness.js';
const SELECTED_READINESS = "export { inspectReadiness } from '../../mcp/installedInspectReadiness.js';\n";

const INSPECT_SYMBOL = 'src/repository/intelligence/publicSymbol.js';
const SELECTED_SYMBOL = "export { inspectSymbol } from '../../mcp/installedInspectSymbol.js';\n";

const INSPECT_TRACE = 'src/repository/intelligence/publicTrace.js';
const SELECTED_TRACE = "export { inspectTrace } from '../../mcp/installedInspectTrace.js';\n";

const INSPECT_HOVER = 'src/repository/intelligence/publicHover.js';
const SELECTED_HOVER = "export { inspectHover } from '../../mcp/installedInspectHover.js';\n";
const INSPECT_REFERENCES = 'src/repository/intelligence/publicReferences.js';
const SELECTED_REFERENCES = "export { inspectReferences } from '../../mcp/installedInspectReferences.js';\n";

const INSPECT_DEFINITION = 'src/repository/intelligence/publicDefinition.js';
const SELECTED_DEFINITION = "export { inspectDefinition } from '../../mcp/installedInspectHover.js';\n";

const INSPECT_IMPLEMENTATION = 'src/repository/intelligence/publicImplementation.js';
const SELECTED_IMPLEMENTATION = "export { inspectImplementation } from '../../mcp/installedInspectHover.js';\n";

const INSPECT_IMPACT = 'src/repository/intelligence/publicImpact.js';
const SELECTED_IMPACT = "export { inspectImpact } from '../../mcp/installedInspectImpact.js';\n";

const INSPECT_RELATED = 'src/repository/intelligence/publicRelated.js';
const SELECTED_RELATED = "export { inspectRelated } from '../../mcp/installedInspectRelated.js';\n";

const INSPECT_ARCHITECTURE = 'src/repository/intelligence/publicArchitecture.js';
const SELECTED_ARCHITECTURE = "export { inspectArchitecture } from '../../mcp/installedInspectArchitecture.js';\n";
const COMPOSE = 'src/tools/composition.js';
const SELECTED_COMPOSE = "export { composeTools } from '../mcp/installedCompose.js';\n";
const INSPECT_AUDIT = 'src/repository/intelligence/publicAudit.js';
const SEARCH_SEMANTIC = 'src/repository/intelligence/publicSemantic.js';
const SELECTED_AUDIT = "export { inspectAudit } from '../../mcp/installedInspectAudit.js';\n";
const SELECTED_SEMANTIC = "export { runSemanticSearch } from '../../mcp/installedSemanticSearch.js';\n";

function stagePackagedInspectReadinessOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_READINESS,SELECTED_READINESS,'Inspect readiness');
}

function stagePackagedInspectSymbolOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_SYMBOL,SELECTED_SYMBOL,'Inspect symbol');
}

function stagePackagedInspectTraceOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_TRACE,SELECTED_TRACE,'Inspect trace');
}

function stagePackagedInspectHoverOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_HOVER,SELECTED_HOVER,'Inspect hover');
}

function stagePackagedInspectReferencesOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_REFERENCES,SELECTED_REFERENCES,'Inspect references');
}

function stagePackagedInspectDefinitionOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_DEFINITION,SELECTED_DEFINITION,'Inspect definition');
}

function stagePackagedInspectImplementationOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_IMPLEMENTATION,SELECTED_IMPLEMENTATION,'Inspect implementation');
}

function stagePackagedInspectImpactOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_IMPACT,SELECTED_IMPACT,'Inspect impact');
}

function stagePackagedInspectRelatedOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_RELATED,SELECTED_RELATED,'Inspect related');
}

function stagePackagedInspectArchitectureOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_ARCHITECTURE,SELECTED_ARCHITECTURE,'Inspect architecture');
}

function stagePackagedComposeOwnership(options) {
  return stagePackagedRegistration(options,COMPOSE,SELECTED_COMPOSE,'Compose');
}

function stagePackagedInspectAuditOwnership(options) {
  return stagePackagedRegistration(options,INSPECT_AUDIT,SELECTED_AUDIT,'Inspect audit');
}

function stagePackagedSemanticSearchOwnership(options) {
  return stagePackagedRegistration(options,SEARCH_SEMANTIC,SELECTED_SEMANTIC,'Semantic search');
}

function stagePackagedRegistration({stagingRoot,nativeAction},modulePath,registration,label) {
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root,nativeAction,label);
  const target = path.join(root,modulePath);
  const before = fs.lstatSync(target);
  const source = fs.readFileSync(new URL('../' + modulePath,import.meta.url));
  const expected = modulePath === COMMIT ? compiledCommitCoordinator(source)
    : modulePath === UI_STOP ? compiledUiCoordinator(source)
    : modulePath === BROWSER_NAVIGATE ? compiledBrowserNavigate(source)
    : modulePath === BROWSER_START ? compiledBrowserStart(source)
    : modulePath === BROWSER_SNAPSHOT ? Buffer.from(source.toString('utf8').replace(
      "'../computer/webPolicy.ts'",JSON.stringify('../computer/webPolicy.runtime.js'))) : source;
  requireFact(before.isFile() && before.nlink === 1 && !(before.mode & 0o111) && fs.realpathSync(target) === target
    && fs.readFileSync(target).equals(expected),
  'unexpected staged ' + label + ' owner');
  fs.writeFileSync(target,registration);
  return {selected:true,modulePath,owner:'relai-mcp'};
}

const HTTP_ACTION = 'src/bridge/httpProbe.js';
const HTTP_PROJECTOR = 'src/bridge/legacyHttpHealth.js';
const HTTP_EFFECTS = [
  [HTTP_ACTION,"export { relaiHttpProbe } from '../mcp/installedHttpProbe.js';\n"],
  [HTTP_PROJECTOR,"export function bindHealthProjection() { return () => { throw new Error('LEGACY_HTTP_PROBE_OWNER_REMOVED'); }; }\n"]
];

function stagePackagedHttpProbeOwnership({stagingRoot,nativeAction}) {
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root,nativeAction,'HTTP probe');
  // Reject partial, linked, altered, or already-selected source before either write.
  for (const [relative] of HTTP_EFFECTS) {
    const file = path.join(root,relative), info = fs.lstatSync(file);
    requireFact(info.isFile() && info.nlink === 1 && !(info.mode & 0o111) && fs.realpathSync(file) === file
      && fs.readFileSync(file).equals(fs.readFileSync(new URL('../' + relative, import.meta.url))),
    'unexpected staged HTTP probe owner');
  }
  for (const [relative,contents] of HTTP_EFFECTS) fs.writeFileSync(path.join(root,relative),contents);
  return {selected:true,modulePath:HTTP_ACTION,owner:'relai-mcp'};
}

function stagePackagedExecOwnership({stagingRoot,nativeAction}) {
  const root = fs.realpathSync(stagingRoot);
  const owner = path.join(root,DIRECTORY,'relai-mcp');
  verifyPackagedOwner(root,nativeAction,'Exec');
  requireFact(fs.realpathSync(owner) === owner,'selected Exec requires a canonical executable path');
  const files = selectedExecEffects().map(({modulePath,contents}) => {
    const file = path.join(root,modulePath);
    requireFact(fs.lstatSync(file).isFile() && fs.realpathSync(file) === file
      && fs.readFileSync(file).equals(fs.readFileSync(new URL('../' + modulePath, import.meta.url))),
    'unexpected staged legacy Exec owner');
    return {file,contents};
  });
  for (const {file,contents} of files) fs.writeFileSync(file,contents);
  return {selected:true, modulePath:'src/bridge/execOwner.js', owner:'relai-mcp'};
}

const HISTORY_MODULE = 'src/mcp/installedWorkHistoryOwnership.js';
const HISTORY_UNSELECTED = "export const INSTALLED_WORK_HISTORY_OWNER = 'unselected';\n"
  + 'export { workspaceHistory } from "../tools/history.runtime.js";\n';
const HISTORY_REMOVED = ['src/tools/history.runtime.js', 'src/tools/legacyHistoryProjection.js'];
const HISTORY_SELECTED = "export const INSTALLED_WORK_HISTORY_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function workspaceHistory(config, args, context) {\n"
  + "  const { invokeInstalledWorkHistory } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledWorkHistory(config, args, context);\n}\n";

// Existing Work scheduling stays in the host. Neither the paginated query
// implementation nor the action-specific Wasm adapter ships in this role.
// Recovery and Exec still use the common Wasm asset and must keep it.
function stagePackagedHistoryOwnership({ stagingRoot, nativeAction }) {
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root, nativeAction, 'Work History');
  const regular = relative => {
    const file = path.join(root,relative);
    const info = fs.lstatSync(file,{throwIfNoEntry:false});
    requireFact(info?.isFile() && info.nlink === 1 && (info.mode & 0o111) === 0 && fs.realpathSync(file) === file,
      'selected Work History requires regular staged modules');
    return file;
  };
  const marker = regular(HISTORY_MODULE);
  const files = HISTORY_REMOVED.map(regular);
  requireFact(fs.readFileSync(marker,'utf8') === HISTORY_UNSELECTED
    && absent(path.join(root,'src/tools/history.ts'))
    && fs.readFileSync(files[0],'utf8').includes('function workspaceHistory(')
    && fs.readFileSync(files[1]).equals(fs.readFileSync(new URL('../' + HISTORY_REMOVED[1],import.meta.url)))
    && fs.readFileSync(regular('src/mcp/installedRustActions.runtime.js'),'utf8').includes('function invokeInstalledWorkHistory('),
  'staged Work History receipt does not match its owner');
  for (const file of files) fs.unlinkSync(file);
  const bytes = Buffer.from(HISTORY_SELECTED);
  fs.writeFileSync(marker,bytes);
  return {modulePath:HISTORY_MODULE,selected:true,size:bytes.length,sha256:sha256(bytes)};
}

const GOAL_STATUS_MODULE = 'src/mcp/installedGoalStatusOwnership.js';
const GOAL_STATUS_RETIRED = 'src/tools/legacyGoalStatus.js';
const GOAL_STATUS_UNSELECTED = "export const INSTALLED_GOAL_STATUS_OWNER = 'unselected';\n"
  + "export { goalStatus } from '../tools/legacyGoalStatus.js';\n";
const GOAL_STATUS_SELECTED = "export const INSTALLED_GOAL_STATUS_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function goalStatus(config, args, context) {\n"
  + "  const { invokeInstalledGoalStatus } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledGoalStatus(config, args, context);\n}\n";

const GOAL_PAUSE_MODULE = 'src/mcp/installedGoalPauseOwnership.js';
const GOAL_PAUSE_RETIRED = 'src/tools/legacyGoalPause.js';
const GOAL_PAUSE_UNSELECTED = "export const INSTALLED_GOAL_PAUSE_OWNER = 'unselected';\n"
  + "export { pauseGoal } from '../tools/legacyGoalPause.js';\n";
const GOAL_PAUSE_SELECTED = "export const INSTALLED_GOAL_PAUSE_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function pauseGoal(config, args, context) {\n"
  + "  const { invokeInstalledGoalPause } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledGoalPause(config, args, context);\n}\n";

const GOAL_STOP_MODULE = 'src/mcp/installedGoalStopOwnership.js';
const GOAL_STOP_RETIRED = 'src/tools/legacyGoalStop.js';
const GOAL_STOP_UNSELECTED = "export const INSTALLED_GOAL_STOP_OWNER = 'unselected';\n"
  + "export { stopGoal } from '../tools/legacyGoalStop.js';\n";
const GOAL_STOP_SELECTED = "export const INSTALLED_GOAL_STOP_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function stopGoal(config, args, context) {\n"
  + "  const { invokeInstalledGoalStop } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledGoalStop(config, args, context);\n}\n";

const GOAL_RESUME_MODULE = 'src/mcp/installedGoalResumeOwnership.js';
const GOAL_RESUME_RETIRED = 'src/tools/legacyGoalResume.js';
const GOAL_RESUME_UNSELECTED = "export const INSTALLED_GOAL_RESUME_OWNER = 'unselected';\n"
  + "export { resumeGoal } from '../tools/legacyGoalResume.js';\n";
const GOAL_RESUME_SELECTED = "export const INSTALLED_GOAL_RESUME_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function resumeGoal(config, args, context) {\n"
  + "  const { invokeInstalledGoalResume } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledGoalResume(config, args, context);\n}\n";

const GOAL_UPDATE_MODULE = 'src/mcp/installedGoalUpdateOwnership.js';
const GOAL_UPDATE_RETIRED = 'src/tools/legacyGoalUpdate.js';
const GOAL_UPDATE_UNSELECTED = "export const INSTALLED_GOAL_UPDATE_OWNER = 'unselected';\n"
  + "export { updateGoal } from '../tools/legacyGoalUpdate.js';\n";
const GOAL_UPDATE_SELECTED = "export const INSTALLED_GOAL_UPDATE_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function updateGoal(config, args, context) {\n"
  + "  const { invokeInstalledGoalUpdate } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledGoalUpdate(config, args, context);\n}\n";

// Begin and the monitor retain the shared controller. Only the
// public status effect disappears; the selected queue has no fallback.
function stagePackagedGoalStatusOwnership({stagingRoot,nativeAction}) {
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root,nativeAction,'Goal Status');
  const regular = name => {
    const file = path.join(root,name);
    const info = fs.lstatSync(file,{throwIfNoEntry:false});
    requireFact(info?.isFile() && info.nlink === 1 && (info.mode & 0o111) === 0 && fs.realpathSync(file) === file,
      'selected Goal Status requires regular staged modules');
    return file;
  };
  const marker = regular(GOAL_STATUS_MODULE);
  const legacy = regular(GOAL_STATUS_RETIRED);
  requireFact(fs.readFileSync(marker,'utf8') === GOAL_STATUS_UNSELECTED
    && fs.readFileSync(legacy).equals(fs.readFileSync(new URL('../' + GOAL_STATUS_RETIRED,import.meta.url)))
    && fs.readFileSync(regular('src/mcp/installedRustActions.runtime.js'),'utf8').includes('function invokeInstalledGoalStatus('),
  'staged Goal Status receipt does not match its owner');
  const bytes = Buffer.from(GOAL_STATUS_SELECTED);
  fs.unlinkSync(legacy);
  fs.writeFileSync(marker,bytes);
  return {modulePath:GOAL_STATUS_MODULE,selected:true,size:bytes.length,sha256:sha256(bytes)};
}

const RESULT_MODULE = 'src/mcp/installedWorkResultOwnership.js';
const RESULT_RETIRED = 'src/tools/legacyOperationResult.js';
const RESULT_UNSELECTED = "export const INSTALLED_WORK_RESULT_OWNER = 'unselected';\n"
  + "export { operationResult } from '../tools/legacyOperationResult.js';\n";
const RESULT_SELECTED = "export const INSTALLED_WORK_RESULT_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function operationResult(config, args, context) {\n"
  + "  const { invokeInstalledWorkResult } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledWorkResult(config, args, context);\n}\n";

const WORK_STATUS_MODULE = 'src/mcp/installedWorkStatusOwnership.js';
const WORK_STATUS_RETIRED = 'src/tools/legacyWorkStatus.js';
const WORK_STATUS_UNSELECTED = "export const INSTALLED_WORK_STATUS_OWNER = 'unselected';\n"
  + "export { relaiStatus } from '../tools/legacyWorkStatus.js';\n";
const WORK_STATUS_SELECTED = "export const INSTALLED_WORK_STATUS_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function relaiStatus(config, args, context) {\n"
  + "  const { invokeInstalledWorkStatus } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledWorkStatus(config, args, context);\n}\n";

const PROCESS_WRITE_MODULE = 'src/mcp/installedProcessWriteOwnership.js';
const PROCESS_WRITE_RETIRED = 'src/bridge/legacyProcessWrite.js';
const PROCESS_WRITE_UNSELECTED = "export const INSTALLED_PROCESS_WRITE_OWNER = 'unselected';\n"
  + "export { legacyProcessWrite } from '../bridge/legacyProcessWrite.js';\n";
const PROCESS_WRITE_SELECTED = "export const INSTALLED_PROCESS_WRITE_OWNER = 'linux-x64-npm-rust';\n"
  + "export const legacyProcessWrite = undefined;\n";
const PROCESS_START_MODULE = 'src/mcp/installedProcessStartOwnership.js';
const PROCESS_START_RETIRED = 'src/bridge/legacyProcessStart.js';
const PROCESS_START_UNSELECTED = "export const INSTALLED_PROCESS_START_OWNER = 'unselected';\n"
  + "export { legacyProcessStart } from '../bridge/legacyProcessStart.js';\n";
const PROCESS_START_SELECTED = "export const INSTALLED_PROCESS_START_OWNER = 'linux-x64-npm-rust';\n"
  + "export const legacyProcessStart = undefined;\n";
const PROCESS_STOP_MODULE = 'src/mcp/installedProcessStopOwnership.js';
const PROCESS_STOP_RETIRED = 'src/bridge/legacyProcessStop.js';
const PROCESS_STOP_UNSELECTED = "export const INSTALLED_PROCESS_STOP_OWNER = 'unselected';\n"
  + "export { legacyProcessStop } from '../bridge/legacyProcessStop.js';\n";
const PROCESS_STOP_SELECTED = "export const INSTALLED_PROCESS_STOP_OWNER = 'linux-x64-npm-rust';\n"
  + "export const legacyProcessStop = undefined;\n";

const WORK_BEGIN_MODULE = 'src/mcp/installedWorkBeginOwnership.js';
const WORK_BEGIN_RETIRED = 'src/tools/legacyWorkBegin.js';
const WORK_BEGIN_UNSELECTED = "export const INSTALLED_WORK_BEGIN_OWNER = 'unselected';\n"
  + "export { consumeWorkBegin } from '../tools/legacyWorkBegin.js';\n";
const WORK_BEGIN_SELECTED = "export const INSTALLED_WORK_BEGIN_OWNER = 'linux-x64-npm-rust';\n"
  + "export function consumeWorkBegin(_args, context) {\n"
  + "  return context.requestTaskContext.consumeBegin(context);\n}\n";

const WORK_PLAN_MODULE = 'src/mcp/installedWorkPlanOwnership.js';
const WORK_PLAN_RETIRED = 'src/tools/legacyWorkPlan.js';
const WORK_PLAN_UNSELECTED = "export const INSTALLED_WORK_PLAN_OWNER = 'unselected';\n"
  + "export { taskPlanHandler } from '../tools/legacyWorkPlan.js';\n";
const WORK_PLAN_SELECTED = "export const INSTALLED_WORK_PLAN_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function taskPlanHandler(config, args, context) {\n"
  + "  const { invokeInstalledWorkPlan } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledWorkPlan(config, args, context);\n}\n";

function stagePackagedGoalPauseOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Goal Pause', modulePath:GOAL_PAUSE_MODULE,
    retired:GOAL_PAUSE_RETIRED, unselected:GOAL_PAUSE_UNSELECTED, selected:GOAL_PAUSE_SELECTED, hook:'invokeInstalledGoalPause' });
}

function stagePackagedGoalStopOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Goal Stop', modulePath:GOAL_STOP_MODULE,
    retired:GOAL_STOP_RETIRED, unselected:GOAL_STOP_UNSELECTED, selected:GOAL_STOP_SELECTED, hook:'invokeInstalledGoalStop' });
}

function stagePackagedGoalResumeOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Goal Resume', modulePath:GOAL_RESUME_MODULE,
    retired:GOAL_RESUME_RETIRED, unselected:GOAL_RESUME_UNSELECTED, selected:GOAL_RESUME_SELECTED, hook:'invokeInstalledGoalResume' });
}

function stagePackagedGoalUpdateOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Goal Update', modulePath:GOAL_UPDATE_MODULE,
    retired:GOAL_UPDATE_RETIRED, unselected:GOAL_UPDATE_UNSELECTED, selected:GOAL_UPDATE_SELECTED, hook:'invokeInstalledGoalUpdate' });
}

const WORK_CONTEXT_MODULE = 'src/mcp/installedWorkContextOwnership.js';
const WORK_CONTEXT_RETIRED = 'src/tools/legacyWorkContext.js';
const WORK_CONTEXT_UNSELECTED = "export const INSTALLED_WORK_CONTEXT_OWNER = 'unselected';\n"
  + "export { taskContextHandler } from '../tools/legacyWorkContext.js';\n";
const WORK_CONTEXT_SELECTED = "export const INSTALLED_WORK_CONTEXT_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function taskContextHandler(config, args, context) {\n"
  + "  const { invokeInstalledWorkContext } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledWorkContext(config, args, context);\n}\n";

const WORK_STOP_MODULE = 'src/mcp/installedWorkStopOwnership.js';
const WORK_STOP_RETIRED = 'src/tools/legacyWorkStop.js';
const WORK_STOP_UNSELECTED = "export const INSTALLED_WORK_STOP_OWNER = 'unselected';\n"
  + "export { stopTaskOperations } from '../tools/legacyWorkStop.js';\n";
const WORK_STOP_SELECTED = "export const INSTALLED_WORK_STOP_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function stopTaskOperations(config, args, context) {\n"
  + "  const { invokeInstalledWorkStop } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledWorkStop(config, args, context);\n}\n";

const WORK_CANCEL_MODULE = 'src/mcp/installedWorkCancelOwnership.js';
const WORK_CANCEL_RETIRED = 'src/tools/legacyWorkCancel.js';
const WORK_CANCEL_UNSELECTED = "export const INSTALLED_WORK_CANCEL_OWNER = 'unselected';\n"
  + "export { cancelTask } from '../tools/legacyWorkCancel.js';\n";
const WORK_CANCEL_SELECTED = "export const INSTALLED_WORK_CANCEL_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function cancelTask(config, args, context) {\n"
  + "  const { invokeInstalledWorkCancel } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledWorkCancel(config, args, context);\n}\n";

const WORK_FINISH_MODULE = 'src/mcp/installedWorkFinishOwnership.js';
const WORK_FINISH_RETIRED = 'src/tools/legacyWorkFinish.js';
const WORK_FINISH_UNSELECTED = "export const INSTALLED_WORK_FINISH_OWNER = 'unselected';\n"
  + "export { completeTask } from '../tools/legacyWorkFinish.js';\n";
const WORK_FINISH_SELECTED = "export const INSTALLED_WORK_FINISH_OWNER = 'linux-x64-npm-rust';\n"
  + "export async function completeTask(config, args, context) {\n"
  + "  const { invokeInstalledWorkFinish } = await import('./installedRustActions.runtime.js');\n"
  + "  return invokeInstalledWorkFinish(config, args, context);\n}\n";

function stagePackagedResultOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Work Result', modulePath:RESULT_MODULE,
    retired:RESULT_RETIRED, unselected:RESULT_UNSELECTED, selected:RESULT_SELECTED, hook:'invokeInstalledWorkResult' });
}

const WORK_STATUS_ADAPTER = 'src/nativeOrdinaryRead.js';

// The old Status adapter was the only caller of the finite Work Summary
// operation. Selected npm Read also trips the old named-skill and artifact
// entrypoints; only those adapters, never the shared launcher, disappear.
function workStatusAdapterPayloads({compiled = true, retireReadAdapters = false} = {}) {
  requireFact(compiled || !retireReadAdapters, 'Read adapter retirement requires selected npm Read');
  const input = fs.readFileSync(new URL('../' + WORK_STATUS_ADAPTER, import.meta.url), 'utf8');
  const body = parse(input, {ecmaVersion:'latest',sourceType:'module'}).body;
  // Only npm rewrites the checked-in TypeScript import specifiers.
  const imports = !compiled ? [] : body.filter(node => node.type === 'ImportDeclaration' && node.source.value.endsWith('.ts'))
    .map(({source}) => [source.start, source.end, JSON.stringify(source.value.slice(0,-3) + '.runtime.js')]);
  const apply = edits => edits.sort(([a],[b]) => b-a).reduce((source,[start,end,text]) =>
    source.slice(0,start) + text + source.slice(end), input);
  const original = apply([...imports]);
  const constants = new Set(['MAX_WORK_SUMMARY_BYTES','WORK_SUMMARY_KEYS']);
  const functions = new Set(['nativeWorkSummaryAvailable','projectNativeWorkSummary']);
  const exported = new Set(functions);
  const limits = [];
  if (retireReadAdapters) {
    constants.add('MAX_PROJECT_SKILL').add('SKILL_BOUNDARY').add('MAX_ARTIFACT');
    functions.add('projectSkillResult').add('readAdmittedNativeProjectSkill')
      .add('withPinnedOrdinarySource').add('canonicalBlob').add('readAdmittedNativeArtifact');
    exported.add('readAdmittedNativeProjectSkill').add('readAdmittedNativeArtifact');
    const runHelper = body.find(node => node.type === 'FunctionDeclaration' && node.id.name === 'runHelper');
    const limit = runHelper?.body.body[0]?.argument?.arguments?.[0]?.body?.body
      ?.find(node => node.type === 'VariableDeclaration' && node.declarations[0]?.id.name === 'limit')
      ?.declarations[0].init;
    requireFact(limit?.type === 'ConditionalExpression'
      && input.slice(limit.test.start,limit.test.end) === "request.mode === 'projectSkill'",
    'unexpected legacy project-skill frame limit');
    const artifactLimit = limit.alternate?.alternate?.alternate;
    requireFact(artifactLimit?.type === 'ConditionalExpression'
      && input.slice(artifactLimit.test.start,artifactLimit.test.end) === "request.mode === 'artifact' && request.action === 'read'"
      && artifactLimit.alternate.type === 'Identifier' && artifactLimit.alternate.name === 'MAX_OUTPUT',
    'unexpected legacy artifact frame limit');
    limits.push([limit.start,limit.alternate.start,''],
      [artifactLimit.start,artifactLimit.end,input.slice(artifactLimit.alternate.start,artifactLimit.alternate.end)]);
  }
  const declarations = body.filter(node => (node.type === 'VariableDeclaration'
    && node.declarations.length === 1 && constants.has(node.declarations[0].id.name))
    || (node.type === 'FunctionDeclaration' && functions.has(node.id.name)));
  const bindings = body.at(-1);
  requireFact(declarations.length === constants.size + functions.size && bindings.type === 'ExportNamedDeclaration'
    && bindings.specifiers.filter(item => exported.has(item.local.name)).length === exported.size,
  'unexpected legacy shared adapter shape');
  const remaining = bindings.specifiers.filter(item => !exported.has(item.local.name))
    .map(item => input.slice(item.start,item.end)).join(', ');
  const selected = apply([...imports, ...declarations.map(node => [node.start,node.end,'']), ...limits,
    [bindings.start,bindings.end,`export { ${remaining} };`]]);
  requireFact(!/\b(?:nativeWorkSummaryAvailable|projectNativeWorkSummary|MAX_WORK_SUMMARY_BYTES|WORK_SUMMARY_KEYS|workSummary)\b/.test(selected),
    'legacy Work Summary effect survived');
  if (retireReadAdapters) {
    requireFact(!/\b(?:MAX_PROJECT_SKILL|SKILL_BOUNDARY|projectSkillResult|readAdmittedNativeProjectSkill|projectSkill)\b/.test(selected),
      'legacy named project-skill effect survived');
    requireFact(!/\b(?:MAX_ARTIFACT|withPinnedOrdinarySource|canonicalBlob|readAdmittedNativeArtifact|artifact)\b/.test(selected),
      'legacy artifact effect survived');
  }
  parse(selected, {ecmaVersion:'latest',sourceType:'module'});
  return {original,selected};
}

function stagePackagedWorkStatusOwnership(options) {
  const root = fs.realpathSync(options.stagingRoot);
  const file = path.join(root, WORK_STATUS_ADAPTER);
  const status = fs.lstatSync(file,{throwIfNoEntry:false});
  const retireReadAdapters = options.installedReadOwnership?.selected === true;
  if (retireReadAdapters) requireFact(fs.readFileSync(path.join(root,READ_OWNER_MODULE),'utf8') === SELECTED_READ_OWNER,
    'Read adapter retirement requires the selected Read registration');
  const {original,selected} = workStatusAdapterPayloads({retireReadAdapters});
  requireFact(status?.isFile() && status.nlink === 1 && !(status.mode & 0o111) && fs.realpathSync(file) === file
    && fs.readFileSync(file,'utf8') === original, 'unexpected staged Work Summary adapter');
  const receipt = stagePackagedObservationOwnership(options, { name:'Work Status', modulePath:WORK_STATUS_MODULE,
    retired:WORK_STATUS_RETIRED, unselected:WORK_STATUS_UNSELECTED, selected:WORK_STATUS_SELECTED, hook:'invokeInstalledWorkStatus' });
  fs.writeFileSync(file,selected);
  return receipt;
}

function stagePackagedWorkBeginOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Work Begin', modulePath:WORK_BEGIN_MODULE,
    retired:WORK_BEGIN_RETIRED, unselected:WORK_BEGIN_UNSELECTED, selected:WORK_BEGIN_SELECTED, hook:'invokeInstalledWorkBegin' });
}

function stagePackagedWorkPlanOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Work Plan', modulePath:WORK_PLAN_MODULE,
    retired:WORK_PLAN_RETIRED, unselected:WORK_PLAN_UNSELECTED, selected:WORK_PLAN_SELECTED, hook:'invokeInstalledWorkPlan' });
}

function stagePackagedWorkContextOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Work Context', modulePath:WORK_CONTEXT_MODULE,
    retired:WORK_CONTEXT_RETIRED, unselected:WORK_CONTEXT_UNSELECTED, selected:WORK_CONTEXT_SELECTED, hook:'invokeInstalledWorkContext' });
}

function stagePackagedProcessWriteOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Process Write', modulePath:PROCESS_WRITE_MODULE,
    retired:PROCESS_WRITE_RETIRED, unselected:PROCESS_WRITE_UNSELECTED, selected:PROCESS_WRITE_SELECTED, hook:'invokeInstalledProcessWrite' });
}
function stagePackagedProcessStartOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Process Start', modulePath:PROCESS_START_MODULE,
    retired:PROCESS_START_RETIRED, unselected:PROCESS_START_UNSELECTED, selected:PROCESS_START_SELECTED, hook:'invokeInstalledProcessStart' });
}
function stagePackagedProcessStopOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Process Stop', modulePath:PROCESS_STOP_MODULE,
    retired:PROCESS_STOP_RETIRED, unselected:PROCESS_STOP_UNSELECTED, selected:PROCESS_STOP_SELECTED, hook:'invokeInstalledProcessStop' });
}

function stagePackagedWorkStopOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Work Stop', modulePath:WORK_STOP_MODULE,
    retired:WORK_STOP_RETIRED, unselected:WORK_STOP_UNSELECTED, selected:WORK_STOP_SELECTED, hook:'invokeInstalledWorkStop' });
}

function stagePackagedWorkCancelOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Work Cancel', modulePath:WORK_CANCEL_MODULE,
    retired:WORK_CANCEL_RETIRED, unselected:WORK_CANCEL_UNSELECTED, selected:WORK_CANCEL_SELECTED, hook:'invokeInstalledWorkCancel' });
}

function stagePackagedWorkFinishOwnership(options) {
  return stagePackagedObservationOwnership(options, { name:'Work Finish', modulePath:WORK_FINISH_MODULE,
    retired:WORK_FINISH_RETIRED, unselected:WORK_FINISH_UNSELECTED, selected:WORK_FINISH_SELECTED, hook:'invokeInstalledWorkFinish' });
}

function stagePackagedObservationOwnership({ stagingRoot, nativeAction },
  { name, modulePath, retired, unselected, selected, hook }) {
  const root = fs.realpathSync(stagingRoot);
  verifyPackagedOwner(root, nativeAction, name);
  const regular = relative => {
    const file = path.join(root,relative);
    const info = fs.lstatSync(file,{throwIfNoEntry:false});
    requireFact(info?.isFile() && info.nlink === 1 && (info.mode & 0o111) === 0 && fs.realpathSync(file) === file,
      'selected ' + name + ' requires regular staged modules');
    return file;
  };
  const marker = regular(modulePath);
  const removed = regular(retired);
  requireFact(fs.readFileSync(marker,'utf8') === unselected
    && fs.readFileSync(removed).equals(fs.readFileSync(new URL('../' + retired,import.meta.url)))
    && fs.readFileSync(regular('src/mcp/installedRustActions.runtime.js'),'utf8').includes('function ' + hook + '('),
  'staged ' + name + ' receipt does not match its owner');
  fs.unlinkSync(removed);
  const bytes = Buffer.from(selected);
  fs.writeFileSync(marker,bytes);
  return {modulePath,selected:true,size:bytes.length,sha256:sha256(bytes)};
}

const SKILL_DISCOVERY = 'src/skillDiscovery.js';

// The stock Read, Snapshot and Work Context bodies are the only runtime
// importers. Do not retire their shared dependency in a partial selection.
function allSkillConsumersSelected({installedReadOwnership, installedSnapshotOwnership,
  installedWorkContextOwnership}) {
  return [installedReadOwnership, installedSnapshotOwnership, installedWorkContextOwnership]
    .every(declaration => declaration?.selected === true);
}

function retirePackagedSkillDiscovery(stagingRoot, declarations) {
  if (!allSkillConsumersSelected(declarations)) return;
  const target = path.join(fs.realpathSync(stagingRoot), SKILL_DISCOVERY);
  const info = fs.lstatSync(target, {throwIfNoEntry:false});
  requireFact(info?.isFile() && info.nlink === 1 && !(info.mode & 0o111) && fs.realpathSync(target) === target
    && fs.readFileSync(target).equals(fs.readFileSync(new URL('../' + SKILL_DISCOVERY, import.meta.url))),
  'unexpected staged legacy skill discovery module');
  fs.unlinkSync(target);
}

function stagePackagedReadSidecar({ root, stagingRoot, nativeReadToolchainBin, installedReadOwner, installedSearchOwner }) {
  requireFact(installedSearchOwner === undefined || (installedSearchOwner === 'rust' && nativeReadToolchainBin !== undefined),
    'selected Search requires an explicit native build toolchain');
  requireFact(installedReadOwner === undefined || installedReadOwner === 'rust',
    'installed Read ownership requires the explicit rust release input');
  requireFact(installedReadOwner === undefined || nativeReadToolchainBin !== undefined,
    'selected Read requires an explicit native build toolchain');
  // Source copying skips the whole generated namespace. Keep an unexpected
  // source helper a hard error rather than silently ignoring it; do not look
  // through a symlink while checking the checkout.
  const realRoot = fs.realpathSync(root);
  for (const parent of [path.join(realRoot, 'bin'), path.join(realRoot, 'bin', 'relai-native')]) {
    if (absent(parent)) break;
    requireFact(fs.lstatSync(parent).isDirectory(), 'sidecar source crosses a linked or non-directory entry');
  }
  requireFact(absent(path.join(realRoot, DIRECTORY)), 'refusing a sidecar copied from the source tree');
  const realStage = fs.realpathSync(stagingRoot);
  const binRoot = path.join(realStage, 'bin');
  const nativeRoot = path.join(binRoot, 'relai-native');
  const directory = path.join(realStage, DIRECTORY);
  for (const parent of [binRoot, nativeRoot]) {
    if (!absent(parent)) requireFact(fs.lstatSync(parent).isDirectory() && fs.realpathSync(parent) === parent,
      'sidecar destination crosses a symlink');
  }
  requireFact(absent(directory), 'refusing a sidecar copied from the source tree');
  if (nativeReadToolchainBin === undefined) {
    stagePackagedReadOwnership({ stagingRoot: realStage, installedReadOwner });
    return null;
  }
  requireFact(realRoot !== realStage, 'requires the packer’s private staging root');
  // Build exclusively into the private staging tree that packPlugin cleans.
  // No cached binary from a different invocation is an accepted input.
  requireFact(absent(path.join(realStage, '.native-read-target')), 'expected an empty private native target directory');
  const members = buildNativeMembers(realRoot, realStage, nativeReadToolchainBin);
  fs.mkdirSync(path.join(realStage, DIRECTORY), { recursive: true });
  const output = path.join(realStage, DIRECTORY);
  requireFact(fs.realpathSync(output) === output, 'sidecar destination crosses a symlink');
  const receipts = {};
  for (const { key, binary, receipt, protocol, bytes } of members) {
    fs.writeFileSync(path.join(output, binary), bytes, { flag: 'wx', mode: 0o755 });
    fs.chmodSync(path.join(output, binary), 0o755);
    const record = { schemaVersion: 1, platform: 'linux', arch: 'x64', binary,
      protocol, sha256: sha256(bytes), size: bytes.length };
    fs.writeFileSync(path.join(output, receipt), `${JSON.stringify(record)}\n`, { flag: 'wx', mode: 0o644 });
    receipts[key] = record;
  }
  // npm pack's files allowlist controls package content. Still remove the
  // build output now so nothing can accidentally publish a second copy.
  fs.rmSync(path.join(realStage, '.native-read-target'), { recursive: true });
  const ownership = stagePackagedReadOwnership({ stagingRoot: realStage, installedReadOwner,
    nativeAction: receipts.nativeAction });
  if (ownership) receipts.installedReadOwnership = ownership;
  const snapshot = stagePackagedSnapshotOwnership({ stagingRoot:realStage, nativeAction:receipts.nativeAction });
  if (snapshot) receipts.installedSnapshotOwnership = snapshot;
  const processList = stagePackagedProcessListOwnership({ stagingRoot:realStage, nativeAction:receipts.nativeAction });
  if (processList) receipts.installedProcessListOwnership = processList;
  const processRead = stagePackagedProcessReadOwnership({ stagingRoot:realStage, nativeAction:receipts.nativeAction });
  if (processRead) receipts.installedProcessReadOwnership = processRead;
  const search = stagePackagedSearchOwnership({stagingRoot:realStage,installedSearchOwner,nativeAction:receipts.nativeAction});
  if (search) receipts.installedSearchOwnership = search;
  // Linux native npm is an ordinary product role. No environment toggle,
  // acceptance option or request flag can keep a Node command fallback.
  receipts.installedExecOwnership = stagePackagedExecOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
  const replay = stagePackagedReplayOwnership({stagingRoot:realStage, nativeAction:receipts.nativeAction});
  if (replay) receipts.installedReplayOwnership = replay;
  receipts.installedGoalStatusOwnership = stagePackagedGoalStatusOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedGoalPauseOwnership = stagePackagedGoalPauseOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedGoalStopOwnership = stagePackagedGoalStopOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedGoalResumeOwnership = stagePackagedGoalResumeOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedGoalUpdateOwnership = stagePackagedGoalUpdateOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedWorkResultOwnership = stagePackagedResultOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedWorkStatusOwnership = stagePackagedWorkStatusOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction, installedReadOwnership:ownership
  });
  receipts.installedWorkBeginOwnership = stagePackagedWorkBeginOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedWorkPlanOwnership = stagePackagedWorkPlanOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedWorkContextOwnership = stagePackagedWorkContextOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  retirePackagedSkillDiscovery(realStage, receipts);
  receipts.installedProcessWriteOwnership = stagePackagedProcessWriteOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedProcessStartOwnership = stagePackagedProcessStartOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedProcessStopOwnership = stagePackagedProcessStopOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedWorkStopOwnership = stagePackagedWorkStopOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedWorkCancelOwnership = stagePackagedWorkCancelOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedWorkFinishOwnership = stagePackagedWorkFinishOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  receipts.installedWorkHistoryOwnership = stagePackagedHistoryOwnership({
    stagingRoot:realStage, nativeAction:receipts.nativeAction
  });
  if (ownership?.selected) {
    receipts.installedDraftPrOwnership = stagePackagedDraftPrOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedPushOwnership = stagePackagedPushOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedCommitOwnership = stagePackagedCommitOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedRestoreOwnership = stagePackagedRestoreOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedEditOwnership = stagePackagedEditOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedComputerStatusOwnership = stagePackagedComputerStatusOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedComputerDisplaysOwnership = stagePackagedComputerDisplaysOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedComputerBatchOwnership = stagePackagedComputerBatchOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedUiStopOwnership = stagePackagedUiStopOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserStartOwnership = stagePackagedBrowserStartOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserDownloadOwnership = stagePackagedBrowserDownloadOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserScreenshotOwnership = stagePackagedBrowserScreenshotOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserStatusOwnership = stagePackagedBrowserStatusOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserInteractOwnership = stagePackagedBrowserInteractOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserTabsOwnership = stagePackagedBrowserTabsOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserOpenTabOwnership = stagePackagedBrowserOpenTabOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserStopOwnership = stagePackagedBrowserStopOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserCloseTabOwnership = stagePackagedBrowserCloseTabOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserHandoffOwnership = stagePackagedBrowserHandoffOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserNavigateOwnership = stagePackagedBrowserNavigateOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserSnapshotOwnership = stagePackagedBrowserSnapshotOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserResumeOwnership = stagePackagedBrowserResumeOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedBrowserUploadOwnership = stagePackagedBrowserUploadOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectSymbolOwnership = stagePackagedInspectSymbolOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectTraceOwnership = stagePackagedInspectTraceOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectHoverOwnership = stagePackagedInspectHoverOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectReferencesOwnership = stagePackagedInspectReferencesOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectDefinitionOwnership = stagePackagedInspectDefinitionOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectImplementationOwnership = stagePackagedInspectImplementationOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectImpactOwnership = stagePackagedInspectImpactOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectRelatedOwnership = stagePackagedInspectRelatedOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectArchitectureOwnership = stagePackagedInspectArchitectureOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedComposeOwnership = stagePackagedComposeOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectAuditOwnership = stagePackagedInspectAuditOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedSemanticSearchOwnership = stagePackagedSemanticSearchOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedInspectReadinessOwnership = stagePackagedInspectReadinessOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedHttpProbeOwnership = stagePackagedHttpProbeOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedChecksOwnership = stagePackagedChecksOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
    receipts.installedDiagnosticsOwnership = stagePackagedDiagnosticsOwnership({stagingRoot:realStage,nativeAction:receipts.nativeAction});
  }
  return receipts;
}

function verifyPackedReadSidecar(artifact, expected) {
  const directory = ['package', ...DIRECTORY.split(path.sep)].join('/');
  const required = new Map();
  for (const [key, { binary, receipt }] of Object.entries(nativeMembers)) {
    if (expected === null) break;
    const owner = expected[key];
    requireFact(owner?.binary === binary, 'missing locally built native receipt');
    required.set(`${directory}/${binary}`, { mode: 0o111, sha256: owner.sha256,
      size: owner.size, cap: MAX_EXECUTABLE_BYTES, label: 'native executable' });
    const manifest = Buffer.from(`${JSON.stringify(owner)}\n`);
    required.set(`${directory}/${receipt}`, { mode: 0, sha256: sha256(manifest),
      size: manifest.length, cap: 2048, label: 'native manifest' });
  }
  if (expected?.installedExecOwnership) {
    const declaration = expected.installedExecOwnership;
    requireFact(declaration.selected === true && declaration.modulePath === 'src/bridge/execOwner.js'
      && declaration.owner === 'relai-mcp' && expected.nativeAction, 'invalid Exec ownership receipt');
    for (const {modulePath,contents} of selectedExecEffects()) {
      const bytes = Buffer.from(contents);
      required.set('package/' + modulePath, {mode:0,sha256:sha256(bytes),size:bytes.length,
        cap:16 * 1024,label:'selected Exec effect'});
    }
  }
  if (expected?.installedDiagnosticsOwnership) {
    const declaration = expected.installedDiagnosticsOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === DIAGNOSTICS_ACTION && expected.installedExecOwnership?.selected
      && expected.installedReadOwnership?.selected,
    'invalid Diagnostics ownership receipt');
    const bytes = Buffer.from(SELECTED_DIAGNOSTICS);
    required.set('package/' + DIAGNOSTICS_ACTION, {mode:0, sha256:sha256(bytes),
      size:bytes.length, cap:256, label:'selected Diagnostics action'});
  }
  if (expected?.installedComputerDisplaysOwnership) {
    const declaration = expected.installedComputerDisplaysOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === COMPUTER_DISPLAYS && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Computer Displays ownership receipt');
    const bytes = Buffer.from(SELECTED_COMPUTER_DISPLAYS);
    required.set('package/' + COMPUTER_DISPLAYS,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Computer Displays'});
  }
  if (expected?.installedComputerBatchOwnership) {
    const declaration = expected.installedComputerBatchOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === COMPUTER_BATCH && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Computer Batch ownership receipt');
    const bytes = Buffer.from(SELECTED_COMPUTER_BATCH);
    required.set('package/' + COMPUTER_BATCH,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Computer Batch'});
  }
  if (expected?.installedComputerStatusOwnership) {
    const declaration = expected.installedComputerStatusOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === COMPUTER_STATUS && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Computer status ownership receipt');
    const bytes = Buffer.from(SELECTED_COMPUTER_STATUS);
    required.set('package/' + COMPUTER_STATUS,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Computer status'});
  }
  if (expected?.installedUiStopOwnership) {
    const declaration = expected.installedUiStopOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === UI_STOP && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid UI Stop ownership receipt');
    const bytes = Buffer.from(SELECTED_UI_STOP);
    required.set('package/' + UI_STOP,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected UI Stop'});
  }
  if (expected?.installedBrowserStopOwnership) {
    const declaration = expected.installedBrowserStopOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_STOP && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser Stop ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_STOP);
    required.set('package/' + BROWSER_STOP,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser Stop'});
  }
  if (expected?.installedBrowserCloseTabOwnership) {
    const declaration = expected.installedBrowserCloseTabOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_CLOSE_TAB && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser Close Tab ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_CLOSE_TAB);
    required.set('package/' + BROWSER_CLOSE_TAB,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser Close Tab'});
  }
  if (expected?.installedBrowserSnapshotOwnership) {
    const declaration = expected.installedBrowserSnapshotOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_SNAPSHOT && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser Snapshot ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_SNAPSHOT);
    required.set('package/' + BROWSER_SNAPSHOT,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser Snapshot'});
  }
  if (expected?.installedBrowserStartOwnership) {
    const declaration = expected.installedBrowserStartOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_START && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser Start ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_START);
    required.set('package/' + BROWSER_START,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser Start'});
  }
  if (expected?.installedBrowserDownloadOwnership) {
    const declaration = expected.installedBrowserDownloadOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_DOWNLOAD && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser download ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_DOWNLOAD);
    required.set('package/' + BROWSER_DOWNLOAD,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser download'});
  }
  if (expected?.installedBrowserUploadOwnership) {
    const declaration = expected.installedBrowserUploadOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_UPLOAD && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser Upload ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_UPLOAD);
    required.set('package/' + BROWSER_UPLOAD,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser Upload'});
  }
  if (expected?.installedBrowserScreenshotOwnership) {
    const declaration = expected.installedBrowserScreenshotOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_SCREENSHOT && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser screenshot ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_SCREENSHOT);
    required.set('package/' + BROWSER_SCREENSHOT,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser screenshot'});
  }
  if (expected?.installedBrowserStatusOwnership) {
    const declaration = expected.installedBrowserStatusOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_STATUS && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser status ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_STATUS);
    required.set('package/' + BROWSER_STATUS,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser status'});
  }
  if (expected?.installedBrowserInteractOwnership) {
    const declaration = expected.installedBrowserInteractOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_INTERACT && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser Interact ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_INTERACT);
    required.set('package/' + BROWSER_INTERACT,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser Interact'});
  }
  if (expected?.installedBrowserTabsOwnership) {
    const declaration = expected.installedBrowserTabsOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_TABS && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser tabs ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_TABS);
    required.set('package/' + BROWSER_TABS,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser tabs'});
  }
  if (expected?.installedBrowserHandoffOwnership) {
    const declaration = expected.installedBrowserHandoffOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_HANDOFF && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser handoff ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_HANDOFF);
    required.set('package/' + BROWSER_HANDOFF,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser handoff'});
  }
  if (expected?.installedBrowserNavigateOwnership) {
    const declaration = expected.installedBrowserNavigateOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_NAVIGATE && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser navigate ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_NAVIGATE);
    required.set('package/' + BROWSER_NAVIGATE,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser navigate'});
  }
  if (expected?.installedBrowserOpenTabOwnership) {
    const declaration = expected.installedBrowserOpenTabOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_OPEN_TAB && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser Open Tab ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_OPEN_TAB);
    required.set('package/' + BROWSER_OPEN_TAB,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser Open Tab'});
  }
  if (expected?.installedBrowserResumeOwnership) {
    const declaration = expected.installedBrowserResumeOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === BROWSER_RESUME && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Browser resume ownership receipt');
    const bytes = Buffer.from(SELECTED_BROWSER_RESUME);
    required.set('package/' + BROWSER_RESUME,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Browser resume'});
  }
  if (expected?.installedInspectSymbolOwnership) {
    const declaration = expected.installedInspectSymbolOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_SYMBOL && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect symbol ownership receipt');
    const bytes = Buffer.from(SELECTED_SYMBOL);
    required.set('package/' + INSPECT_SYMBOL,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect symbol'});
  }
  if (expected?.installedInspectTraceOwnership) {
    const declaration = expected.installedInspectTraceOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_TRACE && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect trace ownership receipt');
    const bytes = Buffer.from(SELECTED_TRACE);
    required.set('package/' + INSPECT_TRACE,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect trace'});
  }
  if (expected?.installedInspectHoverOwnership) {
    const declaration = expected.installedInspectHoverOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_HOVER && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect hover ownership receipt');
    const bytes = Buffer.from(SELECTED_HOVER);
    required.set('package/' + INSPECT_HOVER,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect hover'});
  }
  if (expected?.installedInspectReferencesOwnership) {
    const declaration = expected.installedInspectReferencesOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_REFERENCES && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect references ownership receipt');
    const bytes = Buffer.from(SELECTED_REFERENCES);
    required.set('package/' + INSPECT_REFERENCES,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect references'});
  }
  if (expected?.installedDraftPrOwnership) {
    const declaration = expected.installedDraftPrOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === DRAFT_PR && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Local PR draft ownership receipt');
    const bytes = Buffer.from(SELECTED_DRAFT_PR);
    required.set('package/' + DRAFT_PR,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Local PR draft'});
  }
  if (expected?.installedPushOwnership) {
    const declaration = expected.installedPushOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === PUSH && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Git Push ownership receipt');
    const bytes = Buffer.from(SELECTED_PUSH);
    required.set('package/' + PUSH,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Git Push'});
  }
  if (expected?.installedCommitOwnership) {
    const declaration = expected.installedCommitOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === COMMIT && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Local commit ownership receipt');
    const bytes = Buffer.from(SELECTED_COMMIT);
    required.set('package/' + COMMIT,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Local commit'});
  }
  if (expected?.installedRestoreOwnership) {
    const declaration = expected.installedRestoreOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === RESTORE && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Restore ownership receipt');
    const bytes = Buffer.from(SELECTED_RESTORE);
    required.set('package/' + RESTORE,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Restore'});
  }
  if (expected?.installedEditOwnership) {
    const declaration = expected.installedEditOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === EDIT_OWNER && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Edit ownership receipt');
    const bytes = Buffer.from(SELECTED_EDIT_OWNER);
    required.set('package/' + EDIT_OWNER,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Edit'});
  }
  if (expected?.installedInspectDefinitionOwnership) {
    const declaration = expected.installedInspectDefinitionOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_DEFINITION && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect definition ownership receipt');
    const bytes = Buffer.from(SELECTED_DEFINITION);
    required.set('package/' + INSPECT_DEFINITION,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect definition'});
  }
  if (expected?.installedInspectImplementationOwnership) {
    const declaration = expected.installedInspectImplementationOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_IMPLEMENTATION && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect implementation ownership receipt');
    const bytes = Buffer.from(SELECTED_IMPLEMENTATION);
    required.set('package/' + INSPECT_IMPLEMENTATION,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect implementation'});
  }
  if (expected?.installedInspectImpactOwnership) {
    const declaration = expected.installedInspectImpactOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_IMPACT && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect impact ownership receipt');
    const bytes = Buffer.from(SELECTED_IMPACT);
    required.set('package/' + INSPECT_IMPACT,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect impact'});
  }
  if (expected?.installedInspectRelatedOwnership) {
    const declaration = expected.installedInspectRelatedOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_RELATED && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect related ownership receipt');
    const bytes = Buffer.from(SELECTED_RELATED);
    required.set('package/' + INSPECT_RELATED,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect related'});
  }
  if (expected?.installedInspectArchitectureOwnership) {
    const declaration = expected.installedInspectArchitectureOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_ARCHITECTURE && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect architecture ownership receipt');
    const bytes = Buffer.from(SELECTED_ARCHITECTURE);
    required.set('package/' + INSPECT_ARCHITECTURE,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect architecture'});
  }
  if (expected?.installedComposeOwnership) {
    const declaration = expected.installedComposeOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === COMPOSE && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Compose ownership receipt');
    const bytes = Buffer.from(SELECTED_COMPOSE);
    required.set('package/' + COMPOSE,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Compose'});
  }
  if (expected?.installedInspectAuditOwnership) {
    const declaration = expected.installedInspectAuditOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_AUDIT && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect audit ownership receipt');
    const bytes = Buffer.from(SELECTED_AUDIT);
    required.set('package/' + INSPECT_AUDIT,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect audit'});
  }
  if (expected?.installedSemanticSearchOwnership) {
    const declaration = expected.installedSemanticSearchOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === SEARCH_SEMANTIC && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Semantic search ownership receipt');
    const bytes = Buffer.from(SELECTED_SEMANTIC);
    required.set('package/' + SEARCH_SEMANTIC,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Semantic search'});
  }
  if (expected?.installedInspectReadinessOwnership) {
    const declaration = expected.installedInspectReadinessOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === INSPECT_READINESS && expected.installedReadOwnership?.selected
      && expected.nativeAction, 'invalid Inspect readiness ownership receipt');
    const bytes = Buffer.from(SELECTED_READINESS);
    required.set('package/' + INSPECT_READINESS,{mode:0,sha256:sha256(bytes),
      size:bytes.length,cap:256,label:'selected Inspect readiness'});
  }
  if (expected?.installedHttpProbeOwnership) {
    const declaration = expected.installedHttpProbeOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === HTTP_ACTION && expected.installedReadOwnership?.selected,
    'invalid HTTP probe ownership receipt');
    for (const [relative,contents] of HTTP_EFFECTS) {
      const bytes = Buffer.from(contents);
      required.set('package/' + relative, {mode:0,sha256:sha256(bytes),size:bytes.length,cap:256,label:'selected HTTP probe'});
    }
  }
  if (expected?.installedChecksOwnership) {
    const declaration = expected.installedChecksOwnership;
    requireFact(declaration.selected === true && declaration.owner === 'relai-mcp'
      && declaration.modulePath === CHECKS_ACTION && expected.installedExecOwnership?.selected
      && expected.installedReadOwnership?.selected,
    'invalid Checks ownership receipt');
    const bytes = Buffer.from(SELECTED_CHECKS);
    required.set('package/' + CHECKS_ACTION, {mode:0, sha256:sha256(bytes),
      size:bytes.length, cap:256, label:'selected Checks action'});
  }
  const declarationPath = 'package/' + READ_OWNER_MODULE;
  const declaration = expected?.installedReadOwnership;
  if (declaration) {
    const bytes = Buffer.from(declaration.selected ? SELECTED_READ_OWNER : UNSELECTED_READ_OWNER);
    requireFact(typeof declaration.selected === 'boolean' && declaration.modulePath === READ_OWNER_MODULE &&
      declaration.size === bytes.length && declaration.sha256 === sha256(bytes), 'invalid Read declaration receipt');
    required.set(declarationPath, { mode: 0, sha256: sha256(bytes), size: bytes.length,
      cap: 256, label: 'Read ownership declaration' });
    if (declaration.selected) {
      const owner = Buffer.from(SELECTED_LOCAL_SETUP_OWNER);
      required.set('package/' + LOCAL_SETUP_OWNER, {mode:0,sha256:sha256(owner),size:owner.length,
        cap:1024,label:'installed plain local setup owner'});
    }
  }
  const removedSources = new Set();
  const removedPayloads = declaration?.selected
    ? [...SELECTED_READ_REMOVED_MODULES, SELECTED_READ_REMOVED_PROJECTION].map(name => 'package/' + name) : [];
  const goalStatusPath = 'package/' + GOAL_STATUS_MODULE;
  const goalStatus = expected?.installedGoalStatusOwnership;
  if (goalStatus) {
    const bytes = Buffer.from(GOAL_STATUS_SELECTED);
    requireFact(goalStatus.selected === true && goalStatus.modulePath === GOAL_STATUS_MODULE &&
      goalStatus.size === bytes.length && goalStatus.sha256 === sha256(bytes), 'invalid Goal Status declaration receipt');
    required.set(goalStatusPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Goal Status ownership declaration'});
    removedPayloads.push('package/' + GOAL_STATUS_RETIRED);
  }
  const goalPausePath = 'package/' + GOAL_PAUSE_MODULE;
  const goalPause = expected?.installedGoalPauseOwnership;
  if (goalPause) {
    const bytes = Buffer.from(GOAL_PAUSE_SELECTED);
    requireFact(goalPause.selected === true && goalPause.modulePath === GOAL_PAUSE_MODULE &&
      goalPause.size === bytes.length && goalPause.sha256 === sha256(bytes), 'invalid Goal Pause declaration receipt');
    required.set(goalPausePath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Goal Pause ownership declaration'});
    removedPayloads.push('package/' + GOAL_PAUSE_RETIRED);
  }
  const goalStopPath = 'package/' + GOAL_STOP_MODULE;
  const goalStop = expected?.installedGoalStopOwnership;
  if (goalStop) {
    const bytes = Buffer.from(GOAL_STOP_SELECTED);
    requireFact(goalStop.selected === true && goalStop.modulePath === GOAL_STOP_MODULE &&
      goalStop.size === bytes.length && goalStop.sha256 === sha256(bytes), 'invalid Goal Stop declaration receipt');
    required.set(goalStopPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Goal Stop ownership declaration'});
    removedPayloads.push('package/' + GOAL_STOP_RETIRED);
  }
  const goalResumePath = 'package/' + GOAL_RESUME_MODULE;
  const goalResume = expected?.installedGoalResumeOwnership;
  if (goalResume) {
    const bytes = Buffer.from(GOAL_RESUME_SELECTED);
    requireFact(goalResume.selected === true && goalResume.modulePath === GOAL_RESUME_MODULE &&
      goalResume.size === bytes.length && goalResume.sha256 === sha256(bytes), 'invalid Goal Resume declaration receipt');
    required.set(goalResumePath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Goal Resume ownership declaration'});
    removedPayloads.push('package/' + GOAL_RESUME_RETIRED);
  }
  const goalUpdatePath = 'package/' + GOAL_UPDATE_MODULE;
  const goalUpdate = expected?.installedGoalUpdateOwnership;
  if (goalUpdate) {
    const bytes = Buffer.from(GOAL_UPDATE_SELECTED);
    requireFact(goalUpdate.selected === true && goalUpdate.modulePath === GOAL_UPDATE_MODULE &&
      goalUpdate.size === bytes.length && goalUpdate.sha256 === sha256(bytes), 'invalid Goal Update declaration receipt');
    required.set(goalUpdatePath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Goal Update ownership declaration'});
    removedPayloads.push('package/' + GOAL_UPDATE_RETIRED);
  }
  const resultPath = 'package/' + RESULT_MODULE;
  const result = expected?.installedWorkResultOwnership;
  if (result) {
    const bytes = Buffer.from(RESULT_SELECTED);
    requireFact(result.selected === true && result.modulePath === RESULT_MODULE &&
      result.size === bytes.length && result.sha256 === sha256(bytes), 'invalid Work Result declaration receipt');
    required.set(resultPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work Result ownership declaration'});
    removedPayloads.push('package/' + RESULT_RETIRED);
  }
  const workStatusPath = 'package/' + WORK_STATUS_MODULE;
  const workStatus = expected?.installedWorkStatusOwnership;
  if (workStatus) {
    const bytes = Buffer.from(WORK_STATUS_SELECTED);
    requireFact(workStatus.selected === true && workStatus.modulePath === WORK_STATUS_MODULE &&
      workStatus.size === bytes.length && workStatus.sha256 === sha256(bytes), 'invalid Work Status declaration receipt');
    required.set(workStatusPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work Status ownership declaration'});
    const retireReadAdapters = declaration?.selected === true;
    const adapter = Buffer.from(workStatusAdapterPayloads({retireReadAdapters}).selected);
    required.set('package/' + WORK_STATUS_ADAPTER,{mode:0,size:adapter.length,sha256:sha256(adapter),cap:128 * 1024,
      label:'installed shared helper without legacy Work Summary' + (retireReadAdapters ? ' or project skill or Read artifact' : '')});
    removedPayloads.push('package/' + WORK_STATUS_RETIRED);
  }
  const workBeginPath = 'package/' + WORK_BEGIN_MODULE;
  const workBegin = expected?.installedWorkBeginOwnership;
  if (workBegin) {
    const bytes = Buffer.from(WORK_BEGIN_SELECTED);
    requireFact(workBegin.selected === true && workBegin.modulePath === WORK_BEGIN_MODULE &&
      workBegin.size === bytes.length && workBegin.sha256 === sha256(bytes), 'invalid Work Begin declaration receipt');
    required.set(workBeginPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work Begin ownership declaration'});
    removedPayloads.push('package/' + WORK_BEGIN_RETIRED);
  }
  const workPlanPath = 'package/' + WORK_PLAN_MODULE;
  const workPlan = expected?.installedWorkPlanOwnership;
  if (workPlan) {
    const bytes = Buffer.from(WORK_PLAN_SELECTED);
    requireFact(workPlan.selected === true && workPlan.modulePath === WORK_PLAN_MODULE &&
      workPlan.size === bytes.length && workPlan.sha256 === sha256(bytes), 'invalid Work Plan declaration receipt');
    required.set(workPlanPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work Plan ownership declaration'});
    removedPayloads.push('package/' + WORK_PLAN_RETIRED);
  }
  const workContextPath = 'package/' + WORK_CONTEXT_MODULE;
  const workContext = expected?.installedWorkContextOwnership;
  if (workContext) {
    const bytes = Buffer.from(WORK_CONTEXT_SELECTED);
    requireFact(workContext.selected === true && workContext.modulePath === WORK_CONTEXT_MODULE &&
      workContext.size === bytes.length && workContext.sha256 === sha256(bytes), 'invalid Work Context declaration receipt');
    required.set(workContextPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work Context ownership declaration'});
    removedPayloads.push('package/' + WORK_CONTEXT_RETIRED);
  }
  const processWritePath = 'package/' + PROCESS_WRITE_MODULE;
  const processWrite = expected?.installedProcessWriteOwnership;
  if (processWrite) {
    const bytes = Buffer.from(PROCESS_WRITE_SELECTED);
    requireFact(processWrite.selected === true && processWrite.modulePath === PROCESS_WRITE_MODULE &&
      processWrite.size === bytes.length && processWrite.sha256 === sha256(bytes), 'invalid Process Write declaration receipt');
    required.set(processWritePath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Process Write ownership declaration'});
    removedPayloads.push('package/' + PROCESS_WRITE_RETIRED);
  }
  const processStartPath = 'package/' + PROCESS_START_MODULE;
  const processStart = expected?.installedProcessStartOwnership;
  if (processStart) {
    const bytes = Buffer.from(PROCESS_START_SELECTED);
    requireFact(processStart.selected === true && processStart.modulePath === PROCESS_START_MODULE &&
      processStart.size === bytes.length && processStart.sha256 === sha256(bytes), 'invalid Process Start declaration receipt');
    required.set(processStartPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Process Start ownership declaration'});
    removedPayloads.push('package/' + PROCESS_START_RETIRED);
  }
  const processStopPath = 'package/' + PROCESS_STOP_MODULE;
  const processStop = expected?.installedProcessStopOwnership;
  if (processStop) {
    const bytes = Buffer.from(PROCESS_STOP_SELECTED);
    requireFact(processStop.selected === true && processStop.modulePath === PROCESS_STOP_MODULE &&
      processStop.size === bytes.length && processStop.sha256 === sha256(bytes), 'invalid Process Stop declaration receipt');
    required.set(processStopPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Process Stop ownership declaration'});
    removedPayloads.push('package/' + PROCESS_STOP_RETIRED);
  }
  const workStopPath = 'package/' + WORK_STOP_MODULE;
  const workStop = expected?.installedWorkStopOwnership;
  if (workStop) {
    const bytes = Buffer.from(WORK_STOP_SELECTED);
    requireFact(workStop.selected === true && workStop.modulePath === WORK_STOP_MODULE &&
      workStop.size === bytes.length && workStop.sha256 === sha256(bytes), 'invalid Work Stop declaration receipt');
    required.set(workStopPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work Stop ownership declaration'});
    removedPayloads.push('package/' + WORK_STOP_RETIRED);
  }
  const workCancelPath = 'package/' + WORK_CANCEL_MODULE;
  const workCancel = expected?.installedWorkCancelOwnership;
  if (workCancel) {
    const bytes = Buffer.from(WORK_CANCEL_SELECTED);
    requireFact(workCancel.selected === true && workCancel.modulePath === WORK_CANCEL_MODULE &&
      workCancel.size === bytes.length && workCancel.sha256 === sha256(bytes), 'invalid Work Cancel declaration receipt');
    required.set(workCancelPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work Cancel ownership declaration'});
    removedPayloads.push('package/' + WORK_CANCEL_RETIRED);
  }
  const workFinishPath = 'package/' + WORK_FINISH_MODULE;
  const workFinish = expected?.installedWorkFinishOwnership;
  if (workFinish) {
    const bytes = Buffer.from(WORK_FINISH_SELECTED);
    requireFact(workFinish.selected === true && workFinish.modulePath === WORK_FINISH_MODULE &&
      workFinish.size === bytes.length && workFinish.sha256 === sha256(bytes), 'invalid Work Finish declaration receipt');
    required.set(workFinishPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work Finish ownership declaration'});
    removedPayloads.push('package/' + WORK_FINISH_RETIRED);
  }
  const historyPath = 'package/' + HISTORY_MODULE;
  const history = expected?.installedWorkHistoryOwnership;
  if (history) {
    const bytes = Buffer.from(HISTORY_SELECTED);
    requireFact(history.selected === true && history.modulePath === HISTORY_MODULE &&
      history.size === bytes.length && history.sha256 === sha256(bytes), 'invalid Work History declaration receipt');
    required.set(historyPath, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed Work History ownership declaration'});
    removedPayloads.push(...[...HISTORY_REMOVED,'src/tools/history.ts'].map(name => 'package/' + name));
  }
  const searchDeclaration = expected?.installedSearchOwnership;
  if (searchDeclaration) {
    const bytes = Buffer.from(selectedSearchOwnership('linux-x64-npm-rust'));
    requireFact(searchDeclaration.selected === true && searchDeclaration.modulePath === SEARCH_OWNER_MODULE &&
      searchDeclaration.size === bytes.length && searchDeclaration.sha256 === sha256(bytes),
    'invalid Search declaration receipt');
    required.set('package/' + SEARCH_OWNER_MODULE, {mode:0,size:bytes.length,sha256:sha256(bytes),cap:4096,
      label:'installed text Search ownership declaration'});
    removedPayloads.push(...[...SELECTED_SEARCH_REMOVED_BRIDGES,SELECTED_SEARCH_REMOVED_PROJECTION]
      .map(name => 'package/' + name));
  }
  const retiredDesktopBridges = declaration?.selected
    ? new Set([...ELECTRON_ONLY_BRIDGES, ELECTRON_IPC_SOURCE].map(name => 'package/' + name)) : new Set();
  const retiredSkillDiscovery = expected && allSkillConsumersSelected(expected) ? 'package/' + SKILL_DISCOVERY : null;
  const removedPayload = name => name === retiredSkillDiscovery
    || removedPayloads.some(prefix => name === prefix || name.startsWith(prefix + '/'));
  if (declaration?.selected) {
    removedSources.add('package/' + READ_BUDGET_SOURCE);
    for (const effect of SELECTED_READ_EFFECTS) {
      const bytes = Buffer.from(effect.contents);
      required.set('package/' + effect.modulePath, { mode: 0, sha256: sha256(bytes), size: bytes.length,
        cap: 4096, label: 'selected Read legacy-effect tripwire' });
      if (effect.sourcePath) removedSources.add('package/' + effect.sourcePath);
    }
  }
  const replayPath = 'package/' + REPLAY_OWNER;
  const replay = expected?.installedReplayOwnership;
  if (replay) {
    const bytes = Buffer.from(SELECTED_REPLAY);
    requireFact(replay.selected === true && replay.modulePath === REPLAY_OWNER &&
      replay.size === bytes.length && replay.sha256 === sha256(bytes), 'invalid Replay declaration receipt');
    required.set(replayPath, {mode:0,sha256:sha256(bytes),size:bytes.length,cap:256,label:'Replay ownership declaration'});
    for (const {modulePath,contents} of SELECTED_REPLAY_EFFECTS) {
      const effect = Buffer.from(contents);
      required.set('package/' + modulePath, {mode:0,sha256:sha256(effect),size:effect.length,cap:4096,
        label:'selected Replay legacy-effect tripwire'});
    }
    removedPayloads.push('package/' + REPLAY_CHECKSUM, 'package/' + REPLAY_PROJECTION);
  }
  const snapshotPath = 'package/' + SNAPSHOT_OWNER;
  const snapshot = expected?.installedSnapshotOwnership;
  if (snapshot) {
    const bytes = Buffer.from(SELECTED_SNAPSHOT);
    requireFact(snapshot.selected === true && snapshot.modulePath === SNAPSHOT_OWNER &&
      snapshot.size === bytes.length && snapshot.sha256 === sha256(bytes), 'invalid Snapshot declaration receipt');
    required.set(snapshotPath, {mode:0, sha256:sha256(bytes), size:bytes.length, cap:256, label:'Snapshot ownership declaration'});
    const effect = Buffer.from(SELECTED_SNAPSHOT_EFFECT.contents);
    required.set('package/' + SELECTED_SNAPSHOT_EFFECT.modulePath, {mode:0, sha256:sha256(effect), size:effect.length,
      cap:4096, label:'selected Snapshot legacy-effect tripwire'});
    removedPayloads.push('package/' + SNAPSHOT_MANIFESTS);
  }
  const processListPath = 'package/' + PROCESS_LIST_OWNER;
  const processList = expected?.installedProcessListOwnership;
  if (processList) {
    const bytes = Buffer.from(SELECTED_PROCESS_LIST);
    requireFact(processList.selected === true && processList.modulePath === PROCESS_LIST_OWNER &&
      processList.size === bytes.length && processList.sha256 === sha256(bytes), 'invalid Process List declaration receipt');
    required.set(processListPath, {mode:0, sha256:sha256(bytes), size:bytes.length, cap:256, label:'Process List ownership declaration'});
    const effect = Buffer.from(SELECTED_PROCESS_LIST_EFFECT.contents);
    required.set('package/' + SELECTED_PROCESS_LIST_EFFECT.modulePath, {mode:0, sha256:sha256(effect), size:effect.length,
      cap:4096, label:'selected Process List legacy-effect tripwire'});
  }
  const processReadPath = 'package/' + PROCESS_READ_OWNER;
  const processRead = expected?.installedProcessReadOwnership;
  if (processRead) {
    const bytes = Buffer.from(SELECTED_PROCESS_READ);
    requireFact(processRead.selected === true && processRead.modulePath === PROCESS_READ_OWNER &&
      processRead.size === bytes.length && processRead.sha256 === sha256(bytes), 'invalid Process Read declaration receipt');
    required.set(processReadPath, {mode:0, sha256:sha256(bytes), size:bytes.length, cap:256, label:'Process Read ownership declaration'});
    const effect = Buffer.from(SELECTED_PROCESS_READ_EFFECT.contents);
    required.set('package/' + SELECTED_PROCESS_READ_EFFECT.modulePath, {mode:0, sha256:sha256(effect), size:effect.length,
      cap:4096, label:'selected Process Read legacy-effect tripwire'});
  }
  const entries = new Map();
  list({
    file: artifact,
    sync: true,
    strict: true,
    filter: name => name === workCancelPath || name === workFinishPath || name === workStopPath || name === workContextPath || name === processWritePath || name === processStartPath || name === processStopPath || name === workBeginPath || name === workPlanPath || name === workStatusPath || name === resultPath || name === replayPath || name === processReadPath || name === processListPath || name === historyPath || name === goalStatusPath || name === goalPausePath || name === goalStopPath || name === goalResumePath || name === goalUpdatePath || name === snapshotPath || name === declarationPath || required.has(name) || removedSources.has(name) || removedPayload(name)
      || retiredDesktopBridges.has(name) || name === directory || name.startsWith(`${directory}/`),
    onReadEntry(entry) {
      const name = entry.path;
      requireFact(!retiredDesktopBridges.has(name), 'selected npm archive retained an Electron-only desktop bridge');
      requireFact(name !== retiredSkillDiscovery, 'selected npm archive retained legacy skill discovery');
      requireFact(!removedSources.has(name), 'selected npm archive retained a legacy Read TypeScript body');
      requireFact(!snapshot || name !== 'package/' + SNAPSHOT_MANIFESTS,
        'selected npm archive retained the legacy Snapshot manifest owner');
      requireFact(!replay || !(name === 'package/' + REPLAY_CHECKSUM || name.startsWith('package/' + REPLAY_PROJECTION + '/')),
        'selected npm archive retained a legacy Replay verifier');
      requireFact(!removedPayload(name), searchDeclaration && (name.startsWith('package/bin/relai-native/search-ranking')
        || SELECTED_SEARCH_REMOVED_BRIDGES.some(file => name.startsWith('package/' + file)))
        ? 'selected npm archive retained a legacy text Search bridge or ranking payload'
        : 'selected npm archive retained a legacy Read module or read-selection payload');
      if (name === directory || name === `${directory}/`) {
        requireFact(expected !== null && entry.type === 'Directory', 'unexpected native Read directory in the npm artifact');
        return;
      }
      if (name === replayPath && !replay) {
        const bytes = Buffer.from(UNSELECTED_REPLAY);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,cap:256,
          label:'unselected Replay ownership declaration'});
      }
      if (name === goalStatusPath && !goalStatus) {
        const bytes = Buffer.from(GOAL_STATUS_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,cap:4096,
          label:'unselected Goal Status ownership declaration'});
      }
      if (name === goalPausePath && !goalPause) {
        const bytes = Buffer.from(GOAL_PAUSE_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,cap:4096,
          label:'unselected Goal Pause ownership declaration'});
      }
      if (name === goalStopPath && !goalStop) {
        const bytes = Buffer.from(GOAL_STOP_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,cap:4096,
          label:'unselected Goal Stop ownership declaration'});
      }
      if (name === goalResumePath && !goalResume) {
        const bytes = Buffer.from(GOAL_RESUME_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,cap:4096,
          label:'unselected Goal Resume ownership declaration'});
      }
      if (name === goalUpdatePath && !goalUpdate) {
        const bytes = Buffer.from(GOAL_UPDATE_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,cap:4096,
          label:'unselected Goal Update ownership declaration'});
      }
      if (name === resultPath && !result) {
        const bytes = Buffer.from(RESULT_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work Result ownership declaration'});
      }
      if (name === workStatusPath && !workStatus) {
        const bytes = Buffer.from(WORK_STATUS_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work Status ownership declaration'});
      }
      if (name === workBeginPath && !workBegin) {
        const bytes = Buffer.from(WORK_BEGIN_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work Begin ownership declaration'});
      }
      if (name === workPlanPath && !workPlan) {
        const bytes = Buffer.from(WORK_PLAN_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work Plan ownership declaration'});
      }
      if (name === workContextPath && !workContext) {
        const bytes = Buffer.from(WORK_CONTEXT_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work Context ownership declaration'});
      }
      if (name === processWritePath && !processWrite) {
        const bytes = Buffer.from(PROCESS_WRITE_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Process Write ownership declaration'});
      }
      if (name === processStartPath && !processStart) {
        const bytes = Buffer.from(PROCESS_START_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Process Start ownership declaration'});
      }
      if (name === processStopPath && !processStop) {
        const bytes = Buffer.from(PROCESS_STOP_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Process Stop ownership declaration'});
      }
      if (name === workStopPath && !workStop) {
        const bytes = Buffer.from(WORK_STOP_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work Stop ownership declaration'});
      }
      if (name === workCancelPath && !workCancel) {
        const bytes = Buffer.from(WORK_CANCEL_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work Cancel ownership declaration'});
      }
      if (name === workFinishPath && !workFinish) {
        const bytes = Buffer.from(WORK_FINISH_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work Finish ownership declaration'});
      }
      if (name === historyPath && !history) {
        // Ordinary non-native archives may carry the original compiled alias.
        // A selected declaration without its measured receipt is not stock.
        const bytes = Buffer.from(HISTORY_UNSELECTED);
        required.set(name, {mode:0,sha256:sha256(bytes),size:bytes.length,
          cap:4096, label:'unselected Work History ownership declaration'});
      }
      if (name === snapshotPath && !snapshot) {
        const bytes = Buffer.from(UNSELECTED_SNAPSHOT);
        required.set(name, {mode:0, sha256:sha256(bytes), size:bytes.length,
          cap:256, label:'unselected Snapshot ownership declaration'});
      }
      if (name === processListPath && !processList) {
        const bytes = Buffer.from(UNSELECTED_PROCESS_LIST);
        required.set(name, {mode:0, sha256:sha256(bytes), size:bytes.length,
          cap:256, label:'unselected Process List ownership declaration'});
      }
      if (name === processReadPath && !processRead) {
        const bytes = Buffer.from(UNSELECTED_PROCESS_READ);
        required.set(name, {mode:0, sha256:sha256(bytes), size:bytes.length,
          cap:256, label:'unselected Process Read ownership declaration'});
      }
      if (name === declarationPath && !declaration) {
        const bytes = Buffer.from(UNSELECTED_READ_OWNER);
        required.set(name, { mode: 0, sha256: sha256(bytes), size: bytes.length,
          cap: 256, label: 'unselected Read ownership declaration' });
      }
      const wanted = required.get(name);
      requireFact(wanted, `unexpected native Read archive entry ${name}`);
      requireFact(!entries.has(name) && entry.type === 'File', 'duplicate or non-regular native Read archive entry');
      const cap = wanted.cap;
      requireFact(entry.size > 0 && entry.size <= cap, 'oversized or empty native Read archive entry');
      const receiver = { bytes: 0, hash: crypto.createHash('sha256'), mode: entry.mode };
      entries.set(name, receiver);
      entry.on('data', data => {
        receiver.bytes += data.length;
        requireFact(receiver.bytes <= cap, 'native Read archive data exceeded its size limit');
        receiver.hash.update(data);
      });
    }
  });
  requireFact(entries.size === required.size, 'npm pack did not include exactly the expected executables and digest manifests');
  for (const [name, wanted] of required) {
    const entry = entries.get(name);
    requireFact(entry.bytes === wanted.size && (!wanted.mode || (entry.mode & wanted.mode) !== 0) &&
      entry.hash.digest('hex') === wanted.sha256, `packed ${wanted.label} size, mode, or SHA-256 mismatch`);
  }
}

export { SELECTED_PROCESS_LIST_EFFECT, stagePackagedProcessListOwnership,
  SELECTED_PROCESS_READ_EFFECT, stagePackagedProcessReadOwnership, stagePackagedProcessWriteOwnership, stagePackagedProcessStartOwnership, stagePackagedProcessStopOwnership,
  stagePackagedDraftPrOwnership,
  stagePackagedPushOwnership,
  stagePackagedCommitOwnership,
  stagePackagedRestoreOwnership,
  stagePackagedEditOwnership,
  stagePackagedComputerStatusOwnership,
  stagePackagedComputerDisplaysOwnership,
  stagePackagedComputerBatchOwnership,
  stagePackagedUiStopOwnership,
  stagePackagedBrowserStartOwnership,
  stagePackagedBrowserDownloadOwnership,
  stagePackagedBrowserScreenshotOwnership,
  stagePackagedBrowserStatusOwnership,
  stagePackagedBrowserInteractOwnership,
  stagePackagedBrowserTabsOwnership,
  stagePackagedBrowserOpenTabOwnership,
  stagePackagedBrowserStopOwnership,
  stagePackagedBrowserCloseTabOwnership,
  stagePackagedBrowserHandoffOwnership,
  stagePackagedBrowserNavigateOwnership,
  stagePackagedBrowserSnapshotOwnership,
  stagePackagedBrowserResumeOwnership,
  stagePackagedBrowserUploadOwnership,
  stagePackagedInspectReadinessOwnership,
  stagePackagedInspectSymbolOwnership,
  stagePackagedInspectTraceOwnership,
  stagePackagedInspectHoverOwnership,
  stagePackagedInspectReferencesOwnership,
  stagePackagedInspectDefinitionOwnership,
  stagePackagedInspectImpactOwnership,
  stagePackagedInspectImplementationOwnership,
  stagePackagedInspectRelatedOwnership,
  stagePackagedInspectArchitectureOwnership,
  stagePackagedComposeOwnership,
  stagePackagedInspectAuditOwnership,
  stagePackagedSemanticSearchOwnership,
  stagePackagedHttpProbeOwnership,
  stagePackagedChecksOwnership,
  stagePackagedDiagnosticsOwnership,
  SELECTED_REPLAY_EFFECTS, stagePackagedReplayOwnership,
  selectedExecEffects, stagePackagedExecOwnership, SELECTED_SNAPSHOT_EFFECT, stagePackagedSnapshotOwnership,
  stagePackagedGoalStatusOwnership,
  stagePackagedGoalPauseOwnership,
  stagePackagedGoalStopOwnership,
  stagePackagedGoalResumeOwnership,
  stagePackagedGoalUpdateOwnership,
  stagePackagedHistoryOwnership,
  stagePackagedResultOwnership,
  stagePackagedWorkStatusOwnership, workStatusAdapterPayloads,
  stagePackagedWorkBeginOwnership,
  stagePackagedWorkPlanOwnership,
  stagePackagedWorkContextOwnership,
  stagePackagedWorkStopOwnership,
  stagePackagedWorkCancelOwnership,
  stagePackagedWorkFinishOwnership,
  SELECTED_SEARCH_REMOVED_BRIDGES, selectedSearchOwnership, stagePackagedSearchOwnership,
  SELECTED_READ_EFFECTS, stagePackagedReadSidecar, stagePackagedReadOwnership, retirePackagedSkillDiscovery, verifyPackedReadSidecar };

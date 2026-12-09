import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { list } from 'tar';

const BINARY = 'relai-mcp-read';
const TRIPLE = 'x86_64-unknown-linux-gnu';
const DIRECTORY = path.join('bin', 'relai-native', 'linux-x64');
const RECORD = 'manifest.json';
// Version the private pipe contract independently of the archive manifest.
const HELPER_PROTOCOL = 6;
const MAX_EXECUTABLE_BYTES = 32 * 1024 * 1024;
const MAX_BUILD_LOG_BYTES = 4 * 1024 * 1024;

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

function toolchain(root, stagingRoot, toolchainBin) {
  const hostSupported = process.platform === 'linux' && process.arch === 'x64';
  requireFact(hostSupported, 'the candidate build is available only on a native Linux x64 host');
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
  const crate = path.join(root, 'crates', BINARY);
  const manifest = path.join(crate, 'Cargo.toml');
  const lock = path.join(crate, 'Cargo.lock');
  for (const file of [manifest, lock]) {
    requireFact(fs.lstatSync(file).isFile() && fs.realpathSync(file) === file,
      'the fixed canonical crate requires regular checked-out Cargo.toml and Cargo.lock');
  }

  // Keep only the local cache and toolchain/build-host essentials. In
  // particular no inherited Rust compiler wrappers, additional build flags,
  // package credentials, or runtime configuration enter the native build.
  const env = { RUSTC: rustc, CARGO_INCREMENTAL: '0', CARGO_BUILD_JOBS: '1',
    CARGO_NET_OFFLINE: 'true', LC_ALL: 'C' };
  for (const key of ['HOME', 'CARGO_HOME', 'PATH', 'TMPDIR']) {
    if (process.env[key]) env[key] = process.env[key];
  }
  const call = (executable, args, timeout) => {
    const result = spawnSync(executable, args, {
      cwd: stagingRoot, env, timeout, maxBuffer: MAX_BUILD_LOG_BYTES, shell: false, encoding: 'utf8'
    });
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
  call(cargo, [
    'build', '--manifest-path', manifest, '--bin', BINARY, '--target-dir', targetDir,
    '--target', TRIPLE, '--locked', '--offline', '--release'
  ], 5 * 60_000);
  return executableBytes(path.join(targetDir, TRIPLE, 'release', BINARY));
}

function stagePackagedReadSidecar({ root, stagingRoot, nativeReadToolchainBin }) {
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
  if (nativeReadToolchainBin === undefined) return null;
  requireFact(realRoot !== realStage, 'requires the packer’s private staging root');
  // Build exclusively into the private staging tree that packPlugin cleans.
  // No cached binary from a different invocation is an accepted input.
  requireFact(absent(path.join(realStage, '.native-read-target')), 'expected an empty private native target directory');
  const bytes = toolchain(realRoot, realStage, nativeReadToolchainBin);
  fs.mkdirSync(path.join(realStage, DIRECTORY), { recursive: true });
  const output = path.join(realStage, DIRECTORY);
  requireFact(fs.realpathSync(output) === output, 'sidecar destination crosses a symlink');
  fs.writeFileSync(path.join(output, BINARY), bytes, { flag: 'wx', mode: 0o755 });
  fs.chmodSync(path.join(output, BINARY), 0o755);
  const record = { schemaVersion: 1, platform: 'linux', arch: 'x64', binary: BINARY,
    protocol: HELPER_PROTOCOL, sha256: sha256(bytes), size: bytes.length };
  fs.writeFileSync(path.join(output, RECORD), `${JSON.stringify(record)}\n`, { flag: 'wx', mode: 0o644 });
  // npm pack's files allowlist controls package content. Still remove the
  // build output now so nothing can accidentally publish a second copy.
  fs.rmSync(path.join(realStage, '.native-read-target'), { recursive: true });
  return record;
}

function verifyPackedReadSidecar(artifact, expected) {
  const directory = ['package', ...DIRECTORY.split(path.sep)].join('/');
  const executable = `${directory}/${BINARY}`;
  const record = `${directory}/${RECORD}`;
  const entries = new Map();
  list({
    file: artifact,
    sync: true,
    strict: true,
    filter: name => name === directory || name.startsWith(`${directory}/`),
    onReadEntry(entry) {
      const name = entry.path;
      if (name === directory || name === `${directory}/`) {
        requireFact(expected !== null && entry.type === 'Directory', 'unexpected native Read directory in the npm artifact');
        return;
      }
      requireFact(expected !== null && (name === executable || name === record),
        `unexpected native Read archive entry ${name}`);
      requireFact(!entries.has(name) && entry.type === 'File', 'duplicate or non-regular native Read archive entry');
      const cap = name === executable ? MAX_EXECUTABLE_BYTES : 2048;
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
  if (expected === null) return;
  requireFact(entries.size === 2, 'npm pack did not include exactly the expected executable and digest manifest');
  const bin = entries.get(executable);
  const meta = entries.get(record);
  requireFact(bin.bytes === expected.size && (bin.mode & 0o111) !== 0 &&
    bin.hash.digest('hex') === expected.sha256, 'packed native executable size, executable mode, or SHA-256 mismatch');
  const manifestBytes = Buffer.from(`${JSON.stringify(expected)}\n`);
  requireFact(meta.bytes === manifestBytes.length && meta.hash.digest('hex') === sha256(manifestBytes),
    'packed native manifest did not match the locally built artifact receipt');
}

export { stagePackagedReadSidecar, verifyPackedReadSidecar };

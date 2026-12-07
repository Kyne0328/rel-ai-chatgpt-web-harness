import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(import.meta.dirname, '..');
const TRIPLE = 'x86_64-unknown-linux-gnu';
const VERSION = '1.95.0';
const BINARY = 'relai-git-system-probe';
const DIRECTORY = 'bin/relai-native/linux-x64';
export const SYSTEM_GIT_PROBE_BINARY_PATH = DIRECTORY + '/' + BINARY;
export const SYSTEM_GIT_PROBE_MANIFEST_PATH = DIRECTORY + '/git-system-probe.json';
const MAX_BINARY_BYTES = 8 * 1024 * 1024;
const MAX_MANIFEST_BYTES = 512;

function need(condition, message) {
  if (!condition) throw new Error('System Git probe build: ' + message);
}

function linuxHost() {
  need(process.platform === 'linux' && process.arch === 'x64', 'requires native Linux x64');
}

function regular(file) {
  const st = fs.lstatSync(file, { throwIfNoEntry:false });
  need(st?.isFile() && fs.realpathSync(file) === file, 'expected a regular file at ' + file);
  return st;
}

function writableDirectory(file) {
  const st = fs.lstatSync(file, { throwIfNoEntry:false });
  need(st?.isDirectory() && fs.realpathSync(file) === file && st.uid === process.getuid()
    && (st.mode & 0o022) === 0, 'output must remain inside a private, real, caller-owned directory');
}

function outputPaths(outputRoot, createDirectories) {
  need(typeof outputRoot === 'string' && path.isAbsolute(outputRoot), 'explicit absolute outputRoot is required');
  const root = path.resolve(outputRoot);
  writableDirectory(root);
  let dir = root;
  for (const part of DIRECTORY.split('/')) {
    dir = path.join(dir, part);
    if (createDirectories && !fs.lstatSync(dir, { throwIfNoEntry:false })) {
      try { fs.mkdirSync(dir, { mode:0o755 }); } catch (err) { if (err.code !== 'EEXIST') throw err; }
    }
    writableDirectory(dir);
  }
  return { binary:path.join(root, SYSTEM_GIT_PROBE_BINARY_PATH), manifest:path.join(root, SYSTEM_GIT_PROBE_MANIFEST_PATH) };
}

function readBounded(file, size, mode) {
  const fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
  try {
    const st = fs.fstatSync(fd);
    need(st.isFile() && st.uid === process.getuid() && st.nlink === 1 && st.size === size
      && (st.mode & 0o777) === mode, 'unexpected packaged file size, ownership, or mode');
    const bytes = Buffer.alloc(size), extra = Buffer.alloc(1);
    let offset = 0;
    while (offset < size) {
      const count = fs.readSync(fd, bytes, offset, size - offset, null);
      need(count > 0, 'packaged file ended early');
      offset += count;
    }
    need(fs.readSync(fd, extra, 0, extra.length, null) === 0, 'packaged file grew during verification');
    return bytes;
  } finally { fs.closeSync(fd); }
}

function linuxElf(bytes) {
  return bytes.length >= 64 && bytes.length <= MAX_BINARY_BYTES && bytes.readUInt32BE(0) === 0x7f454c46
    && bytes[4] === 2 && bytes[5] === 1 && bytes[6] === 1
    && [2, 3].includes(bytes.readUInt16LE(16)) && bytes.readUInt16LE(18) === 62;
}

function receiptFor(bytes) {
  return { schemaVersion:1, platform:'linux', arch:'x64', binary:BINARY,
    sha256:createHash('sha256').update(bytes).digest('hex'), size:bytes.length };
}

export function verifySystemGitProbe(outputRoot, expected) {
  linuxHost();
  const names = outputPaths(outputRoot, false);
  need(expected && Object.keys(expected).sort().join(',') === 'arch,binary,platform,schemaVersion,sha256,size'
    && expected.schemaVersion === 1 && expected.platform === 'linux' && expected.arch === 'x64'
    && expected.binary === BINARY && typeof expected.sha256 === 'string' && /^[a-f0-9]{64}$/u.test(expected.sha256)
    && Number.isSafeInteger(expected.size) && expected.size >= 64 && expected.size <= MAX_BINARY_BYTES,
  'invalid expected build receipt');
  const manifest = Buffer.from(JSON.stringify(expected) + '\n');
  need(manifest.length <= MAX_MANIFEST_BYTES
    && readBounded(names.manifest, manifest.length, 0o644).equals(manifest), 'packaged manifest differs from build receipt');
  const binary = readBounded(names.binary, expected.size, 0o755);
  need(linuxElf(binary) && receiptFor(binary).sha256 === expected.sha256, 'packaged Linux x64 ELF differs from build receipt');
}

function pinnedToolchain(bin) {
  if (bin === undefined) {
    const home = process.env.RUSTUP_HOME || path.join(os.homedir(), '.rustup');
    need(path.isAbsolute(home), 'RUSTUP_HOME must be absolute');
    bin = path.join(home, 'toolchains', VERSION + '-' + TRIPLE, 'bin');
  }
  need(typeof bin === 'string' && path.isAbsolute(bin), 'use the installed Rust ' + VERSION + ' toolchain');
  const directory = fs.realpathSync(bin), cargo = path.join(directory, 'cargo'), rustc = path.join(directory, 'rustc');
  for (const file of [cargo, rustc]) {
    regular(file);
    fs.accessSync(file, fs.constants.X_OK);
  }
  return { cargo, rustc };
}

function writeOwn(file, bytes, mode) {
  const fd = fs.openSync(file, 'wx', mode);
  try {
    fs.fchmodSync(fd, mode);
    fs.writeFileSync(fd, bytes);
  } catch (err) {
    fs.unlinkSync(file);
    throw err;
  } finally { fs.closeSync(fd); }
}

export function buildSystemGitProbe({ rootDir = ROOT, outputRoot, toolchainBin } = {}) {
  linuxHost();
  const root = fs.realpathSync(rootDir);
  const crate = path.join(root, 'crates', BINARY), manifest = path.join(crate, 'Cargo.toml');
  regular(manifest);
  regular(path.join(crate, 'Cargo.lock'));
  const names = outputPaths(outputRoot, true);
  for (const file of Object.values(names)) need(!fs.lstatSync(file, { throwIfNoEntry:false }), 'refusing occupied output ' + file);
  const { cargo, rustc } = pinnedToolchain(toolchainBin);
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-system-git-probe-build-'));
  try {
    const env = { RUSTC:rustc, CARGO_NET_OFFLINE:'true', CARGO_INCREMENTAL:'0', CARGO_BUILD_JOBS:'1', LC_ALL:'C' };
    for (const key of ['PATH', 'HOME', 'CARGO_HOME', 'TMPDIR']) if (process.env[key]) env[key] = process.env[key];
    function run(exe, args, timeout) {
      const result = spawnSync(exe, args, { cwd:work, env, timeout, shell:false, encoding:'utf8', maxBuffer:4 * 1024 * 1024 });
      if (result.error) throw result.error;
      need(result.status === 0, path.basename(exe) + ' failed: ' + String(result.stderr || result.signal || result.status).slice(-2000));
      return result.stdout;
    }
    const version = run(rustc, ['-vV'], 15000).split(/\r?\n/u);
    need(version.includes('release: ' + VERSION) && version.includes('host: ' + TRIPLE)
      && run(cargo, ['--version'], 15000).startsWith('cargo ' + VERSION + ' '), 'expected native Rust and Cargo ' + VERSION);
    // Use only production default features; no test executable with fixture authority is admitted.
    run(cargo, ['build', '--manifest-path', manifest, '--bin', BINARY, '--target', TRIPLE,
      '--target-dir', work, '--release', '--locked', '--offline'], 180000);
    const file = path.join(work, TRIPLE, 'release', BINARY), st = regular(file);
    need(st.size >= 64 && st.size <= MAX_BINARY_BYTES && (st.mode & 0o100) !== 0, 'invalid built executable size or mode');
    const bytes = fs.readFileSync(file);
    need(bytes.length === st.size && linuxElf(bytes), 'build did not produce the bounded Linux x64 ELF');
    const receipt = receiptFor(bytes);
    const created = [];
    try {
      writeOwn(names.binary, bytes, 0o755);
      created.push(names.binary);
      writeOwn(names.manifest, Buffer.from(JSON.stringify(receipt) + '\n'), 0o644);
      created.push(names.manifest);
      verifySystemGitProbe(outputRoot, receipt);
      return receipt;
    } catch (err) {
      for (const output of created.reverse()) fs.unlinkSync(output);
      throw err;
    }
  } finally { fs.rmSync(work, { recursive:true }); }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const options = {};
  const flags = new Map([['--output-root', 'outputRoot'], ['--toolchain-bin', 'toolchainBin']]);
  for (let i = 2; i < process.argv.length; i += 2) {
    const key = flags.get(process.argv[i]), value = process.argv[i + 1];
    need(key && !Object.hasOwn(options, key) && value && path.isAbsolute(value),
      'expected --output-root /directory and optional --toolchain-bin /directory');
    options[key] = value;
  }
  console.log(JSON.stringify(buildSystemGitProbe(options)));
}

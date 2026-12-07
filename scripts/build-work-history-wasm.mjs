import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(import.meta.dirname, '..');
const RUST = '1.95.0';
const TARGET = 'wasm32-unknown-unknown';
const CRATE = 'relai-work-history-wasm';
export const WORK_HISTORY_WASM_PATH = 'bin/relai-native/work-history/project.wasm';
export const MAX_WORK_HISTORY_WASM_BYTES = 256 * 1024;
const MAX_MEMORY = 2 * 1024 * 1024;
const FRAME_BYTES = 2048 * 2;

function check(condition, text) {
  if (!condition) throw new Error('Work History WASM: ' + text);
}
function regular(file) {
  check(fs.lstatSync(file, { throwIfNoEntry:false })?.isFile() && fs.realpathSync(file) === file,
    'expected a regular file at ' + file);
}
function hostToolchain(bin) {
  const arch = { x64:'x86_64', arm64:'aarch64' }[process.arch];
  const suffixes = { linux:['unknown-linux-gnu', 'unknown-linux-musl'], win32:['pc-windows-msvc', 'pc-windows-gnu'], darwin:['apple-darwin'] }[process.platform];
  check(arch && suffixes, 'unsupported build host');
  const hosts = suffixes.map(s => arch + '-' + s);
  if (bin === undefined) {
    // Resolve only an installed, exact Rustup toolchain. Never download a
    // target/toolchain implicitly or execute a rustup proxy from PATH.
    const home = process.env.RUSTUP_HOME || path.join(os.homedir(), '.rustup');
    check(path.isAbsolute(home), 'RUSTUP_HOME must be absolute');
    bin = hosts.map(host => path.join(home, 'toolchains', RUST + '-' + host, 'bin'))
      .find(dir => fs.lstatSync(dir, { throwIfNoEntry:false })?.isDirectory());
  }
  check(typeof bin === 'string' && path.isAbsolute(bin), 'install Rust ' + RUST + ' with target ' + TARGET + ' before building');
  const directory = fs.realpathSync(bin);
  const extension = process.platform === 'win32' ? '.exe' : '';
  const cargo = path.join(directory, 'cargo' + extension), rustc = path.join(directory, 'rustc' + extension);
  regular(cargo); regular(rustc);
  return { cargo, rustc, hosts };
}

// Validate the import-free build output, never a downloaded or caller-supplied module.
// A package verifier can check the verified receipt against its own archive bytes.
export function verifyWorkHistoryWasm(bytes) {
  check(bytes instanceof Uint8Array && bytes.length > 8 && bytes.length <= MAX_WORK_HISTORY_WASM_BYTES, 'invalid module size');
  const module = new WebAssembly.Module(bytes);
  check(WebAssembly.Module.imports(module).length === 0, 'module cannot import host functionality');
  const exports = WebAssembly.Module.exports(module).map(({ name, kind }) => name + ':' + kind).sort();
  const expected = ['__data_end:global', '__heap_base:global', 'abi_version:function', 'input_ptr:function', 'memory:memory', 'output_ptr:function', 'project:function'];
  check(exports.join('|') === expected.sort().join('|'), 'unexpected module exports');
  // The module has one bounded private memory and no start function. Inspect these
  // declarations before instantiation, so oversized initial memory cannot allocate.
  let i = 8, initialPages = 0;
  function u32() {
    let result = 0;
    for (let shift = 0; shift <= 28 && i < bytes.length; shift += 7) {
      const byte = bytes[i++];
      result += (byte & 127) * 2 ** shift;
      if (byte < 128) return result;
    }
    throw Error('Work History WASM: invalid section length');
  }
  while (i < bytes.length) {
    const id = bytes[i++], n = u32(), end = i + n;
    check(end <= bytes.length && id !== 8, 'invalid or executable start section');
    if (id === 5) {
      check(u32() === 1 && u32() === 1, 'expected one non-shared memory with a maximum');
      initialPages = u32();
      const maxPages = u32();
      check(initialPages > 0 && initialPages <= maxPages && maxPages * 65536 <= MAX_MEMORY && i === end, 'memory is not bounded');
    }
    i = end;
  }
  check(initialPages !== 0, 'memory missing');
  const e = new WebAssembly.Instance(module).exports;
  for (const symbol of [e.__data_end, e.__heap_base]) {
    check(Number.isInteger(symbol.value) && symbol.value >= 0 && symbol.value <= e.memory.buffer.byteLength, 'invalid linker boundary');
    let immutable = false;
    const value = symbol.value;
    try { symbol.value = value; } catch (err) { immutable = err instanceof TypeError; }
    check(immutable, 'mutable linker export');
  }
  check(e.abi_version.length === 0 && e.abi_version() === 1 && e.project.length === 2 && e.input_ptr.length === 0 && e.output_ptr.length === 0, 'incompatible ABI');
  const a = e.input_ptr(), b = e.output_ptr(), limit = initialPages * 65536;
  check(e.memory.buffer.byteLength === limit && [a,b].every(v => Number.isInteger(v) && v >= 0 && v % 2 === 0 && v + FRAME_BYTES <= limit)
    && Math.abs(a-b) >= FRAME_BYTES, 'incompatible ABI buffers');
  return { assetPath:WORK_HISTORY_WASM_PATH, sha256:createHash('sha256').update(bytes).digest('hex'), size:bytes.length, abiVersion:1 };
}

export function buildWorkHistoryWasm({ rootDir = ROOT, outputRoot = rootDir, toolchainBin } = {}) {
  const root = fs.realpathSync(rootDir), output = fs.realpathSync(outputRoot);
  const { cargo, rustc, hosts } = hostToolchain(toolchainBin);
  const crate = path.join(root, 'crates', CRATE), manifest = path.join(crate, 'Cargo.toml');
  regular(manifest); regular(path.join(crate, 'Cargo.lock'));
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-work-history-build-'));
  try {
    const env = { RUSTC:rustc, CARGO_NET_OFFLINE:'true', CARGO_INCREMENTAL:'0', CARGO_BUILD_JOBS:'1', LC_ALL:'C' };
    // Cargo must link build.rs for the build HOST before producing wasm32.
    // Preserve the SDK/linker environment on Windows/macOS, not Rust flags,
    // compiler wrappers, registry credentials or application settings.
    const sdk = process.platform === 'win32' ? ['ProgramFiles', 'ProgramFiles(x86)', 'ProgramData',
      'LOCALAPPDATA', 'LIB', 'LIBPATH', 'INCLUDE', 'VSINSTALLDIR', 'VCINSTALLDIR', 'VCToolsInstallDir',
      'WindowsSdkDir', 'WindowsSDKVersion', 'UniversalCRTSdkDir', 'UCRTVersion']
      : process.platform === 'darwin' ? ['DEVELOPER_DIR', 'SDKROOT', 'MACOSX_DEPLOYMENT_TARGET'] : [];
    for (const key of ['PATH', 'HOME', 'USERPROFILE', 'SYSTEMROOT', 'SystemDrive', 'TEMP', 'TMP', 'TMPDIR', 'CARGO_HOME', ...sdk]) {
      if (process.env[key]) env[key] = process.env[key];
    }
    function run(exe, args, timeout) {
      const r = spawnSync(exe, args, { cwd:work, env, timeout, shell:false, windowsHide:true, encoding:'utf8', maxBuffer:4*1024*1024 });
      if (r.error) throw r.error;
      check(r.status === 0, path.basename(exe) + ' failed: ' + (r.stderr || r.signal || r.status).toString().slice(-2000));
      return r.stdout;
    }
    const version = run(rustc, ['-vV'], 15000).split(/\r?\n/u);
    check(version.includes('release: ' + RUST) && hosts.some(host => version.includes('host: ' + host)), 'expected native Rust ' + RUST);
    check(run(cargo, ['--version'], 15000).startsWith('cargo ' + RUST + ' '), 'expected Cargo ' + RUST);
    run(cargo, ['build', '--manifest-path', manifest, '--lib', '--locked', '--offline', '--target', TARGET,
      '--target-dir', work, '--release'], 180000);
    const built = path.join(work, TARGET, 'release', 'relai_work_history_wasm.wasm');
    regular(built);
    check(fs.statSync(built).size <= MAX_WORK_HISTORY_WASM_BYTES, 'build output exceeds its limit');
    const bytes = fs.readFileSync(built), receipt = verifyWorkHistoryWasm(bytes);
    let dir = output;
    for (const part of WORK_HISTORY_WASM_PATH.split('/').slice(0, -1)) {
      dir = path.join(dir, part);
      fs.mkdirSync(dir, { recursive:true });
      check(fs.lstatSync(dir).isDirectory() && dir === fs.realpathSync(dir), 'output directory crosses symlink');
    }
    const target = path.join(dir, 'project.wasm');
    const existing = fs.lstatSync(target, { throwIfNoEntry:false });
    if (existing) {
      check(existing.isFile() && existing.nlink === 1 && target === fs.realpathSync(target), 'output is not an ordinary generated asset');
      check(existing.size > 8 && existing.size <= MAX_WORK_HISTORY_WASM_BYTES, 'refusing to replace an unrelated file');
      const prior = fs.readFileSync(target);
      if (prior.equals(bytes)) return receipt;
      check(prior.readUInt32BE(0) === 0x0061736d && prior.readUInt32LE(4) === 1, 'refusing to replace a non-WASM file');
    }
    // Publish an entire verified artifact or none. Stage on the same volume
    // for atomic replacement under Windows/POSIX; never write through a link.
    const tmp = fs.mkdtempSync(path.join(dir, '.work-history-'));
    try {
      const leaf = path.join(tmp, 'project.wasm');
      fs.writeFileSync(leaf, bytes, { flag:'wx', mode:0o644 });
      fs.renameSync(leaf, target);
    } finally { fs.rmSync(tmp, { recursive:true }); }
    return receipt;
  } finally { fs.rmSync(work, { recursive:true }); }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const opts = {};
  const keys = new Map([['--output-root','outputRoot'], ['--toolchain-bin','toolchainBin']]);
  for (let i=2; i<process.argv.length; i+=2) {
    const key = keys.get(process.argv[i]), value = process.argv[i+1];
    check(key && !Object.hasOwn(opts, key) && value && path.isAbsolute(value), 'expected optional --output-root /directory and --toolchain-bin /directory');
    opts[key] = value;
  }
  console.log(JSON.stringify(buildWorkHistoryWasm(opts)));
}

// Source/developer preparation and the normal Electron release use the same
// desktop-enabled canonical CLI. The default stdio binary remains headless.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(import.meta.dirname, '..');
const VERSION = '1.95.0';
const TRIPLES = { 'linux-x64':'x86_64-unknown-linux-gnu', 'win32-x64':'x86_64-pc-windows-msvc',
  'darwin-x64':'x86_64-apple-darwin', 'darwin-arm64':'aarch64-apple-darwin' };
export const DESKTOP_BACKEND_DIRECTORY = 'bin/relai-native/desktop-backend';
export function desktopBackendAssetPath(platform) {
  return DESKTOP_BACKEND_DIRECTORY + '/relai-mcp' + (platform === 'win32' ? '.exe' : '');
}

function need(ok, message) {
  if (!ok) throw new Error('Desktop backend: ' + message);
}
function regular(file) {
  const stat = fs.lstatSync(file, { throwIfNoEntry:false });
  need(stat?.isFile() && fs.realpathSync(file) === file, 'expected regular file: ' + file);
  return stat;
}
function destination(root, create) {
  let dir = fs.realpathSync(root);
  for (const part of DESKTOP_BACKEND_DIRECTORY.split('/')) {
    dir = path.join(dir, part);
    if (create && !fs.lstatSync(dir, { throwIfNoEntry:false })) fs.mkdirSync(dir);
    need(fs.lstatSync(dir).isDirectory() && fs.realpathSync(dir) === dir, 'output crosses a linked directory');
  }
  const name = path.basename(desktopBackendAssetPath(process.platform));
  need(fs.readdirSync(dir).every(entry => entry === name), 'unexpected file in dedicated backend resource directory');
  return path.join(dir, name);
}
function fingerprint(file) {
  const st = regular(file);
  need(st.size >= 64 && st.size <= 64 * 1024 * 1024, 'invalid executable size');
  need(process.platform === 'win32' || (st.mode & 0o111) !== 0, 'missing execute permission');
  const bytes = fs.readFileSync(file);
  const valid = process.platform === 'linux' ? bytes.readUInt32BE(0) === 0x7f454c46 && bytes[4] === 2
    && bytes[5] === 1 && bytes.readUInt16LE(18) === 62
    : process.platform === 'win32' ? bytes.toString('ascii', 0, 2) === 'MZ' && bytes.readUInt32LE(60) <= bytes.length - 6
      && bytes.readUInt32LE(bytes.readUInt32LE(60)) === 0x4550 && bytes.readUInt16LE(bytes.readUInt32LE(60) + 4) === 0x8664
      : process.platform === 'darwin' && bytes.readUInt32LE(0) === 0xfeedfacf
        && bytes.readUInt32LE(4) === (process.arch === 'arm64' ? 0x0100000c : 0x01000007);
  need(valid && bytes.length === st.size, 'not a native host executable');
  return { assetPath:desktopBackendAssetPath(process.platform), size:bytes.length, sha256:createHash('sha256').update(bytes).digest('hex') };
}
export function verifyDesktopBackend(root, receipt) {
  const actual = fingerprint(destination(root, false));
  need(actual.assetPath === receipt.assetPath && actual.size === receipt.size && actual.sha256 === receipt.sha256,
    'packaged executable differs from the locked canonical build');
}
export function buildDesktopBackend({ rootDir = ROOT, outputRoot = rootDir } = {}) {
  const triple = TRIPLES[process.platform + '-' + process.arch];
  need(triple, 'requires a supported native release host');
  const root = fs.realpathSync(rootDir), crate = path.join(root, 'crates', 'relai-mcp'), manifest = path.join(crate, 'Cargo.toml');
  regular(manifest); regular(path.join(crate, 'Cargo.lock'));
  const home = process.env.RUSTUP_HOME || path.join(os.homedir(), '.rustup');
  need(path.isAbsolute(home), 'RUSTUP_HOME must be absolute');
  const bin = fs.realpathSync(path.join(home, 'toolchains', VERSION + '-' + triple, 'bin'));
  const suffix = process.platform === 'win32' ? '.exe' : '';
  const cargo = path.join(bin, 'cargo' + suffix), rustc = path.join(bin, 'rustc' + suffix);
  regular(cargo); regular(rustc);
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'relai-desktop-backend-')));
  try {
    const env = { RUSTC:rustc, CARGO_NET_OFFLINE:'true', CARGO_INCREMENTAL:'0', CARGO_BUILD_JOBS:'2', LC_ALL:'C' };
    const sdk = process.platform === 'win32' ? ['ProgramFiles', 'ProgramFiles(x86)', 'ProgramData', 'LOCALAPPDATA',
      'LIB', 'LIBPATH', 'INCLUDE', 'VSINSTALLDIR', 'VCINSTALLDIR', 'VCToolsInstallDir', 'WindowsSdkDir',
      'WindowsSDKVersion', 'UniversalCRTSdkDir', 'UCRTVersion'] : ['DEVELOPER_DIR', 'SDKROOT', 'MACOSX_DEPLOYMENT_TARGET'];
    for (const key of ['PATH', 'HOME', 'USERPROFILE', 'SYSTEMROOT', 'SystemDrive', 'TEMP', 'TMP', 'TMPDIR', 'CARGO_HOME', ...sdk]) {
      if (process.env[key]) env[key] = process.env[key];
    }
    const run = (exe, args) => {
      const r = spawnSync(exe, args, { cwd:tmp, env, encoding:'utf8', timeout:600_000, maxBuffer:4*1024*1024, windowsHide:true });
      if (r.error) throw r.error;
      need(r.status === 0, String(r.stderr || r.signal || r.status).slice(-2600));
      return r.stdout;
    };
    const version = run(rustc, ['-vV']).split(/\r?\n/u);
    need(version.includes('release: ' + VERSION) && version.includes('host: ' + triple)
      && run(cargo, ['--version']).startsWith('cargo ' + VERSION + ' '), 'expected pinned native Rust and Cargo');
    const windows = process.platform === 'win32';
    const owner = path.join(root, 'crates', 'relai-appimage-feed');
    const ownerManifest = path.join(owner, 'Cargo.toml');
    const buildFlags = ['--target', triple, '--target-dir', tmp, '--locked', '--offline', '--release'];
    const release = path.join(tmp, triple, 'release');
    const executable = path.join(release, 'relai-appimage-feed.exe');
    const built = path.join(release, 'relai-mcp' + suffix);
    let ownerSha, buildReceipt;
    if (windows) {
      // Bootstrap only the packaging owner with the checked Cargo. Its build
      // command takes no paths or switches and never publishes the PE.
      regular(ownerManifest); regular(path.join(owner, 'Cargo.lock'));
      env.CARGO = cargo;
      run(cargo, ['build', '--manifest-path', ownerManifest, '--bin', 'relai-appimage-feed', ...buildFlags]);
      ownerSha = fingerprint(executable).sha256;
      buildReceipt = JSON.parse(run(executable, ['--windows-build-desktop-backend']));
    } else {
      const features = ['desktop-project-folder', 'desktop-window-session', 'desktop-project-status'];
      run(cargo, ['build', '--manifest-path', manifest, '--bin', 'relai-mcp', '--features', features.join(','), ...buildFlags]);
    }
    const receipt = fingerprint(built);
    if (windows || process.platform === 'linux') {
      // Keep independent measurement before staging as well as after it.
      let staged;
      if (windows) {
        need(buildReceipt?.assetPath === receipt.assetPath && buildReceipt.size === receipt.size
          && buildReceipt.sha256 === receipt.sha256,
          'the Windows build receipt does not match the measured Cargo output');
        need(fingerprint(executable).sha256 === ownerSha, 'Windows packaging owner changed during compilation');
        staged = JSON.parse(run(executable, ['--windows-desktop-backend', fs.realpathSync(outputRoot), receipt.sha256]));
      } else {
        regular(ownerManifest); regular(path.join(owner, 'Cargo.lock'));
        staged = JSON.parse(run(cargo, ['run', '--quiet', '--manifest-path', ownerManifest, ...buildFlags,
          '--', '--linux-desktop-backend', path.resolve(outputRoot), receipt.sha256]));
      }
      need(staged.assetPath === receipt.assetPath && staged.size === receipt.size && staged.sha256 === receipt.sha256,
        'the ' + (windows ? 'Windows' : 'Linux') + ' staging receipt does not match the locked canonical build');
      verifyDesktopBackend(outputRoot, receipt);
      if (windows) console.error('RELAI_WINDOWS_DESKTOP_BUILD=rust locked offline measured-before-staging');
      console.error((windows ? 'RELAI_WINDOWS_DESKTOP_BACKEND=rust sha256=' : 'RELAI_LINUX_DESKTOP_BACKEND=rust sha256=')
        + receipt.sha256);
      return receipt;
    }
    // Only macOS still uses the original staging path.
    const target = destination(outputRoot, true);
    const old = fs.lstatSync(target, { throwIfNoEntry:false });
    if (old) {
      need(old.isFile() && old.nlink === 1, 'refusing to overwrite an unrelated file or link');
      if (fingerprint(target).sha256 === receipt.sha256) return receipt;
    }
    // Publish a complete generated executable on the destination volume.
    const stage = fs.mkdtempSync(path.join(path.dirname(target), '.build-'));
    try {
      const staged = path.join(stage, path.basename(target));
      fs.copyFileSync(built, staged, fs.constants.COPYFILE_EXCL);
      fs.chmodSync(staged, 0o755);
      fs.renameSync(staged, target);
    } finally { fs.rmSync(stage, { recursive:true }); }
    verifyDesktopBackend(outputRoot, receipt);
    return receipt;
  } finally { fs.rmSync(tmp, { recursive:true }); }
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.length !== 2) throw new Error('Usage: node scripts/build-desktop-backend.mjs');
  console.log(JSON.stringify(buildDesktopBackend()));
}

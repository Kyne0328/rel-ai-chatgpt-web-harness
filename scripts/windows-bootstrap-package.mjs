// Only the normal installed Windows archive uses this split. The Rust
// bootstrap's compiled pins are authority; the JSON is packaging evidence.
import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { extractFile, statFile, uncache } from '@electron/asar';

const STABLE = 'Rel.AI MCP.exe';
const ELECTRON = 'Rel.AI MCP Electron.exe';
const BACKEND = 'resources/bin/relai-native/desktop-backend/relai-mcp.exe';
const SEAL = 'resources/relai-windows-bootstrap.json';
const ASAR = 'resources/app.asar';
const CLIPBOARD_PIN = 'build/installed-clipboard-backend-pin.json';
const MAX_EXE_BYTES = 512 * 1024 * 1024;
const VERSION = /^(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})$/;
const ICONS = new Set([3, 14]); // RT_ICON / RT_GROUP_ICON

function absent(file) {
  if (fs.lstatSync(file, { throwIfNoEntry: false })) {
    throw new Error('Windows bootstrap requires an unoccupied staging path.');
  }
}

function readRegular(file, cap) {
  const initial = fs.lstatSync(file, { bigint: true });
  if (!initial.isFile() || initial.size === 0n || initial.size > BigInt(cap)
      || fs.realpathSync(file) !== path.resolve(file)) {
    throw new Error('Windows bootstrap expected a bounded regular file.');
  }
  const fd = fs.openSync(file, 'r');
  const same = stat => stat.isFile() && ['dev', 'ino', 'size', 'mtimeNs', 'ctimeNs']
    .every(key => stat[key] === initial[key]);
  try {
    if (!same(fs.fstatSync(fd, { bigint: true }))) throw new Error('Windows bootstrap file changed before read.');
    const bytes = Buffer.alloc(Number(initial.size));
    let offset = 0;
    while (offset < bytes.length) {
      const read = fs.readSync(fd, bytes, offset, bytes.length - offset);
      if (read === 0) throw new Error('Windows bootstrap file was truncated during read.');
      offset += read;
    }
    if (!same(fs.fstatSync(fd, { bigint: true })) || !same(fs.lstatSync(file, { bigint: true }))) {
      throw new Error('Windows bootstrap file changed during read.');
    }
    return bytes;
  } finally {
    fs.closeSync(fd);
  }
}

// npm ci verifies the locked tarball. Resolve only its installed Node ESM
// export, never by an ambient module lookup or another workspace's package.
export async function loadWindowsPeLibrary(electronRoot, lockfile) {
  const locked = lockfile?.packages?.['node_modules/pe-library'];
  const directory = path.resolve(electronRoot, 'node_modules', 'pe-library');
  const entry = './dist/index.mjs';
  const manifest = JSON.parse(readRegular(path.join(directory, 'package.json'), 32 * 1024).toString('utf8'));
  if (manifest.name !== 'pe-library' || !locked?.version || manifest.version !== locked.version
      || !/^sha512-[A-Za-z0-9+/]{86}==$/.test(locked.integrity || '') || manifest.exports?.node?.import !== entry) {
    throw new Error('Installed Windows PE package does not match the Electron lockfile and Node ESM entry.');
  }
  const file = path.join(directory, entry);
  readRegular(file, 32 * 1024);
  const library = await import(pathToFileURL(file).href);
  if (library.version !== locked.version || typeof library.NtExecutable !== 'function'
      || typeof library.NtExecutableResource !== 'function') {
    throw new Error('Unexpected Windows PE ESM exports.');
  }
  return library;
}

function record(bytes) {
  return { sha256: crypto.createHash('sha256').update(bytes).digest('hex'), size: bytes.length };
}

// The builder embeds the exact backend measurement inside the Electron ASAR
// before the launcher pins both PEs. Neither the mutable inventory nor a
// runtime environment variable can select an executable or supply its digest.
function pinBytes(backend) {
  if (backend === null) return Buffer.from('null\n'); // Unsplit development build only.
  if (backend?.assetPath !== BACKEND.slice('resources/'.length)
      || !Number.isSafeInteger(backend.size) || backend.size < 64 || backend.size > 64 * 1024 * 1024
      || typeof backend.sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(backend.sha256)) {
    throw new Error('Invalid measured Windows clipboard backend.');
  }
  return Buffer.from(JSON.stringify({ size: backend.size, sha256: backend.sha256 }) + '\n');
}

function removeStagedPin(pin, created) {
  const current = fs.lstatSync(pin, { bigint: true });
  if (!current.isFile() || current.nlink !== 1n || current.dev !== created.dev || current.ino !== created.ino) {
    throw new Error('Windows clipboard pin was replaced during packaging.');
  }
  fs.unlinkSync(pin);
}

export function withWindowsClipboardPin(electronRoot, backend, build) {
  const pin = path.join(fs.realpathSync(electronRoot), CLIPBOARD_PIN);
  if (fs.realpathSync(path.dirname(pin)) !== path.dirname(pin)) {
    throw new Error('Expected an ordinary Windows clipboard pin directory.');
  }
  const bytes = pinBytes(backend);
  const fd = fs.openSync(pin, 'wx', 0o600);
  const created = fs.fstatSync(fd, { bigint: true });
  try {
    fs.writeFileSync(fd, bytes);
    return build();
  } finally {
    fs.closeSync(fd);
    removeStagedPin(pin, created);
  }
}

export function verifyWindowsClipboardPin(archive, backend) {
  const key = path.normalize(CLIPBOARD_PIN);
  const expected = pinBytes(backend);
  uncache(archive);
  const stat = statFile(archive, key, false);
  if (stat.unpacked || stat.link || typeof stat.offset !== 'string' || stat.size !== expected.length
      || stat.integrity?.algorithm !== 'SHA256' || stat.integrity.hash !== record(expected).sha256
      || !extractFile(archive, key, false).equals(expected)) {
    throw new Error('Windows ASAR does not contain the integrity-protected clipboard backend pin.');
  }
}

function assertUnsignedX64(bytes) {
  const invalid = () => new Error('Windows bootstrap expected a native x64 PE executable.');
  if (bytes.length < 0x40 || bytes.toString('ascii', 0, 2) !== 'MZ') throw invalid();
  const pe = bytes.readUInt32LE(0x3c);
  const opt = pe + 24;
  if (pe < 0x40 || opt + 152 > bytes.length || bytes.readUInt32LE(pe) !== 0x4550
      || bytes.readUInt16LE(pe + 4) !== 0x8664 || bytes.readUInt16LE(pe + 20) < 152
      || bytes.readUInt16LE(opt) !== 0x20b || bytes.readUInt32LE(opt + 108) < 5) throw invalid();
  // The prepackaged archive pass does not sign payload executables.
  // Never replace a signed product executable with an unsigned bootstrap.
  if (bytes.readUInt32LE(opt + 144) !== 0 || bytes.readUInt32LE(opt + 148) !== 0) {
    throw new Error('Cannot substitute an unsigned Windows bootstrap in a signed package.');
  }
}

function addShortcutIcon(electron, launcher, { NtExecutable, NtExecutableResource }) {
  const source = NtExecutableResource.from(NtExecutable.from(electron));
  const icons = source.entries.filter(entry => ICONS.has(entry.type));
  if (!icons.some(entry => entry.type === 3) || !icons.some(entry => entry.type === 14)) {
    throw new Error('The product executable has no complete Windows shortcut icon.');
  }
  const target = NtExecutable.from(launcher);
  const resources = NtExecutableResource.from(target);
  const keep = resources.entries.filter(entry => !ICONS.has(entry.type));
  resources.entries.splice(0, resources.entries.length, ...keep, ...icons);
  resources.outputResource(target);
  const output = Buffer.from(target.generate());
  assertUnsignedX64(output);
  const signature = entries => entries.filter(entry => ICONS.has(entry.type))
    .map(({ type, id, lang, codepage, bin }) => JSON.stringify({ type, id, lang, codepage, ...record(Buffer.from(bin)) })).sort();
  if (!isDeepStrictEqual(signature(NtExecutableResource.from(NtExecutable.from(output)).entries), signature(icons))) {
    throw new Error('Windows bootstrap shortcut icon changed.');
  }
  return output;
}

function verifySplit(directory, expected, expectedAsar) {
  const actual = JSON.parse(readRegular(path.join(directory, SEAL), 1024).toString('utf8'));
  if (!isDeepStrictEqual(actual, expected)
      || !isDeepStrictEqual(record(readRegular(path.join(directory, ASAR), MAX_EXE_BYTES)), expectedAsar)
      || !isDeepStrictEqual(record(readRegular(path.join(directory, ELECTRON), MAX_EXE_BYTES)), expected.electron)
      || !isDeepStrictEqual(record(readRegular(path.join(directory, BACKEND), MAX_EXE_BYTES)), expected.backend)
      || !isDeepStrictEqual(record(readRegular(path.join(directory, STABLE), MAX_EXE_BYTES)), expected.launcher)) {
    throw new Error('The Windows NSIS bootstrap files do not match the measured package inventory.');
  }
}

export function stageWindowsBootstrap({ directory, version, build, peLibrary, measuredBackend }) {
  if (!VERSION.test(version)) throw new Error('Unsupported Windows bootstrap package version.');
  const stable = path.join(directory, STABLE), child = path.join(directory, ELECTRON), seal = path.join(directory, SEAL);
  absent(child);
  absent(seal);
  const source = readRegular(stable, MAX_EXE_BYTES);
  assertUnsignedX64(source);
  const electron = record(source);
  const backendPath = path.join(directory, BACKEND);
  const backend = record(readRegular(backendPath, MAX_EXE_BYTES));
  if (backend.sha256 !== measuredBackend?.sha256 || backend.size !== measuredBackend?.size) {
    throw new Error('Windows bootstrap backend differs from the locked build.');
  }
  const archivePath = path.join(directory, ASAR);
  const expectedAsar = record(readRegular(archivePath, MAX_EXE_BYTES));
  verifyWindowsClipboardPin(archivePath, measuredBackend);
  const launcher = readRegular(build({
    RELAI_WINDOWS_BOOTSTRAP_ELECTRON_SHA256: electron.sha256,
    RELAI_WINDOWS_BOOTSTRAP_ELECTRON_BYTES: String(electron.size),
    RELAI_WINDOWS_BOOTSTRAP_BACKEND_SHA256: backend.sha256,
    RELAI_WINDOWS_BOOTSTRAP_BACKEND_BYTES: String(backend.size),
    RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION: version
  }), MAX_EXE_BYTES);
  assertUnsignedX64(launcher);
  const decorated = addShortcutIcon(source, launcher, peLibrary);
  const expected = { schemaVersion: 1, role: 'windows-nsis-bootstrap', version, electron, backend, launcher: record(decorated) };
  // Compilation may take time. Inputs must still match their compiled pins.
  if (!isDeepStrictEqual(record(readRegular(stable, MAX_EXE_BYTES)), electron)) {
    throw new Error('Sealed Electron executable changed during bootstrap compilation.');
  }
  if (!isDeepStrictEqual(record(readRegular(backendPath, MAX_EXE_BYTES)), backend)) {
    throw new Error('Sealed desktop backend changed during bootstrap compilation.');
  }
  absent(child);
  fs.renameSync(stable, child);
  fs.writeFileSync(stable, decorated, { flag: 'wx' });
  fs.writeFileSync(seal, JSON.stringify(expected) + '\n', { flag: 'wx' });
  verifySplit(directory, expected, expectedAsar);

  return Object.freeze({
    verifyExtracted(installedPayload) { verifySplit(installedPayload, expected, expectedAsar); },
    restoreUnpacked() {
      verifySplit(directory, expected, expectedAsar);
      // This private stage is not promoted unless every restore check passes.
      fs.unlinkSync(stable);
      fs.renameSync(child, stable);
      fs.unlinkSync(seal);
      absent(child);
      absent(seal);
      if (!isDeepStrictEqual(record(readRegular(stable, MAX_EXE_BYTES)), electron)) {
        throw new Error('The promoted unpacked Electron executable changed.');
      }
    }
  });
}

function extractExactMembers({ zip, type, archive, directory, members }) {
  const args = ['-sccUTF-8', '--', archive, ...members];
  const result = spawnSync(zip, ['l', '-slt', ...args], {
    encoding: 'utf8', maxBuffer: 1024 * 1024, windowsHide: true
  });
  const lines = result.stdout?.split(/\r?\n/) || [];
  const names = lines.filter(line => line.startsWith('Path = ')).slice(1)
    .map(line => line.slice(7).replaceAll('\\', '/'));
  if (result.status !== 0 || !lines.includes('Type = ' + type)
      || members.some(member => {
        const found = names.filter(name => name.toLowerCase() === member.toLowerCase());
        return found.length !== 1 || found[0] !== member;
      })) throw new Error('The Windows installer did not contain each expected bootstrap member exactly once.');
  fs.mkdirSync(directory);
  const extract = spawnSync(zip, ['x', '-y', '-o' + directory, ...args], {
    stdio: 'ignore', windowsHide: true
  });
  if (extract.status !== 0) throw new Error('Could not extract the exact Windows bootstrap members.');
}

export function verifyWindowsBootstrapArchive({ zip, installer, directory, bootstrap }) {
  // The pinned NSIS x64 template stores the application in this single
  // nested member. Inspect the completed Setup.exe without running it.
  const member = '$PLUGINSDIR/app-64.7z';
  const outer = path.join(directory, 'bootstrap-outer');
  const inner = path.join(directory, 'bootstrap-installed');
  extractExactMembers({ zip, type: 'Nsis', archive: installer, directory: outer, members: [member] });
  extractExactMembers({
    zip, type: '7z', archive: path.join(outer, member), directory: inner, members: [STABLE, ELECTRON, BACKEND, SEAL, ASAR]
  });
  bootstrap.verifyExtracted(inner);
  return inner;
}

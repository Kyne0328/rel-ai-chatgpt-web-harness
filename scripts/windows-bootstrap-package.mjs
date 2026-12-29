// The Rust launcher has separately compiled NSIS and Portable roles. The
// compiled pins are authority; the JSON records are packaging evidence.
import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { extractFile, listPackage, statFile, uncache } from '@electron/asar';

const STABLE = 'Rel.AI MCP.exe';
const ELECTRON = 'Rel.AI MCP Electron.exe';
const BACKEND = 'resources/bin/relai-native/desktop-backend/relai-mcp.exe';
const SEAL = 'resources/relai-windows-bootstrap.json';
const PORTABLE_ELECTRON = 'Rel.AI MCP Portable Electron.exe';
const PORTABLE_SEAL = 'resources/relai-windows-portable-bootstrap.json';
const PORTABLE_FORBIDDEN = Object.freeze(['resources/app-update.yml', SEAL, ELECTRON, 'latest.yml']);
const ASAR = 'resources/app.asar';
const CLIPBOARD_PIN = 'build/installed-clipboard-backend-pin.json';
const LEGACY_CLIPBOARD = 'legacy-desktop-clipboard.js';
const DEV_CLIPBOARD = 'build/' + LEGACY_CLIPBOARD;
const MAX_EXE_BYTES = 512 * 1024 * 1024;
const VERSION = /^(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})$/;
const ICONS = new Set([3, 14]); // RT_ICON / RT_GROUP_ICON

function absent(file) {
  if (fs.lstatSync(file, { throwIfNoEntry: false })) {
    throw new Error('Windows bootstrap requires an unoccupied staging path.');
  }
}

function readRegular(file, cap, singleLink = false) {
  const initial = fs.lstatSync(file, { bigint: true });
  if (!initial.isFile() || (singleLink && initial.nlink !== 1n) || initial.size === 0n || initial.size > BigInt(cap)
      || fs.realpathSync(file) !== path.resolve(file)) {
    throw new Error('Windows bootstrap expected a bounded regular file.');
  }
  const fd = fs.openSync(file, 'r');
  const same = stat => stat.isFile() && (!singleLink || stat.nlink === 1n)
    && ['dev', 'ino', 'nlink', 'size', 'mtimeNs', 'ctimeNs'].every(key => stat[key] === initial[key]);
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

function removeStagedClipboardFile(file, created, label) {
  const current = fs.lstatSync(file, { bigint: true });
  if (!current.isFile() || current.nlink !== 1n || current.dev !== created.dev || current.ino !== created.ino) {
    throw new Error(`Windows clipboard ${label} was replaced during packaging.`);
  }
  fs.unlinkSync(file);
}

function withStagedClipboardFile(file, bytes, label, build) {
  const fd = fs.openSync(file, 'wx', 0o600);
  const created = fs.fstatSync(fd, { bigint: true });
  try {
    fs.writeFileSync(fd, bytes);
    return build();
  } finally {
    fs.closeSync(fd);
    removeStagedClipboardFile(file, created, label);
  }
}

export function withWindowsClipboardPin(electronRoot, backend, build) {
  const root = fs.realpathSync(electronRoot);
  const pin = path.join(root, CLIPBOARD_PIN);
  if (fs.realpathSync(path.dirname(pin)) !== path.dirname(pin)) {
    throw new Error('Expected an ordinary Windows clipboard pin directory.');
  }
  const dev = path.join(root, DEV_CLIPBOARD);
  absent(dev);
  const bytes = pinBytes(backend);
  const run = () => withStagedClipboardFile(pin, bytes, 'pin', build);
  return backend === null
    ? withStagedClipboardFile(dev, readRegular(path.join(root, LEGACY_CLIPBOARD), 16 * 1024, true), 'development owner', run)
    : run();
}

function exactAsarFile(archive, name, expected) {
  const key = path.normalize(name);
  const stat = statFile(archive, key, false);
  return !stat.unpacked && !stat.link && typeof stat.offset === 'string' && stat.size === expected.length
    && stat.integrity?.algorithm === 'SHA256' && stat.integrity.hash === record(expected).sha256
    && extractFile(archive, key, false).equals(expected);
}

export function verifyWindowsClipboardPin(archive, backend, electronRoot) {
  uncache(archive);
  if (!exactAsarFile(archive, CLIPBOARD_PIN, pinBytes(backend))) {
    throw new Error('Windows ASAR does not contain the integrity-protected clipboard backend pin.');
  }
  const files = new Set(listPackage(archive).map(name => name.replaceAll('\\', '/').replace(/^\//, '').toLowerCase()));
  if (files.has(LEGACY_CLIPBOARD) || (backend !== null && files.has(DEV_CLIPBOARD))) {
    throw new Error('Windows ASAR contains the retired Electron MCP Clipboard effect.');
  }
  if (backend === null && !exactAsarFile(archive, DEV_CLIPBOARD,
    readRegular(path.join(electronRoot, LEGACY_CLIPBOARD), 16 * 1024, true))) {
    throw new Error('Windows development ASAR does not contain the exact Electron MCP Clipboard effect.');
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

function assertNoPortableForeignFiles(directory) {
  for (const file of PORTABLE_FORBIDDEN) absent(path.join(directory, file));
}

function verifySplit(directory, expected, expectedAsar, portable) {
  const electronName = portable ? PORTABLE_ELECTRON : ELECTRON;
  const sealName = portable ? PORTABLE_SEAL : SEAL;
  if (portable) assertNoPortableForeignFiles(directory);
  const actual = JSON.parse(readRegular(path.join(directory, sealName), 1024, portable).toString('utf8'));
  const measured = file => record(readRegular(path.join(directory, file), MAX_EXE_BYTES, portable));
  if (!isDeepStrictEqual(actual, expected)
      || !isDeepStrictEqual(measured(ASAR), expectedAsar)
      || !isDeepStrictEqual(measured(electronName), expected.electron)
      || !isDeepStrictEqual(measured(BACKEND), expected.backend)
      || !isDeepStrictEqual(measured(STABLE), expected.launcher)) {
    throw new Error(`The Windows ${portable ? 'Portable' : 'NSIS'} bootstrap files do not match the measured package inventory.`);
  }
}

export function stageWindowsBootstrap(options) {
  return stageWindowsSplit(options, false);
}

export function stageWindowsPortableBootstrap(options) {
  return stageWindowsSplit(options, true);
}

function stageWindowsSplit({ directory, version, build, peLibrary, measuredBackend, expectedAsarSha256 }, portable) {
  if (!VERSION.test(version)) throw new Error('Unsupported Windows bootstrap package version.');
  const stable = path.join(directory, STABLE);
  const child = path.join(directory, portable ? PORTABLE_ELECTRON : ELECTRON);
  const seal = path.join(directory, portable ? PORTABLE_SEAL : SEAL);
  absent(child);
  absent(seal);
  if (portable) assertNoPortableForeignFiles(directory);
  const source = readRegular(stable, MAX_EXE_BYTES, portable);
  assertUnsignedX64(source);
  const electron = record(source);
  const backendPath = path.join(directory, BACKEND);
  const backend = record(readRegular(backendPath, MAX_EXE_BYTES, portable));
  if (backend.sha256 !== measuredBackend?.sha256 || backend.size !== measuredBackend?.size) {
    throw new Error('Windows bootstrap backend differs from the locked build.');
  }
  const archivePath = path.join(directory, ASAR);
  const expectedAsar = record(readRegular(archivePath, MAX_EXE_BYTES, portable));
  if (portable && expectedAsar.size < 64) throw new Error('The Windows Portable ASAR is not a measured release archive.');
  if (portable && expectedAsar.sha256 !== expectedAsarSha256) {
    throw new Error('The measured Windows Portable ASAR must match the measured NSIS ASAR.');
  }
  verifyWindowsClipboardPin(archivePath, measuredBackend);
  // Cargo may hardlink the private build output from deps into release.
  // Read stable bytes only; the decorated launcher is created with wx below.
  // All Portable package members still require a single link.
  const launcher = readRegular(build({
    RELAI_WINDOWS_BOOTSTRAP_ELECTRON_SHA256: electron.sha256,
    RELAI_WINDOWS_BOOTSTRAP_ELECTRON_BYTES: String(electron.size),
    RELAI_WINDOWS_BOOTSTRAP_BACKEND_SHA256: backend.sha256,
    RELAI_WINDOWS_BOOTSTRAP_BACKEND_BYTES: String(backend.size),
    RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION: version,
    ...(portable ? {
      RELAI_WINDOWS_BOOTSTRAP_PORTABLE_ASAR_SHA256: expectedAsar.sha256,
      RELAI_WINDOWS_BOOTSTRAP_PORTABLE_ASAR_BYTES: String(expectedAsar.size)
    } : {})
  }), MAX_EXE_BYTES);
  assertUnsignedX64(launcher);
  const decorated = addShortcutIcon(source, launcher, peLibrary);
  const expected = {
    schemaVersion: 1, role: portable ? 'windows-portable-bootstrap' : 'windows-nsis-bootstrap',
    version, electron, backend, ...(portable ? { asar: expectedAsar } : {}), launcher: record(decorated)
  };
  // Compilation may take time. Inputs must still match their compiled pins.
  if (!isDeepStrictEqual(record(readRegular(stable, MAX_EXE_BYTES, portable)), electron)) {
    throw new Error('Sealed Electron executable changed during bootstrap compilation.');
  }
  if (!isDeepStrictEqual(record(readRegular(backendPath, MAX_EXE_BYTES, portable)), backend)) {
    throw new Error('Sealed desktop backend changed during bootstrap compilation.');
  }
  if (portable && !isDeepStrictEqual(record(readRegular(archivePath, MAX_EXE_BYTES, true)), expectedAsar)) {
    throw new Error('Sealed Portable ASAR changed during bootstrap compilation.');
  }
  if (portable) assertNoPortableForeignFiles(directory);
  absent(child);
  fs.renameSync(stable, child);
  fs.writeFileSync(stable, decorated, { flag: 'wx' });
  fs.writeFileSync(seal, JSON.stringify(expected) + '\n', { flag: 'wx' });
  verifySplit(directory, expected, expectedAsar, portable);

  const evidence = {
    launcherSha256: expected.launcher.sha256,
    asarSha256: expectedAsar.sha256,
    verifyExtracted(installedPayload) {
      verifySplit(installedPayload, expected, expectedAsar, portable);
      verifyWindowsClipboardPin(path.join(installedPayload, ASAR), measuredBackend);
    }
  };
  if (portable) return Object.freeze(evidence);
  return Object.freeze({
    ...evidence,
    restoreUnpacked() {
      verifySplit(directory, expected, expectedAsar, false);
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

export function extractExactMembers({ zip, type, archive, directory, members, forbidden = [] }) {
  const args = ['-sccUTF-8', '--', archive, ...members];
  // Include known forbidden names in the listing so a sparse extraction
  // cannot hide an updater or NSIS identity left in the Portable archive.
  const listArgs = forbidden.length ? ['-ssc-', ...args, ...forbidden] : args;
  const result = spawnSync(zip, ['l', '-slt', ...listArgs], {
    encoding: 'utf8', maxBuffer: 1024 * 1024, windowsHide: true
  });
  const lines = result.stdout?.split(/\r?\n/) || [];
  const names = lines.filter(line => line.startsWith('Path = ')).slice(1)
    .map(line => line.slice(7).replaceAll('\\', '/'));
  if (result.status !== 0 || !lines.includes('Type = ' + type)
      || forbidden.some(member => names.some(name => name.toLowerCase() === member.toLowerCase()))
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
  return verifySplitArchive({ zip, file: installer, directory, bootstrap, portable: false });
}

export function verifyWindowsPortableBootstrapArchive({ zip, wrapper, directory, bootstrap }) {
  return verifySplitArchive({ zip, file: wrapper, directory, bootstrap, portable: true });
}

function verifySplitArchive({ zip, file, directory, bootstrap, portable }) {
  // Both pinned x64 Electron Builder wrappers use extractAppPackage.nsh.
  // Inspect the completed artifact without starting the wrapper/application.
  const member = '$PLUGINSDIR/app-64.7z';
  const outer = path.join(directory, portable ? 'portable-bootstrap-outer' : 'bootstrap-outer');
  const inner = path.join(directory, portable ? 'portable-bootstrap-extracted' : 'bootstrap-installed');
  extractExactMembers({ zip, type: 'Nsis', archive: file, directory: outer, members: [member] });
  extractExactMembers({
    zip, type: '7z', archive: path.join(outer, member), directory: inner,
    members: [STABLE, portable ? PORTABLE_ELECTRON : ELECTRON, BACKEND, portable ? PORTABLE_SEAL : SEAL, ASAR],
    forbidden: portable ? PORTABLE_FORBIDDEN : []
  });
  bootstrap.verifyExtracted(inner);
  return inner;
}

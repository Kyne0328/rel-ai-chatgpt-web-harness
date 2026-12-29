import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createPackage, createPackageWithOptions } from '@electron/asar';
import {
  loadWindowsPeLibrary, stageWindowsBootstrap, stageWindowsPortableBootstrap, verifyWindowsClipboardPin, withWindowsClipboardPin
} from '../scripts/windows-bootstrap-package.mjs';

const packager = fs.readFileSync(new URL('../scripts/electron-package.mjs', import.meta.url), 'utf8');
const installer = fs.readFileSync(new URL('../electron/build/installer.nsh', import.meta.url), 'utf8');
assert.match(packager, /else if \(value === '--windows-installed-bootstrap'\) windowsInstalledBootstrap = true/);
assert.match(packager, /REL_AI_WINDOWS_INSTALLED_BOOTSTRAP: '1'/);
assert.match(packager, /const bootstrap = stageWindowsBootstrap\(\{/);
assert.match(packager, /'--features', 'clipboard-launcher-turn'/);
assert.match(packager, /'--features', 'portable-clipboard-turn'/);
assert.match(packager, /'portable-bootstrap-target'/);
assert.match(packager, /const portableBootstrap = stageWindowsPortableBootstrap\(\{\s*directory: portablePrepackaged/);
assert.match(packager, /expectedAsarSha256: bootstrap\.asarSha256/);
assert.ok(packager.indexOf("'--windows-portable-input'") < packager.indexOf('const portableBootstrap = stageWindowsPortableBootstrap'));
assert.match(packager, /verifyWindowsPortableBootstrapArchive\(\{\s*zip, wrapper: path\.join\(stagingRoot, canonical\.portable\)/);
assert.match(packager, /runProof\(jobTest, portableArgs, portableEnv, verifiedPortable\)/);
assert.match(packager, /inert_archived_image_is_created_inside_exact_worker_job/);
assert.match(packager, /withWindowsClipboardPin\(electronRoot, mode === '--windows-release-stage' \? desktopBackend : null/);
assert.ok(packager.indexOf("'--windows-portable-input'") < packager.indexOf('const bootstrap = stageWindowsBootstrap'));
assert.match(packager, /if \(options\.windowsInstalledBootstrap && \(!options\.verifyWindowsArchives/);
assert.match(installer, /!if "\$%REL_AI_WINDOWS_INSTALLED_BOOTSTRAP%" == "1"\r?\n!include "getProcessInfo\.nsh"/);

const electronRoot = fileURLToPath(new URL('../electron/', import.meta.url));
const peLockfile = JSON.parse(fs.readFileSync(path.join(electronRoot, 'package-lock.json'), 'utf8'));
const peLibrary = await loadWindowsPeLibrary(electronRoot, peLockfile);
const mismatch = structuredClone(peLockfile);
mismatch.packages['node_modules/pe-library'].version = '0.0.0';
await assert.rejects(loadWindowsPeLibrary(electronRoot, mismatch), /Electron lockfile and Node ESM entry/);
const { NtExecutable, NtExecutableResource } = peLibrary;
const directory = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'relai-boot-package-')));
const stableName = 'Rel.AI MCP.exe', childName = 'Rel.AI MCP Electron.exe';
const sealName = 'resources/relai-windows-bootstrap.json';
const portableChild = 'Rel.AI MCP Portable Electron.exe';
const portableSeal = 'resources/relai-windows-portable-bootstrap.json';
const portableForbiddenNames = ['resources/app-update.yml', sealName, childName, 'latest.yml'];
const backendName = 'resources/bin/relai-native/desktop-backend/relai-mcp.exe';
function fixture(icon = true) {
  const pe = NtExecutable.createEmpty(false, false);
  pe.newHeader.optionalHeader.majorImageVersion = icon ? 1 : 2;
  if (icon) {
    const entries = NtExecutableResource.from(pe);
    // These test-only resource bytes are never loaded by an OS.
    entries.entries.push(
      { type: 3, id: 1, lang: 1033, codepage: 0, bin: new Uint8Array([1, 7, 1]).buffer },
      { type: 14, id: 1, lang: 1033, codepage: 0, bin: new Uint8Array([1, 4, 2]).buffer }
    );
    entries.outputResource(pe);
  }
  return Buffer.from(pe.generate());
}
try {
  const app = path.join(directory, 'app'), portable = path.join(directory, 'portable');
  const extracted = path.join(directory, 'extracted'), rust = path.join(directory, 'launcher.exe');
  const backendPath = path.join(app, backendName);
  fs.mkdirSync(path.dirname(backendPath), { recursive: true });
  const electron = fixture(), backend = fixture(false);
  fs.writeFileSync(path.join(app, stableName), electron);
  fs.writeFileSync(backendPath, backend);
  const measuredBackend = { assetPath: backendName.slice('resources/'.length), size: backend.length,
    sha256: createHash('sha256').update(backend).digest('hex') };
  const input = path.join(directory, 'input');
  const pin = path.join(input, 'build', 'installed-clipboard-backend-pin.json');
  const legacyClipboard = 'legacy-desktop-clipboard.js';
  const legacyDev = 'build/' + legacyClipboard;
  const legacySource = fs.readFileSync(path.join(electronRoot, legacyClipboard));
  const legacy = path.join(input, legacyClipboard);
  const legacyStage = path.join(input, legacyDev);
  const asar = path.join(app, 'resources', 'app.asar');
  fs.mkdirSync(path.dirname(pin), { recursive: true });
  let sealed;
  withWindowsClipboardPin(input, measuredBackend, () => {
    sealed = fs.readFileSync(pin);
    assert.equal(sealed.toString(), JSON.stringify({ size: backend.length, sha256: measuredBackend.sha256 }) + '\n');
    assert(!fs.existsSync(legacyStage), 'the measured release never stages the Electron effect');
    assert.throws(() => withWindowsClipboardPin(input, measuredBackend, () => assert.fail()), /EEXIST/);
    assert.deepEqual(fs.readFileSync(pin), sealed);
  });
  assert.ok(!fs.existsSync(pin));
  fs.writeFileSync(legacy, legacySource);
  const devInput = path.join(directory, 'dev-input');
  fs.mkdirSync(devInput);
  const devAsar = path.join(directory, 'dev.asar');
  assert.throws(() => withWindowsClipboardPin(input, null, () => {
    assert.equal(fs.readFileSync(pin, 'utf8'), 'null\n');
    assert.deepEqual(fs.readFileSync(legacyStage), legacySource);
    // Only the generated dev path is selected by the Windows file allowlist.
    fs.cpSync(path.join(input, 'build'), path.join(devInput, 'build'), { recursive: true });
    throw new Error('failed inert build');
  }), /failed inert build/);
  assert(!fs.existsSync(pin) && !fs.existsSync(legacyStage));
  await createPackage(devInput, devAsar);
  verifyWindowsClipboardPin(devAsar, null, input);
  const alteredDevAsar = path.join(directory, 'altered-dev.asar');
  fs.appendFileSync(path.join(devInput, legacyDev), '// modified');
  await createPackage(devInput, alteredDevAsar);
  assert.throws(() => verifyWindowsClipboardPin(alteredDevAsar, null, input), /exact Electron MCP Clipboard effect/);
  const old = path.join(directory, 'old-legacy');
  assert.throws(() => withWindowsClipboardPin(input, null, () => {
    fs.renameSync(legacyStage, old);
    fs.writeFileSync(legacyStage, 'unrelated replacement');
  }), /development owner was replaced/);
  assert(!fs.existsSync(pin));
  assert.equal(fs.readFileSync(legacyStage, 'utf8'), 'unrelated replacement');
  assert.throws(() => withWindowsClipboardPin(input, measuredBackend, () => assert.fail()), /unoccupied staging path/);
  fs.unlinkSync(legacyStage);
  fs.unlinkSync(legacy);
  for (const invalid of [{ ...measuredBackend, size: -1 }, { ...measuredBackend, sha256: '00' },
    { ...measuredBackend, assetPath: '../other.exe' }]) {
    assert.throws(() => withWindowsClipboardPin(input, invalid, () => assert.fail()), /Invalid measured/);
  }
  const saved = path.join(input, 'replaced-pin');
  assert.throws(() => withWindowsClipboardPin(input, measuredBackend, () => {
    fs.renameSync(pin, saved);
    fs.writeFileSync(pin, 'unrelated');
  }), /pin was replaced/);
  assert.equal(fs.readFileSync(pin, 'utf8'), 'unrelated');
  fs.unlinkSync(saved);
  fs.writeFileSync(pin, sealed);
  await createPackage(input, asar);
  verifyWindowsClipboardPin(asar, measuredBackend);
  assert.throws(() => verifyWindowsClipboardPin(asar, null), /integrity-protected/);
  for (const [index, name] of [legacyClipboard, legacyDev].entries()) {
    const unwanted = path.join(input, name);
    fs.writeFileSync(unwanted, legacySource, { flag: 'wx' });
    const rejectedAsar = path.join(directory, `legacy-leak-${index}.asar`);
    await createPackage(input, rejectedAsar);
    assert.throws(() => verifyWindowsClipboardPin(rejectedAsar, measuredBackend), /retired Electron MCP Clipboard effect/);
    fs.unlinkSync(unwanted);
  }
  assert.throws(() => verifyWindowsClipboardPin(asar, { ...measuredBackend, sha256: 'a'.repeat(64) }), /integrity-protected/);
  const loose = path.join(directory, 'loose.asar');
  await createPackageWithOptions(input, loose, { unpack: '**/*.json' });
  assert.throws(() => verifyWindowsClipboardPin(loose, measuredBackend), /integrity-protected/);
  fs.cpSync(app, portable, { recursive: true, errorOnExist: true, force: false });
  fs.writeFileSync(rust, fixture(false));
  let builds = 0;
  const options = {
    directory: app, version: '1.3.0', peLibrary, measuredBackend,
    build(pins) {
      builds++;
      assert.deepEqual(pins, {
        RELAI_WINDOWS_BOOTSTRAP_ELECTRON_SHA256: createHash('sha256').update(electron).digest('hex'),
        RELAI_WINDOWS_BOOTSTRAP_ELECTRON_BYTES: String(electron.length),
        RELAI_WINDOWS_BOOTSTRAP_BACKEND_SHA256: createHash('sha256').update(backend).digest('hex'),
        RELAI_WINDOWS_BOOTSTRAP_BACKEND_BYTES: String(backend.length),
        RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION: '1.3.0'
      });
      return rust;
    }
  };
  assert.throws(() => stageWindowsBootstrap({ ...options, measuredBackend: null }), /locked build/);
  assert.throws(() => stageWindowsBootstrap({ ...options,
    measuredBackend: { ...measuredBackend, sha256: 'a'.repeat(64) } }), /locked build/);
  assert.equal(builds, 0);
  const changedBackend = Buffer.from(backend);
  changedBackend[changedBackend.length - 1] ^= 1;
  assert.throws(() => stageWindowsBootstrap({
    ...options,
    build(pins) {
      const executable = options.build(pins);
      fs.writeFileSync(backendPath, changedBackend);
      return executable;
    }
  }), /backend changed during bootstrap compilation/);
  assert.deepEqual(fs.readFileSync(path.join(app, stableName)), electron);
  assert(!fs.existsSync(path.join(app, childName)));
  assert(!fs.existsSync(path.join(app, sealName)));
  fs.writeFileSync(backendPath, backend);
  const staged = stageWindowsBootstrap(options);
  assert.equal(builds, 2);
  assert.deepEqual(fs.readFileSync(path.join(app, childName)), electron);
  assert.notDeepEqual(fs.readFileSync(path.join(app, stableName)), electron);
  assert.deepEqual(fs.readFileSync(path.join(portable, stableName)), electron);
  assert(!fs.existsSync(path.join(portable, childName)));
  assert(!fs.existsSync(path.join(portable, sealName)));
  assert.throws(() => stageWindowsBootstrap(options), /unoccupied/);
  fs.cpSync(app, extracted, { recursive: true, errorOnExist: true, force: false });
  staged.verifyExtracted(extracted);
  const extractedAsar = path.join(extracted, 'resources', 'app.asar');
  const alteredAsar = fs.readFileSync(extractedAsar);
  alteredAsar[alteredAsar.length - 2] ^= 1;
  fs.writeFileSync(extractedAsar, alteredAsar);
  assert.throws(() => staged.verifyExtracted(extracted), /measured package inventory/);
  fs.copyFileSync(asar, extractedAsar);
  const altered = Buffer.from(electron);
  altered[altered.length - 1] ^= 1;
  fs.writeFileSync(path.join(extracted, childName), altered);
  assert.throws(() => staged.verifyExtracted(extracted), /measured package inventory/);
  fs.writeFileSync(path.join(extracted, childName), electron);
  fs.writeFileSync(path.join(extracted, backendName), changedBackend);
  assert.throws(() => staged.verifyExtracted(extracted), /measured package inventory/);
  fs.writeFileSync(path.join(extracted, backendName), backend);
  fs.writeFileSync(path.join(extracted, sealName), '{}');
  assert.throws(() => staged.verifyExtracted(extracted), /measured package inventory/);
  staged.restoreUnpacked();
  assert.deepEqual(fs.readFileSync(path.join(app, stableName)), electron);
  assert.deepEqual(fs.readFileSync(backendPath), backend);
  assert.deepEqual(fs.readFileSync(path.join(portable, backendName)), backend);
  assert(!fs.existsSync(path.join(app, childName)));
  assert(!fs.existsSync(path.join(app, sealName)));
  // An independently cloned Portable application selects a distinct inner
  // executable and keeps the original wrapper name and updater-free layout.
  const portableAsar = path.join(portable, 'resources', 'app.asar');
  const portableBackend = path.join(portable, backendName);
  const portableAsarBytes = fs.readFileSync(portableAsar);
  const portableRust = path.join(directory, 'portable-launcher.exe');
  const portablePe = NtExecutable.from(fixture(false));
  portablePe.newHeader.optionalHeader.majorImageVersion = 3;
  fs.writeFileSync(portableRust, Buffer.from(portablePe.generate()));
  const digest = bytes => createHash('sha256').update(bytes).digest('hex');
  const portableOptions = {
    ...options, directory: portable, expectedAsarSha256: staged.asarSha256,
    build(pins) {
      assert.deepEqual(pins, {
        RELAI_WINDOWS_BOOTSTRAP_ELECTRON_SHA256: digest(electron),
        RELAI_WINDOWS_BOOTSTRAP_ELECTRON_BYTES: String(electron.length),
        RELAI_WINDOWS_BOOTSTRAP_BACKEND_SHA256: digest(backend),
        RELAI_WINDOWS_BOOTSTRAP_BACKEND_BYTES: String(backend.length),
        RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION: '1.3.0',
        RELAI_WINDOWS_BOOTSTRAP_PORTABLE_ASAR_SHA256: digest(portableAsarBytes),
        RELAI_WINDOWS_BOOTSTRAP_PORTABLE_ASAR_BYTES: String(portableAsarBytes.length)
      });
      return portableRust;
    }
  };
  for (const forbidden of portableForbiddenNames) {
    const candidate = path.join(portable, forbidden);
    fs.writeFileSync(candidate, 'unexpected');
    assert.throws(() => stageWindowsPortableBootstrap(portableOptions), /unoccupied staging path/);
    fs.unlinkSync(candidate);
  }
  const link = path.join(directory, 'backend-hardlink');
  fs.linkSync(portableBackend, link);
  assert.throws(() => stageWindowsPortableBootstrap(portableOptions), /bounded regular file/);
  fs.unlinkSync(link);
  assert.throws(() => stageWindowsPortableBootstrap({
    ...portableOptions,
    build(pins) {
      const launcher = portableOptions.build(pins);
      // The change is outside the backend-pin member, so compare all ASAR bytes.
      const otherAsar = Buffer.from(portableAsarBytes);
      otherAsar[0] ^= 1;
      fs.writeFileSync(portableAsar, otherAsar);
      return launcher;
    }
  }), /Portable ASAR changed during/);
  assert.deepEqual(fs.readFileSync(path.join(portable, stableName)), electron);
  assert(!fs.existsSync(path.join(portable, portableChild)));
  assert(!fs.existsSync(path.join(portable, portableSeal)));
  fs.writeFileSync(portableAsar, portableAsarBytes);

  const otherAsar = path.join(directory, 'portable-mismatched.asar');
  fs.writeFileSync(path.join(input, 'portable-only.txt'), 'Different packaged source.');
  await createPackage(input, otherAsar);
  verifyWindowsClipboardPin(otherAsar, measuredBackend);
  fs.copyFileSync(otherAsar, portableAsar);
  assert.throws(() => stageWindowsPortableBootstrap({ ...portableOptions, build: () => assert.fail() }),
    /Portable ASAR must match the measured NSIS ASAR/);
  assert.deepEqual(fs.readFileSync(path.join(portable, stableName)), electron);
  assert(!fs.existsSync(path.join(portable, portableChild)));
  fs.writeFileSync(portableAsar, portableAsarBytes);

  // Cargo's release executable may be a hardlink to its private deps artifact.
  // That source is read, never linked or moved into the Portable application.
  const deps = path.join(directory, 'deps');
  fs.mkdirSync(deps);
  const cargoArtifact = path.join(deps, 'relai_windows_launcher-0123456789abcdef.exe');
  fs.linkSync(portableRust, cargoArtifact);
  const beforeDecoration = fs.readFileSync(cargoArtifact);
  const portableStage = stageWindowsPortableBootstrap(portableOptions);
  assert.deepEqual(fs.readFileSync(cargoArtifact), beforeDecoration);
  assert.equal(fs.statSync(portableRust).nlink, 2);
  assert.equal(fs.statSync(path.join(portable, stableName)).nlink, 1);
  assert.equal(portableStage.asarSha256, staged.asarSha256);
  assert.notEqual(portableStage.launcherSha256, staged.launcherSha256);
  assert.equal(portableStage.restoreUnpacked, undefined);
  assert.deepEqual(fs.readFileSync(path.join(portable, portableChild)), electron);
  assert.deepEqual(fs.readFileSync(path.join(app, stableName)), electron);
  assert.deepEqual(fs.readFileSync(path.join(portable, backendName)), backend);
  assert.deepEqual(fs.readFileSync(portableAsar), portableAsarBytes);
  const portableInventory = JSON.parse(fs.readFileSync(path.join(portable, portableSeal)));
  assert.equal(portableInventory.role, 'windows-portable-bootstrap');
  assert.deepEqual(portableInventory.asar, { size: portableAsarBytes.length, sha256: digest(portableAsarBytes) });
  const archivedPortable = path.join(directory, 'portable-extracted');
  fs.cpSync(portable, archivedPortable, { recursive: true, errorOnExist: true, force: false });
  portableStage.verifyExtracted(archivedPortable);
  fs.linkSync(path.join(archivedPortable, stableName), link);
  assert.throws(() => portableStage.verifyExtracted(archivedPortable), /bounded regular file/);
  fs.unlinkSync(link);
  portableStage.verifyExtracted(archivedPortable);
  assert.throws(() => staged.verifyExtracted(archivedPortable), /ENOENT/);
  for (const forbidden of portableForbiddenNames) {
    const candidate = path.join(archivedPortable, forbidden);
    fs.writeFileSync(candidate, 'unexpected');
    assert.throws(() => portableStage.verifyExtracted(archivedPortable), /unoccupied staging path/);
    fs.unlinkSync(candidate);
  }
  for (const file of [stableName, portableChild, backendName, 'resources/app.asar']) {
    const dest = path.join(archivedPortable, file);
    const changed = fs.readFileSync(dest);
    changed[changed.length - 1] ^= 1;
    fs.writeFileSync(dest, changed);
    assert.throws(() => portableStage.verifyExtracted(archivedPortable), /measured package inventory/);
    fs.copyFileSync(path.join(portable, file), dest);
  }
  portableStage.verifyExtracted(archivedPortable);
  const signed = Buffer.from(electron);
  signed.writeUInt32LE(signed.length - 8, signed.readUInt32LE(0x3c) + 24 + 144);
  signed.writeUInt32LE(8, signed.readUInt32LE(0x3c) + 24 + 148);
  fs.writeFileSync(path.join(app, stableName), signed);
  assert.throws(() => stageWindowsBootstrap(options), /unsigned Windows bootstrap in a signed package/);
  assert.equal(builds, 2);
  assert.deepEqual(fs.readFileSync(path.join(app, stableName)), signed);
  assert.throws(() => stageWindowsBootstrap({ ...options, version: 'v1.3.0' }), /package version/);
} finally {
  fs.rmSync(directory, { recursive: true, force: true });
}
console.log('Windows bootstrap staging: distinct measured NSIS and Portable archives, unchanged direct unpacked and signed-package refusal.');

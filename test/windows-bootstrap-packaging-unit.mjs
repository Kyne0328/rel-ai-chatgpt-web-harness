import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createPackage, createPackageWithOptions } from '@electron/asar';
import {
  loadWindowsPeLibrary, stageWindowsBootstrap, verifyWindowsClipboardPin, withWindowsClipboardPin
} from '../scripts/windows-bootstrap-package.mjs';

const packager = fs.readFileSync(new URL('../scripts/electron-package.mjs', import.meta.url), 'utf8');
const installer = fs.readFileSync(new URL('../electron/build/installer.nsh', import.meta.url), 'utf8');
assert.match(packager, /else if \(value === '--windows-installed-bootstrap'\) windowsInstalledBootstrap = true/);
assert.match(packager, /REL_AI_WINDOWS_INSTALLED_BOOTSTRAP: '1'/);
assert.match(packager, /const bootstrap = stageWindowsBootstrap\(\{/);
assert.match(packager, /'--features', 'clipboard-launcher-turn'/);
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
  const asar = path.join(app, 'resources', 'app.asar');
  fs.mkdirSync(path.dirname(pin), { recursive: true });
  let sealed;
  withWindowsClipboardPin(input, measuredBackend, () => {
    sealed = fs.readFileSync(pin);
    assert.equal(sealed.toString(), JSON.stringify({ size: backend.length, sha256: measuredBackend.sha256 }) + '\n');
    assert.throws(() => withWindowsClipboardPin(input, measuredBackend, () => assert.fail()), /EEXIST/);
    assert.deepEqual(fs.readFileSync(pin), sealed);
  });
  assert.ok(!fs.existsSync(pin));
  assert.throws(() => withWindowsClipboardPin(input, null, () => {
    assert.equal(fs.readFileSync(pin, 'utf8'), 'null\n');
    throw new Error('failed inert build');
  }), /failed inert build/);
  assert.ok(!fs.existsSync(pin));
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
console.log('Windows bootstrap staging: exact inputs, sealed inventory, unchanged portable/unpacked and signed-package refusal.');

import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { extractFile } from '@electron/asar';
import { WINDOWS_UPDATER_VERSION_ASAR_FILES, verifyPackagedWindowsUpdaterVersion } from '../../scripts/packaged-windows-updater-version.mjs';

export async function verifyInstalledUpdaterVersionAdmission({ root, resourcesRoot, profile, asarPath, platform }) {
  assert.ok(platform === 'linux' || platform === 'win32');
  assert.equal(platform, process.platform);
  const appImageEnv = platform === 'linux' ? { APPIMAGE:'/inert/Rel.AI-MCP.AppImage' } : {};
  const extract = entry => extractFile(asarPath, path.normalize(entry), false);
  const fixture = path.join(profile, 'packaged-updater-version');
  const [adapter, , wasm] = WINDOWS_UPDATER_VERSION_ASAR_FILES;
  fs.mkdirSync(fixture);
  fs.writeFileSync(path.join(fixture, 'package.json'), '{"type":"module"}', { flag:'wx' });
  fs.mkdirSync(path.join(fixture, 'src'));
  fs.copyFileSync(path.join(resourcesRoot, 'src/runtimeLifecycle.js'), path.join(fixture, 'src/runtimeLifecycle.js'));
  fs.cpSync(path.join(resourcesRoot, 'node_modules/semver'), path.join(fixture, 'node_modules/semver'), { recursive:true });
  verifyPackagedWindowsUpdaterVersion(asarPath, root);
  assert.throws(() => extract('legacy-update-version-admission.js'));
  assert.throws(() => extract('macos-manual-updater.js'));
  function extractController(mode) {
    // Execute the ordinary ASAR controller, not a verification-only entry.
    const shell = path.join(fixture, 'app-' + mode);
    fs.mkdirSync(shell);
    for (const entry of ['app-updater.js', 'app-updater-events.js', 'app-updater-state.js', 'app-updater-status.js',
      'resource-path.js', 'tool-sleep-blocker.js', 'update-install-marker.js', 'update-version.js']) {
      const bytes = extract(entry);
      assert.deepEqual(bytes, fs.readFileSync(path.join(root, 'electron', entry)));
      fs.writeFileSync(path.join(shell, entry), bytes, { flag:'wx' });
    }
    for (const entry of WINDOWS_UPDATER_VERSION_ASAR_FILES) {
      if (mode === 'missing' && entry === wasm) continue;
      let bytes = extract(entry);
      if (mode === 'tampered' && entry === wasm) {
        bytes = Buffer.concat([bytes, Buffer.from([0, 2, 1, 65])]);
        assert.equal(WebAssembly.validate(bytes), true, 'tampered fixture still has legal WASM framing');
      }
      const target = path.join(shell, entry);
      fs.mkdirSync(path.dirname(target), { recursive:true });
      fs.writeFileSync(target, bytes, { flag:'wx' });
    }
    return entry => import(pathToFileURL(path.join(shell, entry)).href);
  }
  const resourcesDescriptor = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
  const electronDescriptor = Object.getOwnPropertyDescriptor(process.versions, 'electron');
  const restore = (target, name, old) => {
    if (old) Object.defineProperty(target, name, old);
    else delete target[name];
  };
  let externalCalls = 0;
  const forbidden = () => { externalCalls++; throw new Error('An inert updater fixture cannot perform an effect.'); };
  Object.defineProperty(process, 'resourcesPath', { value:resourcesRoot, configurable:true });
  Object.defineProperty(process.versions, 'electron', { value:'packaged-fixture', configurable:true });
  try {
    const load = extractController('normal');
    const { createAppUpdater } = await load('app-updater.js');
    const { updateCheckTime } = await load('update-install-marker.js');
    const { isUpdateVersion, compareUpdateVersions } = await load('update-version.js');
    const installed = await load(adapter);
    const admission = installed.createWindowsUpdaterVersionAdmission();
    const canonical = [
      '', 'v2.0.0', 'V2.0.0', '2.0.0+build', '02.0.0', '2.0', '2.0.0-a_1', '2.0.0-ç',
      '2.0.0-.', '2.0.0-0', '2.0.0-01', '2.0.0-01a', '2.0.0--',
      '2.0.0-alpha', '2.0.0-alpha.0', '2.0.0-Alpha.0', '2.0.0-beta.2', '2.0.0-beta.10',
      '2.0.0-9007199254740993.z', '2.0.0-9007199254740992.a',
      '2.0.0', '2.0.1', '9007199254740991.0.0', '9007199254740992.0.0',
      '2.0.0-' + 'a'.repeat(250), '2.0.0-' + 'a'.repeat(251)
    ];
    for (const allowPrerelease of [false, true]) {
      for (const offered of canonical) {
        for (const current of canonical) {
          const validOffer = isUpdateVersion(offered, { allowPrerelease });
          const want = !validOffer ? 2 : !isUpdateVersion(current, { allowPrerelease:true }) ? 3
            : compareUpdateVersions(offered, current, { allowPrerelease:true }) > 0 ? 1 : 4;
          assert.equal(admission.offer(offered, current, allowPrerelease), want);
          assert.equal(admission.downloaded(offered, current, allowPrerelease),
            validOffer && offered === current ? 1 : 5);
        }
      }
    }

    // Differential oracle only: this development/macOS owner is absent from
    // the selected ASAR and never injected into the controller under test.
    const { legacyUpdateVersionAdmission:reference } = await import('../../electron/legacy-update-version-admission.js');
    for (const mode of ['direct', 'defer', 'resume']) {
      for (let mask = 0; mask < 256; mask++) {
        const data = {
          started:Boolean(mask & 1), retrying:Boolean(mask & 2), attempt:Boolean(mask & 4),
          deferred:Boolean(mask & 8), state:mask & 16 ? 'downloaded' : 'available', verified:Boolean(mask & 32)
        };
        const sample = { blocked:Boolean(mask & 64), deferIfBusy:Boolean(mask & 128) };
        let expectedReads = 0, reads = 0;
        const expected = reference.install(mode, data, () => { expectedReads++; return sample; });
        const actual = admission.install(mode, data, () => { reads++; return sample; });
        assert.deepEqual([actual, reads], [expected, expectedReads], `install ${mode} mask ${mask}`);
      }
    }

    let channel = 'stable';
    let activity = () => ({});
    let prepare = forbidden;
    async function controller(name, env = appImageEnv, create = createAppUpdater) {
      const userData = path.join(fixture, 'profile-' + name);
      fs.mkdirSync(userData);
      const app = { isPackaged:true, getVersion:() => '1.0.0', getPath:() => userData };
      const fake = Object.assign(new EventEmitter(), {
        checkForUpdates:forbidden, downloadUpdate:forbidden, quitAndInstall:forbidden
      });
      const logs = [];
      const updater = await create({ app, platform, env, autoUpdater:fake,
        getUpdateChannel:() => channel, fetchImpl:forbidden, now:() => 1_800_000_000_000,
        getTaskActivity:() => activity(), onBeforeInstall:() => prepare(),
        currentCompatibility:{}, onLog:message => logs.push(message), setTimer:() => ({}), clearTimer:() => {} });
      return { app, updater, fake, logs };
    }
    const { app, updater, fake, logs } = await controller('normal');
    try {
      await updateCheckTime(app);
      updater.start();
      fake.emit('update-available', { version:'2.0.0-beta.2' });
      assert.equal(updater.getStatus().state, 'error');
      assert.match(logs.at(-1), /invalid version for the selected release channel/);
      channel = 'beta';
      fake.emit('update-available', { version:' 2.0.0-beta.2 ' });
      assert.equal(updater.getStatus().state, 'available');
      assert.equal(updater.getStatus().availableVersion, '2.0.0-beta.2');
      fake.emit('update-downloaded', { version:'2.0.0-beta.3' });
      assert.equal(updater.getStatus().integrityVerified, false);
      assert.match(logs.at(-1), /does not match expected version/);
      channel = 'stable';
      fake.emit('update-downloaded', { version:'2.0.0-beta.2' });
      assert.equal(updater.getStatus().integrityVerified, false);
      channel = 'beta';
      fake.emit('update-downloaded', { version:'2.0.0-beta.2' });
      assert.deepEqual([updater.getStatus().state, updater.getStatus().integrityVerified, updater.getStatus().canInstall],
        ['downloaded', true, true]);
      fake.emit('update-cancelled');
      assert.equal(updater.getStatus().integrityVerified, false);
      updater.stop();
      assert.equal(fake.emit('update-downloaded', { version:'2.0.0-beta.2' }), false);
      assert.equal(updater.getStatus().canInstall, false);
    } finally {
      updater.stop();
      // Drain timestamp writes against the disposable profile before moving
      // on to missing-package probes. No update/install method is called.
      await Promise.resolve();
      await updateCheckTime(app);
    }

    // Real packaged controller, inert host boundary. No download, OS launch
    // or profile mutation other than the disposable timestamp store.
    const gate = await controller('install-gate');
    const held = Promise.withResolvers();
    let attempts = 0;
    prepare = async () => {
      attempts++;
      await held.promise;
      throw new Error('Stop the fixture before shutdown and installer launch.');
    };
    try {
      assert.equal((await gate.updater.installUpdate()).skipped, true);
      gate.updater.start();
      assert.equal((await gate.updater.installUpdate()).errorCode, 'update_busy');
      gate.fake.emit('update-available', { version:'2.0.0' });
      gate.fake.emit('update-downloaded', { version:'2.0.0' });
      const busy = () => ({ state:'waiting', tasks:[{ status:'waiting' }] });
      activity = busy;
      assert.equal((await gate.updater.installUpdate()).errorCode, 'update_install_blocked');
      assert.equal((await gate.updater.installUpdate({ deferIfBusy:true })).deferred, true);
      assert.equal((await gate.updater.resumeDeferredInstall()).deferred, true);
      gate.fake.emit('update-cancelled');
      assert.equal((await gate.updater.resumeDeferredInstall()).skipped, true);
      assert.equal((await gate.updater.deferInstallUntilIdle()).ok, false);
      gate.fake.emit('update-downloaded', { version:'2.0.0' });
      assert.equal((await gate.updater.deferInstallUntilIdle()).deferred, true);
      let reads = 0;
      activity = () => ++reads === 1 ? {} : busy();
      assert.equal((await gate.updater.resumeDeferredInstall()).errorCode, 'update_install_blocked',
        'Work that starts before direct admission must prevent installation');
      assert.equal(gate.updater.getStatus().installDeferred, false);
      assert.equal(attempts, 0);
      activity = () => ({});
      const pending = gate.updater.deferInstallUntilIdle();
      assert.equal(attempts, 1, 'claim and preparation must begin synchronously');
      assert.equal((await gate.updater.installUpdate()).errorCode, 'update_busy');
      gate.fake.emit('update-cancelled');
      assert.equal(gate.updater.getStatus().state, 'installing');
      held.resolve();
      assert.equal((await pending).retryable, true);
      assert.equal(gate.updater.getStatus().canInstall, true);
      assert.equal(attempts, 1);
    } finally {
      held.resolve();
      gate.updater.stop();
      await Promise.resolve();
      await updateCheckTime(gate.app);
    }

    if (platform === 'win32') {
      const portable = await controller('portable', { PORTABLE_EXECUTABLE_FILE:'inert.exe' });
      assert.match(portable.updater.start().supportReason, /Portable builds must be updated manually/);
      portable.updater.stop();
      await updateCheckTime(portable.app);
    } else {
      // The optional stock Electron DEB uses the very same ASAR. No AppImage
      // env signal is needed for that already-eligible package.
      const ordinary = await controller('linux-without-appimage', {});
      const marker = path.join(resourcesRoot, 'package-type');
      const deb = fs.existsSync(marker);
      if (deb) assert.equal(fs.readFileSync(marker, 'utf8'), 'deb');
      try {
        assert.equal(ordinary.updater.start().supported, deb);
        if (deb) {
          assert.equal(ordinary.fake.emit('update-available', { version:'2.0.0' }), true);
          assert.equal(ordinary.updater.getStatus().state, 'available');
        } else {
          assert.match(ordinary.updater.getStatus().supportReason, /installed Linux AppImage and DEB builds/);
          assert.equal(ordinary.fake.emit('update-available', { version:'2.0.0' }), false);
        }
      } finally {
        ordinary.updater.stop();
        await Promise.resolve();
        await updateCheckTime(ordinary.app);
      }
    }
    // Do not rename or edit the real archive. These extracted copies keep
    // the byte-identical sealed ASAR adapter and change only its WASM asset.
    for (const mode of ['missing','tampered']) {
      const loadControl = extractController(mode);
      const { createAppUpdater: createUnverified } = await loadControl('app-updater.js');
      const { updateCheckTime: settle } = await loadControl('update-install-marker.js');
      const unavailable = await controller(mode, appImageEnv, createUnverified);
      assert.equal(unavailable.updater.start().state, 'unsupported');
      assert.match(unavailable.updater.getStatus().supportReason, /version verifier is unavailable/);
      assert.equal(unavailable.fake.emit('update-available', { version:'2.0.0' }), false);
      assert.equal((await unavailable.updater.checkForUpdates()).ok, false);
      assert.equal((await unavailable.updater.installUpdate()).errorCode, 'update_not_supported');
      assert.equal((await unavailable.updater.deferInstallUntilIdle()).errorCode, 'update_not_supported');
      assert.equal((await unavailable.updater.resumeDeferredInstall()).skipped, true);
      assert.equal(attempts, 1);
      unavailable.updater.stop();
      await settle(unavailable.app);
    }
    assert.equal(externalCalls, 0);
    const receipt = platform === 'win32' ? 'RELAI_WINDOWS_UPDATE_VERSION_ADMISSION' : 'RELAI_LINUX_UPDATE_VERSION_ADMISSION';
    console.log(`${receipt.replace('VERSION', 'INSTALL')}=rust direct-defer-resume work-recheck single-flight prelaunch-refusal no-fallback`);
    console.log(`${receipt}=rust ordinary-asar semver-channel offers download-match cancelled missing-and-tampered-no-fallback`);
  } finally {
    restore(process, 'resourcesPath', resourcesDescriptor);
    restore(process.versions, 'electron', electronDescriptor);
  }
}

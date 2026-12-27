import assert from 'node:assert/strict';
import fs from 'node:fs';
import { EventEmitter } from 'node:events';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

import { recordControllerInitialView, removeControllerRuntimeMarker, writeControllerRuntimeMarker } from '../electron/controller-runtime.js';
import { installLocalProtocol, localRendererUrl } from '../electron/local-protocol.js';
import { localWindowWebPreferences, secureLocalWindow } from '../electron/window-security.js';

const hostSource = fs.readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
assert.match(hostSource, /const initialViewDiagnostics = portable \? installedClipboard\?\.portableInitialViewWitness : Boolean\(activationExecPath\)/);
assert.match(hostSource, /writeControllerRuntimeMarker\(app, \{ initialViewDiagnostics \}\)[\s\S]*const reportInitialView = initialViewDiagnostics \?[\s\S]*routeInitialWindow\(lifecycleStatus, reportInitialView\)/);
assert.match(hostSource, /shouldQuitOnClose: \(\) => portable && desktopLifecycle\.getStatus\(\)\.keepRunningOnClose === false,\s*requestQuit: \(\) => app\.quit\(\)/);
const managerSource = fs.readFileSync(new URL('../electron/setup-window.js', import.meta.url), 'utf8');
const { createSetupWindowManager } = vm.runInNewContext(
  managerSource.replace(/^import .*;\n/gm, '').replace(/^export /gm, '') + '\n({ createSetupWindowManager })',
  {
    fitWindowToContent() {}, WINDOW_SIZE_LIMITS: { wizard: { minWidth: 480, minHeight: 420 } },
    STARTUP_BACKGROUND_COLOR: '#000000',
    installLocalProtocol, localRendererUrl, localWindowWebPreferences, secureLocalWindow
  }
);

class FakeWindow extends EventEmitter {
  constructor() {
    super();
    this.visible = true;
    this.destroyed = false;
    this.domExpected = true;
    this.domChecks = 0;
    this.webContents = new EventEmitter();
    this.webContents.session = { protocol: { handle: (_scheme, handle) => { this.protocol = handle; } } };
    this.webContents.getURL = () => this.webContents.url;
    this.webContents.isDestroyed = () => this.destroyed;
    this.webContents.isLoadingMainFrame = () => false;
    this.webContents.executeJavaScriptInIsolatedWorld = (world, scripts, gesture) => {
      assert.notEqual(world, 0);
      assert.notEqual(world, 999);
      assert.equal(scripts.length, 1);
      assert.equal(gesture, false);
      this.domChecks++;
      const document = {
        URL: this.webContents.url,
        readyState: 'complete',
        querySelector: selector => this.domExpected && ({
          'h1#wizardTitle': { textContent: 'Connect this computer to OpenAI' },
          'button#connectBtn': { textContent: 'Connect this computer', disabled: false }
        })[selector]
      };
      const result = vm.runInNewContext(scripts[0].code, { document });
      return this.domGate ? this.domGate.then(() => result) : result;
    };
  }
  loadURL(url) { this.webContents.url = url; return Promise.resolve(); }
  navigate(status, url = this.webContents.getURL()) {
    this.webContents.url = url;
    this.webContents.emit('did-start-navigation', { isMainFrame: true, isSameDocument: false, url });
    this.webContents.emit('did-navigate', {}, url, status);
    this.webContents.emit('did-finish-load');
    this.webContents.emit('did-stop-loading');
  }
  isDestroyed() { return this.destroyed; }
  isVisible() { return this.visible; }
  isMinimized() { return false; }
  getNativeWindowHandle() { return Buffer.from([1, 1, 0, 0, 0, 0, 0, 0]); }
  destroy() { this.destroyed = true; this.emit('closed'); }
}

const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-controller-runtime-'));
const previousStateDir = process.env.REL_AI_MCP_STATE_DIR;
process.env.REL_AI_MCP_STATE_DIR = stateDir;

const markerPath = path.join(stateDir, 'controller-runtime.json');
const temporaryPath = `${markerPath}.${process.pid}.tmp`;
const app = {
  isPackaged: false,
  getVersion: () => '0.28.0',
  getAppPath: () => path.resolve('.')
};

try {
  const first = await writeControllerRuntimeMarker(app);
  assert.equal(first.pid, process.pid);
  assert.equal(first.schemaVersion, 1);
  assert.equal(JSON.parse(fs.readFileSync(markerPath, 'utf8')).pid, process.pid);
  assert.equal(fs.existsSync(temporaryPath), false, 'successful marker writes must not leave temporary files behind');

  const removeFile = fs.promises.rm;
  const renameFile = fs.promises.rename;
  let releaseCleanup;
  let enterCleanup;
  const cleanupBlocked = new Promise(resolve => { releaseCleanup = resolve; });
  const cleanupEntered = new Promise(resolve => { enterCleanup = resolve; });
  let startupMarker;
  try {
    fs.promises.rm = async (...args) => {
      if (args[0] === temporaryPath) {
        enterCleanup('cleanup');
        await cleanupBlocked;
      }
      return removeFile(...args);
    };
    startupMarker = writeControllerRuntimeMarker({ ...app, isPackaged: true }, { initialViewDiagnostics: true });
    assert.equal(await Promise.race([startupMarker.then(() => 'ready'), cleanupEntered]), 'ready',
      'the committed startup marker must not wait for redundant temporary cleanup');
    assert.equal(fs.existsSync(temporaryPath), false);
  } finally {
    releaseCleanup();
    fs.promises.rm = removeFile;
    await startupMarker;
  }

  const published = fs.readFileSync(markerPath, 'utf8');
  try {
    fs.promises.rename = async () => { throw new Error('Inert marker rename failure'); };
    await assert.rejects(writeControllerRuntimeMarker(app), /Inert marker rename failure/);
    assert.equal(fs.existsSync(temporaryPath), false, 'failed publication must still clean its temporary file');
    assert.equal(fs.readFileSync(markerPath, 'utf8'), published, 'failed publication must leave the prior marker intact');
  } finally {
    fs.promises.rename = renameFile;
  }

  await writeControllerRuntimeMarker(app);
  assert.equal(JSON.parse(fs.readFileSync(markerPath, 'utf8')).pid, process.pid,
    'rewriting the active marker must replace it without a delete-before-rename gap');
  assert.equal(fs.existsSync(temporaryPath), false);

  fs.writeFileSync(markerPath, `${JSON.stringify({ schemaVersion: 1, pid: process.pid + 1 })}\n`);
  assert.equal(await removeControllerRuntimeMarker(), false,
    'one controller must never remove a marker owned by another process');
  assert.equal(fs.existsSync(markerPath), true);

  await writeControllerRuntimeMarker(app);
  assert.equal(await removeControllerRuntimeMarker(), true);
  assert.equal(fs.existsSync(markerPath), false);

  const installedApp = { ...app, isPackaged: true };
  const ordinary = await writeControllerRuntimeMarker(installedApp);
  assert.equal(await recordControllerInitialView(ordinary, 'configured'), false, 'non-split launch does not record view telemetry');
  let installed = await writeControllerRuntimeMarker(installedApp, { initialViewDiagnostics: true });
  assert.equal(await recordControllerInitialView(first, 'normal-ready', '257'), false);
  await assert.rejects(recordControllerInitialView(installed, 'normal-ready', '0'), /Invalid initial desktop view/);
  await assert.rejects(recordControllerInitialView(installed, 'normal-ready', '1\n'), /Invalid initial desktop view/);
  await assert.rejects(recordControllerInitialView(installed, 'configured', '257'), /Invalid initial desktop view/);
  for (const phase of ['configured', 'update', 'normal-loading']) {
    assert.equal(await recordControllerInitialView(installed, phase), true);
    const { initialView, ...identity } = JSON.parse(fs.readFileSync(markerPath, 'utf8'));
    assert.deepEqual(identity, installed, 'diagnostics must retain the original startup identity');
    assert.deepEqual(initialView, { phase });
  }


  if (process.platform === 'win32') {
    // Node and the installed verifier both open this read handle with
    // read/write/delete sharing. Keep it open until the first real rename.
    const held = await fs.promises.open(markerPath, 'r');
    const rename = fs.renameSync;
    let release;
    try {
      fs.renameSync = (from, to) => {
        try {
          return rename(from, to);
        } catch (error) {
          if (to === markerPath && from.endsWith('.view.tmp') && !release) {
            assert.ok(['EPERM', 'EBUSY'].includes(error.code), 'the first rename must fail on target sharing');
            release = held.close();
          }
          throw error;
        }
      };
      assert.equal(await recordControllerInitialView(installed, 'normal-ready', '257'), true);
      assert.ok(release, 'a live shared-delete destination handle must exercise the real rename collision');
      assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')).initialView, { phase: 'normal-ready', hwnd: '257' });
    } finally {
      fs.renameSync = rename;
      await (release ?? held.close());
    }
    assert.equal(await recordControllerInitialView(installed, 'normal-loading'), true);

    // Exercise exhaustion and retirement with controlled rename errors; only
    // the real Windows held-handle test above supplies the contention claim.
    let attempts = 0;
    try {
      fs.renameSync = () => {
        attempts++;
        throw Object.assign(new Error('Inert denied replacement'), { code: 'EPERM' });
      };
      await assert.rejects(recordControllerInitialView(installed, 'normal-ready', '257'), { code: 'EPERM' });
      assert.equal(attempts, 5, 'the initial attempt plus four bounded retries');
      assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')).initialView, { phase: 'normal-loading' });

      const ownerBeforeRetry = JSON.parse(fs.readFileSync(markerPath, 'utf8'));
      const foreign = { ...ownerBeforeRetry, pid: process.pid + 1 };
      fs.renameSync = () => {
        attempts++;
        fs.writeFileSync(markerPath, JSON.stringify(foreign));
        throw Object.assign(new Error('Inert sharing conflict before disk identity change'), { code: 'EBUSY' });
      };
      const beforeDiskChange = attempts;
      assert.equal(await recordControllerInitialView(installed, 'normal-ready', '257'), false);
      assert.equal(attempts, beforeDiskChange + 1, 'the first retry must reject a different disk marker');
      assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')), foreign);
      fs.writeFileSync(markerPath, JSON.stringify(ownerBeforeRetry));

      let changedOwner;
      fs.renameSync = () => {
        attempts++;
        changedOwner = writeControllerRuntimeMarker(installedApp);
        throw Object.assign(new Error('Inert sharing conflict before owner change'), { code: 'EBUSY' });
      };
      const before = attempts;
      assert.equal(await recordControllerInitialView(installed, 'normal-ready', '257'), false);
      const successor = await changedOwner;
      assert.equal(attempts, before + 1, 'a retired publication must not attempt a second rename');
      assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')), successor);
    } finally {
      fs.renameSync = rename;
    }
    // Continue the existing renderer and shutdown controls on a fresh owner.
    installed = await writeControllerRuntimeMarker(installedApp, { initialViewDiagnostics: true });
    assert.equal(await recordControllerInitialView(installed, 'normal-loading'), true);
  }

  const pending = [];
  const reportInitialView = (phase, hwnd) => pending.push(recordControllerInitialView(installed, phase, hwnd));
  const manager = rendererRoot => createSetupWindowManager({
    BrowserWindow: FakeWindow, rendererRoot, runtimeLogs: { append: () => {} },
    isQuitting: () => false
  });
  let quitRequested = 0;
  let closing = false;
  let quitOnClose = true;
  const nonresident = createSetupWindowManager({
    BrowserWindow: FakeWindow, rendererRoot: stateDir, runtimeLogs: { append: () => {} },
    isQuitting: () => closing, shouldQuitOnClose: () => quitOnClose, requestQuit: () => { quitRequested++; },
    startupSplash: { show() {}, update() {} }
  });
  const closeUserWindow = window => {
    let prevented = false;
    window.emit('close', { preventDefault() { prevented = true; } });
    if (!prevented) window.destroy();
    return prevented;
  };
  assert.equal(closeUserWindow(nonresident.create()), true, 'normal nonresident Setup goes through app shutdown');
  assert.equal(quitRequested, 1);
  assert.equal(nonresident.getWindow().isDestroyed(), false, 'shutdown owns the window and the process');
  nonresident.close();
  assert.equal(nonresident.getWindow(), null);
  assert.equal(quitRequested, 1, 'programmatic wizard destruction cannot request quit');
  for (const options of [{ recovery: true }, { update: true }]) {
    assert.equal(closeUserWindow(nonresident.create(options)), false);
    assert.equal(quitRequested, 1);
  }
  quitOnClose = false;
  assert.equal(closeUserWindow(nonresident.create()), false, 'resident Setup still closes without quitting');
  quitOnClose = true;
  closing = true;
  assert.equal(closeUserWindow(nonresident.create()), false, 'an active shutdown is not restarted');
  assert.equal(quitRequested, 1);
  assert.equal(closeUserWindow(manager(stateDir).create()), false, 'default Setup mode remains unchanged');
  const missingWizard = manager(stateDir).create();
  const missingStatus = (await missingWizard.protocol({ url: missingWizard.webContents.getURL() })).status;
  assert.equal(missingStatus, 404);
  missingWizard.destroy();
  const setup = manager(fileURLToPath(new URL('../electron/renderer/', import.meta.url)));
  const window = setup.create({ reportInitialView });
  const normal = window.webContents.getURL();
  const ready = { phase: 'normal-ready', hwnd: '257' };
  assert.equal(normal, 'relai-app://renderer/wizard.html');
  const success = (await window.protocol({ url: normal })).status;
  assert.equal(success, 200);
  const view = () => JSON.parse(fs.readFileSync(markerPath, 'utf8')).initialView;
  const wait = async initialView => {
    await Promise.resolve(); // The fixed DOM observation resolves in a microtask.
    const writes = await Promise.all(pending.splice(0));
    if (writes.length) assert.equal(writes.at(-1), true);
    assert.deepEqual(view(), initialView);
  };
  window.emit('show');
  await wait({ phase: 'normal-loading' }); // Native visibility alone is not enough.
  window.navigate(missingStatus, normal);
  await wait({ phase: 'normal-response-invalid' }); // Real protocol's same-URL 404 never probes the DOM.
  assert.equal(window.domChecks, 0);
  window.navigate(success, normal + '?recovery=1');
  await wait({ phase: 'normal-response-invalid' });
  assert.equal(window.domChecks, 0);
  window.domExpected = false;
  window.navigate(success, normal);
  await wait({ phase: 'normal-dom-unverified' });
  assert.equal(window.domChecks, 1);
  window.domExpected = true;
  window.visible = false;
  window.navigate(success, normal);
  await wait({ phase: 'normal-loading' }); // A loaded but hidden window is not enough.
  window.visible = true;
  window.emit('show');
  await wait(ready);

  let releaseOldDom;
  window.domGate = new Promise(resolve => { releaseOldDom = resolve; });
  window.navigate(success, normal); // DOM check traps true from the old document.
  window.navigate(missingStatus, normal); // The same HWND and same URL now have an invalid response.
  releaseOldDom();
  window.domGate = null;
  await wait({ phase: 'normal-response-invalid' });
  assert.equal(window.domChecks, 3, 'late success from the old generation must not be reused');

  window.navigate(success, normal);
  await wait(ready);
  window.webContents.emit('did-fail-load', {}, -1, '', '', false);
  await wait(ready); // Ignore subframe failure.
  const replace = fs.renameSync;
  try {
    fs.renameSync = (from, to) => {
      if (to === markerPath && from.endsWith('.view.tmp')) throw new Error('Forced view marker rename failure');
      return replace(from, to);
    };
    window.navigate(missingStatus, normal);
    const failedWrites = await Promise.allSettled(pending.splice(0));
    assert.match(failedWrites.at(-1)?.reason?.message || '', /Forced view marker rename failure/);
    assert.deepEqual(view(), ready, 'a failed invalidation can leave a stale durable ready snapshot');
    assert.equal(window.isVisible(), true, 'the same visible HWND cannot by itself disprove the stale snapshot');
    assert.equal(window.domChecks, 4, 'the current invalid response did not create a new witness');
  } finally {
    fs.renameSync = replace;
  }
  window.navigate(success, normal);
  await wait(ready);
  window.webContents.emit('did-navigate-in-page', {}, normal + '#alternate', true);
  await wait({ phase: 'normal-response-invalid' });
  window.navigate(success, normal);
  await wait(ready);
  window.emit('hide');
  await wait({ phase: 'normal-window-unavailable' });
  window.webContents.emit('did-fail-load', {}, -1, '', '', true);
  await wait({ phase: 'normal-load-failed' });
  window.destroy();
  await wait({ phase: 'normal-window-unavailable' });

  const other = setup.create({ update: true, reportInitialView });
  assert.equal(other.webContents.getURL().startsWith(normal + '?update=1'), true);
  other.navigate(success);
  assert.equal(other.domChecks, 0);
  await wait({ phase: 'normal-window-unavailable' });
  other.destroy();

  fs.writeFileSync(markerPath, JSON.stringify({ ...installed, pid: process.pid + 1 }));
  assert.equal(await recordControllerInitialView(installed, 'normal-ready', '257'), false);
  assert.equal(JSON.parse(fs.readFileSync(markerPath, 'utf8')).pid, process.pid + 1);

  // Portable reuses the exact controller marker and normal-Setup observation;
  // only a live witness from the already-admitted launcher can add a view.
  const unclaimed = await writeControllerRuntimeMarker(installedApp, { initialViewDiagnostics: async () => null });
  assert.equal(await recordControllerInitialView(unclaimed, 'normal-ready', '257'), false);
  assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')), unclaimed);

  const admission = Promise.withResolvers();
  let portableLive = true;
  const portable = await writeControllerRuntimeMarker(installedApp, { initialViewDiagnostics: () => admission.promise });
  // The host reports loading once before the real setup manager starts.
  const observations = [recordControllerInitialView(portable, 'normal-loading')];
  const portableSetup = manager(fileURLToPath(new URL('../electron/renderer/', import.meta.url)));
  const portableWindow = portableSetup.create({ reportInitialView: (phase, hwnd) => {
    observations.push(recordControllerInitialView(portable, phase, hwnd));
  } });
  // The normal document loads while authorization telemetry is still pending.
  assert.equal(portableWindow.webContents.getURL(), normal);
  portableWindow.navigate((await portableWindow.protocol({ url: normal })).status, normal);
  await Promise.resolve();
  assert.equal(portableWindow.domChecks, 1);
  assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')), portable);
  admission.resolve(() => portableLive);
  assert.deepEqual(await Promise.all(observations.splice(0)), [false, true],
    'a delayed claim cannot publish loading after the later ready observation');
  assert.deepEqual(view(), ready);
  const { initialView: portableView, ...portableIdentity } = JSON.parse(fs.readFileSync(markerPath, 'utf8'));
  assert.deepEqual(portableIdentity, portable);
  assert.deepEqual(portableView, ready);

  const openPortable = fs.promises.open;
  try {
    fs.promises.open = async (...args) => {
      const file = await openPortable(...args);
      if (args[1] === 'wx' && args[0].endsWith('.view.tmp')) portableLive = false;
      return file;
    };
    assert.equal(await recordControllerInitialView(portable, 'normal-window-unavailable'), false,
      'a live actor must still be current when the prepared publication reaches disk');
    assert.deepEqual(view(), ready);
  } finally { fs.promises.open = openPortable; }
  assert.equal(await recordControllerInitialView(portable, 'normal-ready', '257'), false);
  portableWindow.destroy();
  assert.deepEqual(await Promise.all(observations), [false]);

  const retiredAdmission = Promise.withResolvers();
  const retiredPortable = await writeControllerRuntimeMarker(installedApp, { initialViewDiagnostics: () => retiredAdmission.promise });
  const late = recordControllerInitialView(retiredPortable, 'normal-ready', '257');
  const ordinarySuccessor = await writeControllerRuntimeMarker(installedApp);
  retiredAdmission.resolve(() => true);
  assert.equal(await late, false, 'a late valid actor cannot make an older controller generation current');
  assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')), ordinarySuccessor);

  const newer = await writeControllerRuntimeMarker(installedApp, { initialViewDiagnostics: true });
  assert.equal(await recordControllerInitialView(installed, 'normal-ready', '257'), false);
  const open = fs.promises.open;
  let releaseWrite;
  let enteredWrite;
  const entered = new Promise(resolve => { enteredWrite = resolve; });
  const blocked = new Promise(resolve => { releaseWrite = resolve; });
  try {
    fs.promises.open = async (...args) => {
      const file = await open(...args);
      if (args[1] === 'wx' && args[0].endsWith('.view.tmp')) {
        const write = file.writeFile.bind(file);
        file.writeFile = async (...writeArgs) => {
          enteredWrite();
          await blocked;
          return write(...writeArgs);
        };
      }
      return file;
    };
    const pendingWrite = recordControllerInitialView(newer, 'normal-ready', '257');
    await entered;
    assert.equal(await removeControllerRuntimeMarker(), true, 'normal removal does not wait for view telemetry');
    assert.equal(fs.existsSync(markerPath), false);
    releaseWrite();
    assert.equal(await pendingWrite, false);
    assert.equal(fs.existsSync(markerPath), false, 'late telemetry cannot resurrect the retired marker');
    assert.equal(await recordControllerInitialView(newer, 'normal-ready', '257'), false);
  } finally {
    fs.promises.open = open;
    releaseWrite();
  }
} finally {
  if (previousStateDir === undefined) delete process.env.REL_AI_MCP_STATE_DIR;
  else process.env.REL_AI_MCP_STATE_DIR = previousStateDir;
  fs.rmSync(stateDir, { recursive: true, force: true });
}

console.log('Controller runtime marker replacement and ownership tests passed.');

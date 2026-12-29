import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';

import { createDesktopOsOperations } from '../electron/desktop-os-operations.js';
import { createLegacyDesktopClipboard } from '../electron/legacy-desktop-clipboard.js';
import { assertDesktopClipboardSize } from '../src/contracts/desktopValidation.js';
import { configureDesktopNativeBridge, runDesktopAction } from '../src/desktopManager.ts';

const createLegacyOperations = ({ clipboard, ...options }) => createDesktopOsOperations({
  ...options, legacyClipboard: createLegacyDesktopClipboard(clipboard, assertDesktopClipboardSize, options.platform)
});

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-desktop-os-'));
const file = path.join(root, 'proposal.docx');
fs.writeFileSync(file, 'proposal');

const shellCalls = [];
let openPathFailure = '';
const shell = {
  async openPath(target) {
    shellCalls.push(['openPath', target]);
    return openPathFailure;
  },
  showItemInFolder(target) {
    shellCalls.push(['showItemInFolder', target]);
  },
  async openExternal(uri) {
    shellCalls.push(['openExternal', uri]);
  }
};
let clipboardText = 'local clipboard';
const clipboard = {
  async readText() { return clipboardText; },
  writeText(value) { clipboardText = value; }
};
const spawnCalls = [];
const windowsSpawn = (executable, argv, options) => {
  spawnCalls.push({ executable, argv, options });
  const child = new EventEmitter();
  child.unref = () => { child.unrefCalled = true; };
  queueMicrotask(() => child.emit('spawn'));
  return child;
};

try {
  const operations = createLegacyOperations({ shell, clipboard, platform: 'win32', spawn: windowsSpawn });
  const measured = createDesktopOsOperations({
    shell, platform: 'win32', spawn: windowsSpawn, clipboard: { readText: assert.fail, writeText: assert.fail }
  });
  await assert.rejects(measured.run({ action: 'clipboard_read' }), /Unsupported native desktop action/);
  await assert.rejects(measured.run({ action: 'clipboard_write', text: 'do not write' }), /Unsupported native desktop action/);
  assert.deepEqual(await measured.run({ action: 'open_path', path: file }), { ok: true, platform: 'win32' });
  await measured.run({ action: 'launch_application', application: 'notepad.exe' });
  assert.equal(spawnCalls.at(-1).executable, 'notepad.exe');
  assert.deepEqual(await operations.run({ action: 'open_path', path: file }), { ok: true, platform: 'win32' });
  assert.deepEqual(shellCalls.at(-1), ['openPath', file]);

  openPathFailure = 'No application is associated with this file.';
  await assert.rejects(() => operations.run({ action: 'open_path', path: file }), /No application is associated/i);
  openPathFailure = '';

  assert.deepEqual(await operations.run({ action: 'reveal_path', path: file }), { ok: true, platform: 'win32' });
  assert.deepEqual(shellCalls.at(-1), ['showItemInFolder', file]);
  await assert.rejects(() => operations.run({ action: 'reveal_path', path: 'relative.txt' }), /must be absolute/i);

  await operations.run({ action: 'open_uri', uri: 'https://example.com/docs' });
  assert.deepEqual(shellCalls.at(-1), ['openExternal', 'https://example.com/docs']);
  await assert.rejects(() => operations.run({ action: 'open_uri', uri: 'not a uri' }), /absolute valid URI/i);
  await assert.rejects(() => operations.run({ action: 'open_uri', uri: 'file:///tmp/secret.txt' }), /protocol is not allowed/i);

  await operations.run({ action: 'launch_application', application: 'notepad.exe' });
  assert.equal(spawnCalls.at(-1).executable, 'notepad.exe');
  assert.deepEqual(spawnCalls.at(-1).argv, []);
  assert.equal(spawnCalls.at(-1).options.shell, false);
  assert.equal(spawnCalls.at(-1).options.detached, true);

  const missingWindows = createLegacyOperations({
    shell,
    clipboard,
    platform: 'win32',
    spawn() {
      const child = new EventEmitter();
      queueMicrotask(() => {
        const error = new Error('spawn ENOENT');
        error.code = 'ENOENT';
        child.emit('error', error);
      });
      return child;
    }
  });
  await assert.rejects(
    () => missingWindows.run({ action: 'launch_application', application: 'missing-app.exe' }),
    /could not be launched.*ENOENT/i
  );
  await assert.rejects(
    () => operations.run({ action: 'launch_application', application: 'C:\\Windows\\notepad.exe' }),
    /not a path or command/i
  );

  assert.deepEqual(await operations.run({ action: 'clipboard_read' }), {
    ok: true,
    platform: 'win32',
    text: 'local clipboard'
  });
  await operations.run({ action: 'clipboard_write', text: 'a\u0000b' });
  assert.equal(clipboardText, 'ab');
  await assert.rejects(
    () => operations.run({ action: 'clipboard_write', text: 'x'.repeat(64 * 1024 + 1) }),
    /64 KiB/i
  );

  let reads = 0;
  let readFailure;
  const linuxClipboard = createLegacyOperations({
    shell,
    clipboard: {
      ...clipboard,
      async readText() {
        reads++;
        if (readFailure) throw readFailure;
        return clipboardText;
      }
    },
    platform: 'linux'
  });
  configureDesktopNativeBridge(payload => linuxClipboard.run(payload));
  const workspace = { alias: 'fixture', path: root };
  const enabled = { computerControl: { enabled: true } };
  const readArgs = { action: 'clipboard_read' };
  await assert.rejects(runDesktopAction(workspace, {}, readArgs), { code: 'COMPUTER_CONTROL_DISABLED' });
  const preAborted = new AbortController();
  preAborted.abort();
  await assert.rejects(runDesktopAction(workspace, enabled, readArgs, { signal: preAborted.signal }), {
    name: 'AbortError'
  });
  assert.equal(reads, 0);

  const read = () => runDesktopAction(workspace, enabled, readArgs);
  for (const text of ['Clipboard é 📎', '', 'é'.repeat(32 * 1024)]) {
    clipboardText = text;
    assert.deepEqual(await read(), {
      ok: true, workspace: 'fixture', action: 'clipboard_read', platform: 'linux', text, textLength: text.length
    });
  }
  clipboardText += 'x';
  await assert.rejects(read, /64 KiB/i);
  readFailure = new Error('Fixture clipboard provider rejected the read.');
  await assert.rejects(read, error => error === readFailure);

  const entered = Promise.withResolvers();
  const observation = Promise.withResolvers();
  const delayedClipboard = createLegacyOperations({
    shell,
    clipboard: {
      ...clipboard,
      async readText() {
        entered.resolve();
        return observation.promise;
      }
    },
    platform: 'linux'
  });
  const inFlight = new AbortController();
  let nativeRead;
  configureDesktopNativeBridge((payload, options) => {
    assert.equal(options.signal, inFlight.signal, 'the bridge receives the original queue signal');
    nativeRead = delayedClipboard.run(payload, options);
    return nativeRead;
  });
  const pendingRead = runDesktopAction(workspace, enabled, readArgs, { signal: inFlight.signal });
  await entered.promise;
  inFlight.abort();
  observation.resolve('Synthetic clipboard observation after cancellation.');
  await assert.rejects(nativeRead, error => error === inFlight.signal.reason);
  await assert.rejects(pendingRead, error => error === inFlight.signal.reason);
  let readsAfterCancellation = 0;
  const cancelledHost = createLegacyOperations({
    shell,
    clipboard: { ...clipboard, readText() { readsAfterCancellation++; return 'inert'; } },
    platform: 'win32'
  });
  await assert.rejects(cancelledHost.run(readArgs, { signal: inFlight.signal }), { name: 'AbortError' });
  assert.equal(readsAfterCancellation, 0, 'native cancellation before the effect must not read');

  const linuxMissingLauncher = createLegacyOperations({
    shell,
    clipboard,
    platform: 'linux',
    spawn(executable, argv, options) {
      assert.equal(executable, 'gtk-launch');
      assert.deepEqual(argv, ['org.example.App']);
      assert.equal(options.shell, false);
      const child = new EventEmitter();
      child.stderr = new PassThrough();
      queueMicrotask(() => {
        const error = new Error('spawn gtk-launch ENOENT');
        error.code = 'ENOENT';
        child.emit('error', error);
      });
      return child;
    }
  });
  await assert.rejects(
    () => linuxMissingLauncher.run({ action: 'launch_application', application: 'org.example.App' }),
    /requires gtk-launch/i
  );

  const macCalls = [];
  const macOperations = createLegacyOperations({
    shell,
    clipboard,
    platform: 'darwin',
    spawn(executable, argv, options) {
      macCalls.push({ executable, argv, options });
      const child = new EventEmitter();
      child.stderr = new PassThrough();
      queueMicrotask(() => child.emit('close', 0));
      return child;
    }
  });
  await macOperations.run({ action: 'clipboard_write', text: 'é\u0000漢' });
  assert.deepEqual(await macOperations.run({ action: 'clipboard_read' }), {
    ok: true, platform: 'darwin', text: 'é漢'
  });
  await macOperations.run({ action: 'launch_application', application: 'TextEdit' });
  assert.equal(macCalls[0].executable, '/usr/bin/open');
  assert.deepEqual(macCalls[0].argv, ['-a', 'TextEdit']);
  assert.equal(macCalls[0].options.shell, false);

  const unsupported = createLegacyOperations({ shell, clipboard, platform: 'freebsd', spawn: windowsSpawn });
  await assert.rejects(
    () => unsupported.run({ action: 'launch_application', application: 'editor' }),
    /not supported on platform/i
  );
} finally {
  configureDesktopNativeBridge(null);
  fs.rmSync(root, { recursive: true, force: true });
}

console.log('Electron structured desktop adapter uses deterministic shell/clipboard APIs and shell-free platform launchers.');

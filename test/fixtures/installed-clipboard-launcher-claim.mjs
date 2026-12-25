import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import { PassThrough, Readable, Writable } from 'node:stream';
import { mock } from 'node:test';
import { claimInstalledClipboardLauncher } from '../../electron/installed-clipboard-launcher.js';
import { verifyInstalledClipboardExecutor } from './installed-clipboard-actor.mjs';

const probeLine = 'RELAI_WINDOWS_CLIPBOARD_LAUNCHER_PROVENANCE=verified\n';
const claimedLine = '{"phase":"claimed","version":1}\n';

function sha256(bytes) { return createHash('sha256').update(bytes).digest('hex'); }

function fixture({ receipt = probeLine, closed = true, code = 0, claimed = claimedLine, pid = 4321, portable = false } = {}) {
  const root = 'C:\\RelaiTest\\Programs\\Rel.AI MCP';
  const resourcesPath = root + '\\resources';
  const exePath = resourcesPath + '\\bin\\relai-native\\desktop-backend\\relai-mcp.exe';
  const utilityConfigPath = 'C:\\RelaiTest\\profile\\config.json';
  const syntheticImage = Buffer.from('inert backend fixture bytes');
  const stat = {
    nlink: 1n, dev: 7n, ino: 19n, size: BigInt(syntheticImage.length), mtimeNs: 3n, ctimeNs: 5n,
    isFile: () => true
  };
  const checked = { opens: 0, closes: 0, kills: 0, calls: [], writes: [] };
  const input = new PassThrough();
  const output = new Writable({
    write(bytes, _encoding, callback) {
      checked.writes.push(bytes.toString('utf8'));
      if (claimed) queueMicrotask(() => input.write(claimed));
      callback();
    }
  });
  input.fd = 0;
  output.fd = 1;
  const app = { isPackaged: true, getAppPath: () => resourcesPath + '\\app.asar' };
  const options = {
    app, platform: 'win32', env: {}, execPath: root + '\\Rel.AI MCP Electron.exe', resourcesPath,
    utilityConfigPath, selfPid: 4321,
    packagedPin: { size: syntheticImage.length, sha256: sha256(syntheticImage) },
    files: {
      lstatSync: (_file, options) => options?.bigint ? stat : { ...stat, nlink: 1 },
      realpathSync: { native: file => file },
      promises: { open: async (file, mode) => {
        assert.equal(file, exePath);
        assert.equal(mode, 'r');
        checked.opens++;
        return {
          stat: async () => stat,
          createReadStream: () => Readable.from([syntheticImage.subarray(0, 3), syntheticImage.subarray(3)]),
          close: async () => { checked.closes++; }
        };
      } }
    },
    stdio: () => [input, output],
    spawnChild(executable, args, launch) {
      checked.calls.push({ executable, args, launch });
      const child = new EventEmitter();
      child.stderr = new PassThrough();
      child.kill = () => {
        checked.kills++;
        queueMicrotask(() => child.emit('close', null, 'SIGTERM'));
        return true;
      };
      queueMicrotask(() => {
        if (receipt) {
          child.stderr.write(receipt.slice(0, 9));
          child.stderr.end(receipt.slice(9));
        }
        if (closed) child.emit('close', code, null);
      });
      return child;
    }
  };
  input.write(JSON.stringify({ version: 1, installedBootstrap: {
    role: portable ? 'windows-portable-electron' : 'windows-installed-electron', electronPid: pid
  } }) + '\n');
  return { input, output, options, checked, exePath, utilityConfigPath };
}

async function verifyInstalledClipboardLauncherClaim() {
  for (const roles of [
    { platform: 'darwin' },
    { packagedPin: null, env: { REL_AI_MCP_NATIVE_DESKTOP_PIPE: 'simulated' } }
  ]) {
    const f = fixture();
    assert.equal(await claimInstalledClipboardLauncher({ ...f.options, ...roles }), null);
    assert.equal(f.checked.calls.length, 0);
  }
  const ordinary = fixture();
  assert.equal(await claimInstalledClipboardLauncher({
    ...ordinary.options, execPath: ordinary.options.execPath.replace(' Electron.exe', '.exe')
  }), null, 'a canonical portable executable is not the separately pinned installed Electron role');
  assert.equal(ordinary.checked.calls.length, 0);

  const portableFixture = (role = true) => {
    const f = fixture({ portable: role });
    f.options.portable = true;
    f.options.execPath = f.options.execPath.replace(' Electron.exe', ' Portable Electron.exe');
    f.options.env = {
      PORTABLE_EXECUTABLE_DIR: 'D:\\Removable Media',
      PORTABLE_EXECUTABLE_FILE: 'D:\\Removable Media\\renamed portable.exe',
      PORTABLE_EXECUTABLE_APP_FILENAME: 'Rel.AI MCP'
    };
    const stat = f.options.files.lstatSync;
    f.options.files.lstatSync = (entry, opts) => {
      if (entry.endsWith('\\app-update.yml')) throw Object.assign(new Error('missing'), { code:'ENOENT' });
      return stat(entry, opts);
    };
    return f;
  };
  const moved = portableFixture();
  const portable = await claimInstalledClipboardLauncher(moved.options);
  assert.equal(portable.endpoint.isLive(), true);
  portable.endpoint.dispose();
  const nsis = portableFixture(false);
  assert.deepEqual(await claimInstalledClipboardLauncher(nsis.options), { required:true });
  assert.equal(nsis.checked.writes.length, 0, 'another role must not receive the portable claim');
  const configured = portableFixture();
  configured.options.files.lstatSync = () => ({ isFile: () => true, nlink: 1 });
  assert.deepEqual(await claimInstalledClipboardLauncher(configured.options), { required:true });
  assert.equal(configured.checked.calls.length, 0, 'the portable image cannot have an updater');
  const wrongDigest = fixture();
  assert.deepEqual(await claimInstalledClipboardLauncher({
    ...wrongDigest.options, packagedPin: { ...wrongDigest.options.packagedPin, sha256: '0'.repeat(64) }
  }), { required: true });
  assert.equal(wrongDigest.checked.calls.length, 0, 'no verifier process starts for different pinned bytes');
  assert.equal(wrongDigest.checked.opens, wrongDigest.checked.closes);

  for (const settings of [
    { receipt: 'bad frame\n' }, { receipt: '' }, { receipt: probeLine + probeLine },
    { receipt: probeLine.slice(0, -1) }, { code: 1 }, { pid: 1111 },
    { claimed: claimedLine + claimedLine }, { claimed: '{"phase":"claimed","version":2}\n' }
  ]) {
    const f = fixture(settings);
    assert.deepEqual(await claimInstalledClipboardLauncher(f.options), { required: true });
    assert.equal(f.checked.opens, f.checked.closes, 'failure must release the measured backend descriptor');
    assert.equal(f.input.listenerCount('data'), 0, 'failed proof must not retain a decoder');
    assert.equal(f.input.listenerCount('error'), 0, 'failed proof disposes its stream listeners');
    assert.equal(f.output.listenerCount('error'), 0);
    if (!Object.hasOwn(settings, 'claimed')) assert.equal(f.checked.writes.length, 0, 'do not claim until the verifier and startup both pass');
  }

  const missingClose = fixture({ closed: false });
  mock.timers.enable({ apis: ['setTimeout'] });
  try {
    const admission = claimInstalledClipboardLauncher(missingClose.options);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(missingClose.checked.calls.length, 1);
    assert.equal(missingClose.checked.writes.length, 0, 'receipt bytes without process close are never enough');
    mock.timers.tick(8_000);
    assert.deepEqual(await admission, { required: true });
    assert.equal(missingClose.checked.kills, 1, 'only the exact inert verification child is stopped');
  } finally { mock.timers.reset(); }

  const live = fixture();
  const proof = await claimInstalledClipboardLauncher(live.options);
  assert.equal(proof.required, true);
  assert.equal(proof.endpoint.isLive(), true);
  assert.equal(proof.endpoint.input, live.input);
  assert.equal(proof.endpoint.output, live.output);
  assert.equal(live.checked.opens, 1);
  assert.equal(live.checked.closes, 1);
  assert.deepEqual(live.checked.calls, [{
    executable: live.exePath, args: ['--desktop-clipboard-verify-launcher'],
    launch: { shell: false, windowsHide: true, stdio: [0, 1, 'pipe'], env: {} }
  }]);
  assert.deepEqual(live.checked.writes, [JSON.stringify({
    phase: 'claim', version: 1, profileSha256: sha256(live.utilityConfigPath)
  }) + '\n'], 'the only Main write is the real profile equality claim, not a Clipboard request');
  assert.deepEqual(await claimInstalledClipboardLauncher(live.options), { required: true },
    'the same stream pair cannot admit a second launcher session or replay its receipt');
  assert.equal(live.checked.calls.length, 1);
  proof.endpoint.dispose();
  proof.endpoint.dispose();
  assert.equal(proof.endpoint.isLive(), false);
  assert.equal(live.output.listenerCount('error'), 0);
  assert.equal(live.input.listenerCount('error'), 0);

  const severed = fixture();
  const severedProof = await claimInstalledClipboardLauncher(severed.options);
  severed.output.emit('close');
  assert.equal(severedProof.endpoint.isLive(), false);
  severedProof.endpoint.dispose();
  await verifyInstalledClipboardExecutor();
}

export { verifyInstalledClipboardLauncherClaim };

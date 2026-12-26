import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { EventEmitter, once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createConnection, createServer, Socket } from 'node:net';
import { PassThrough, Readable, Writable } from 'node:stream';
import { mock } from 'node:test';
import { claimInstalledClipboardLauncher } from '../../electron/installed-clipboard-launcher.js';
import { verifyInstalledClipboardExecutor } from './installed-clipboard-actor.mjs';

const probeLine = 'RELAI_WINDOWS_CLIPBOARD_LAUNCHER_PROVENANCE=verified\n';
const pipeId = '7'.repeat(32);
const acceptedLine = 'claim-pipe accepted\n';
const claimedLine = '{"phase":"claimed","version":1}\n';

function sha256(bytes) { return createHash('sha256').update(bytes).digest('hex'); }

function fixture({
  receipt = probeLine, closed = true, code = 0, claimed = claimedLine, pid = 4321, portable = false,
  id = pipeId, accepted = acceptedLine, echoRelay = false, wrongEcho = false
} = {}) {
  const root = 'C:\\RelaiTest\\Programs\\Rel.AI MCP';
  const resourcesPath = root + '\\resources';
  const exePath = resourcesPath + '\\bin\\relai-native\\desktop-backend\\relai-mcp.exe';
  const utilityConfigPath = 'C:\\RelaiTest\\profile\\config.json';
  const syntheticImage = Buffer.from('inert backend fixture bytes');
  const stat = {
    nlink: 1n, dev: 7n, ino: 19n, size: BigInt(syntheticImage.length), mtimeNs: 3n, ctimeNs: 5n,
    isFile: () => true
  };
  const checked = { opens: 0, closes: 0, kills: 0, calls: [], connects: [], writes: [] };
  const input = new PassThrough();
  const stdout = new PassThrough();
  const output = new Writable({
    write(bytes, _encoding, callback) {
      const text = bytes.toString('utf8');
      checked.writes.push(text);
      if (text.startsWith('claim-pipe probe ')) {
        const echo = wrongEcho ? 'claim-pipe bound ' + '0'.repeat(32) + '\n' : text.replace('probe ', 'bound ');
        queueMicrotask(() => {
          if (echoRelay) {
            stdout.write(echo);
            input.end();
          } else input.write(echo);
        });
      } else if (claimed) queueMicrotask(() => input.write(claimed));
      callback();
    }
  });
  input.fd = 0;
  output.unref = () => {};
  stdout.fd = 1;
  stdout.write('ordinary stdout noise\n');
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
    stdin: () => input,
    connectOutput(connect) {
      checked.connects.push(connect);
      output.connecting = true;
      queueMicrotask(() => {
        output.connecting = false;
        output.emit('connect');
        if (accepted) input.write(accepted);
        else input.end();
      });
      return output;
    },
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
    role: portable ? 'windows-portable-electron' : 'windows-installed-electron', electronPid: pid, claimPipe: id
  } }) + '\n');
  return { input, output, stdout, options, checked, exePath, utilityConfigPath };
}

// Inert child: actual inherited stdin and independent kernel connection.
async function inertClaimPipeChild(endpointPath, { electronMain = false, noInlet = false, recordStage } = {}) {
  const f = fixture();
  let verifierInput;
  let outputAttempted = false;
  if (electronMain) {
    // Electron Windows Main still exposes its upstream EOF facade. Use the
    // production opener, never that facade or an injected replacement.
    assert.equal(process.stdin.fd, undefined);
    delete f.options.stdin;
  } else f.options.stdin = () => process.stdin;
  f.options.spawnChild = (_file, _args, options) => {
    recordStage?.('verifier-spawn');
    [verifierInput] = options.stdio;
    assert.deepEqual(options.stdio.slice(1), ['ignore', 'pipe']);
    if (electronMain) {
      assert(verifierInput instanceof Socket);
      assert.notEqual(verifierInput, process.stdin);
      assert.equal(verifierInput.writable, false);
      assert.notEqual(verifierInput.readableFlowing, true);
      assert.equal(verifierInput.bytesRead, 0, 'no read before the inherited verifier');
    } else assert.equal(verifierInput, process.stdin);
    // Only the inert receipt subprocess uses Node mode. The claimant
    // remains the browser/Main with its actual Windows stdio behavior.
    const verifier = electronMain
      ? { ...options, env: { ...options.env, ELECTRON_RUN_AS_NODE: '1' } } : options;
    const child = spawn(process.execPath, ['-e', `process.stderr.write(${JSON.stringify(probeLine)})`], verifier);
    child.once('spawn', () => recordStage?.('verifier-receipt'));
    return child;
  };
  if (electronMain) {
    f.options.selfPid = process.pid;
    const realpath = f.options.files.realpathSync.native;
    f.options.files.realpathSync.native = file => {
      if (file === f.exePath && !verifierInput) recordStage('inert-backend-measure');
      return realpath(file);
    };
    f.options.connectOutput = options => {
      outputAttempted = true;
      recordStage('pipe-connect');
      // Delegate the unmodified product options to the same builtin.
      // Neither an observation nor an exit status can admit the claim.
      const output = createConnection(options);
      output.once('connect', () => recordStage('pipe-connected'));
      output.once('error', () => recordStage('pipe-error'));
      return output;
    };
  } else f.options.connectOutput = options => {
    if (endpointPath) return createConnection({ ...options, path: endpointPath });
    // An anonymous OS pipe is enough on POSIX. Only the inert fixture
    // inherits fd 3; the Windows product never exports its reply socket.
    const socket = new Socket({ fd: 3, readable: false, writable: true });
    socket.connecting = true;
    queueMicrotask(() => {
      socket.connecting = false;
      socket.write('!', error => {
        if (error) socket.destroy(error);
        else socket.emit('connect');
      });
    });
    return socket;
  };
  recordStage?.('ordinary-stdout');
  process.stdout.write('ordinary stdout noise\n'); // not a control message
  recordStage?.('inert-role-layout');
  const admitted = await claimInstalledClipboardLauncher(f.options);
  if (noInlet) {
    assert.deepEqual(admitted, { required: true });
    assert.equal(verifierInput, undefined);
    assert.equal(outputAttempted, false);
    return;
  }
  assert(admitted?.endpoint?.isLive());
  const { input, output } = admitted.endpoint;
  assert.equal(input, verifierInput, 'use exactly the inlet passed to the verifier');
  recordStage?.('inert-retirement');
  if (electronMain) {
    assert.deepEqual(await claimInstalledClipboardLauncher(f.options), { required: true },
      'the owned inherited descriptor cannot be claimed twice');
    // This receipt is only for the inert Rust test. The real claim has
    // already completed. Keep the reply open through the Rust ACK postcheck.
    await new Promise((resolve, reject) => {
      admitted.endpoint.output.write('inert-claim-received\n', error => error ? reject(error) : resolve());
    });
  }
  const closed = output.closed ? Promise.resolve() : once(output, 'close');
  if (electronMain && !input.readableEnded) {
    // Rust closes its inlet only after reading the inert receipt.
    const retired = once(input, 'end');
    input.resume();
    await retired;
  }
  admitted.endpoint.dispose();
  await closed;
  assert(input.destroyed || !electronMain);
  if (!electronMain) input.destroy();
}

async function verifySeparateKernelPipe() {
  const id = randomBytes(16).toString('hex');
  const windows = process.platform === 'win32';
  const endpointPath = windows ? String.raw`\\.\pipe\RelAiDesktop-${id}-claim` : '';
  const server = windows ? createServer({ allowHalfOpen: true }) : null;
  let child;
  let writer;
  let timer;
  try {
    if (server) await new Promise((resolve, reject) => {
      server.once('error', reject);
      server.listen(endpointPath, resolve);
    });
    child = spawn(process.execPath, [import.meta.filename, '--inert-claim-pipe-child',
      endpointPath], { stdio: ['pipe', 'pipe', 'inherit', ...(windows ? [] : ['pipe'])], windowsHide: true });
    child.stdin.on('error', () => {});
    const childExited = once(child, 'close');
    let noise = '';
    child.stdout.on('data', chunk => { noise += String(chunk); });
    const paired = new Promise((resolve, reject) => {
      timer = setTimeout(() => reject(new Error('inert claim timed out')), 12_000);
      const attach = stream => {
        writer = stream;
        let frame = '';
        let phase = 0;
        let connecting = !windows;
        if (windows) child.stdin.write(acceptedLine);
        stream.on('error', reject);
        stream.on('data', bytes => {
          if (connecting) {
            connecting = false;
            if (String(bytes) !== '!') { reject(new Error('invalid fixture readiness')); return; }
            child.stdin.write(acceptedLine);
            return;
          }
          frame += bytes;
          if (frame.length > 150) { reject(new Error('unexpected inert frame length')); return; }
          if (!frame.endsWith('\n')) return;
          const probe = /^claim-pipe probe ([0-9a-f]{32})\n$/.exec(frame);
          const claim = JSON.stringify({ phase: 'claim', version: 1, profileSha256: sha256(fixture().utilityConfigPath) }) + '\n';
          if (phase === 0 && probe) child.stdin.write(`claim-pipe bound ${probe[1]}\n`);
          else if (phase === 1 && frame === claim) child.stdin.write(claimedLine);
          else { reject(new Error('unexpected inert frame')); return; }
          phase++;
          frame = '';
        });
        stream.once('end', () => {
          if (windows) stream.end();
          if (phase === 2 && frame === '') resolve();
          else reject(new Error('inert connection closed without exact transcript'));
        });
      };
      if (server) server.once('connection', attach);
      else attach(child.stdio[3]);
    });
    child.stdin.write(JSON.stringify({ version: 1, installedBootstrap: {
      role: 'windows-installed-electron', electronPid: 4321, claimPipe: id
    } }) + '\n');
    await Promise.all([paired, childExited.then(status => assert.deepEqual(status, [0, null]))]);
    assert.equal(noise, 'ordinary stdout noise\n');
  } finally {
    clearTimeout(timer);
    child?.stdin.destroy();
    child?.kill();
    writer?.destroy();
    if (server?.listening) await new Promise(resolve => server.close(resolve));
  }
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
  assert.equal(moved.output.destroyed, true);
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
    { id: 'other' }, { id: 'g'.repeat(32) }, { accepted: null }, { accepted: acceptedLine + acceptedLine },
    { wrongEcho: true }, { echoRelay: true },
    { claimed: claimedLine + claimedLine }, { claimed: '{"phase":"claimed","version":2}\n' }
  ]) {
    const f = fixture(settings);
    assert.deepEqual(await claimInstalledClipboardLauncher(f.options), { required: true });
    assert.equal(f.checked.opens, f.checked.closes, 'failure must release the measured backend descriptor');
    assert.equal(f.input.listenerCount('data'), 0, 'failed proof must not retain a decoder');
    assert.equal(f.input.listenerCount('error'), 0, 'failed proof disposes its stream listeners');
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(f.output.listenerCount('error'), 0);
    if (Object.hasOwn(settings, 'claimed')) assert.equal(f.checked.writes.length, 2);
    else if (settings.wrongEcho || settings.echoRelay) assert.match(f.checked.writes.join(''), /^claim-pipe probe [0-9a-f]{32}\n$/);
    else assert.deepEqual(f.checked.writes, [], 'a foreign or lost listener sees no bytes before the fixed acceptance');
    if (settings.receipt !== undefined || settings.code || settings.pid || settings.id) {
      assert.equal(f.checked.connects.length, 0, 'no pipe opens before an exact authenticated offer');
    } else assert.equal(f.output.destroyed, true, 'the one attempted connection is retired');
  }

  // Exercise the actual producer claim/retirement branches without a profile
  // or Clipboard. The observer must see a finite reason only after disposal.
  const rejectedPreAccept = async (f, expected, beforeAwait = () => {}) => {
    const observed = [];
    f.options.onPreAcceptFailure = value => {
      observed.push({ value, retired: f.output.destroyed, pinClosed: f.checked.closes === 1 });
      throw new Error('inert observer error cannot affect refusal');
    };
    const admission = claimInstalledClipboardLauncher(f.options);
    await beforeAwait();
    assert.deepEqual(await admission, { required: true });
    assert.deepEqual(observed, [{ value: expected, retired: true, pinClosed: true }]);
    assert.equal(f.checked.connects.length, 1);
    assert.deepEqual(f.checked.writes, [], 'pre-accept refusal carries no probe or profile');
  };
  await rejectedPreAccept(fixture({ accepted: null }), { stage: 'accept', reason: 'inlet-end' });
  await rejectedPreAccept(fixture({ accepted: 'inert wrong acceptance\n' }), { stage: 'accept', reason: 'bad-frame' });
  const lostReply = fixture();
  lostReply.options.connectOutput = connect => {
    lostReply.checked.connects.push(connect);
    lostReply.output.connecting = true;
    queueMicrotask(() => {
      lostReply.output.connecting = false;
      lostReply.output.emit('connect');
      setImmediate(() => lostReply.output.destroy(new Error('inert socket error never projected')));
    });
    return lostReply.output;
  };
  await rejectedPreAccept(lostReply, { stage: 'accept', reason: 'reply-error' });
  for (const stage of ['connect', 'accept']) {
    const f = fixture();
    f.options.connectOutput = connect => {
      f.checked.connects.push(connect);
      f.output.connecting = true;
      if (stage === 'accept') queueMicrotask(() => {
        f.output.connecting = false;
        f.output.emit('connect');
      });
      return f.output;
    };
    mock.timers.enable({ apis: ['setTimeout'] });
    try {
      await rejectedPreAccept(f, { stage, reason: 'timeout' }, async () => {
        await new Promise(resolve => setImmediate(resolve));
        assert.equal(f.checked.connects.length, 1);
        mock.timers.tick(3_999);
        assert.equal(f.output.destroyed, false, 'the original deadline was not shortened');
        mock.timers.tick(1);
      });
    } finally { mock.timers.reset(); }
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
  let unexpectedRefusals = 0;
  live.options.onPreAcceptFailure = () => { unexpectedRefusals++; };
  const proof = await claimInstalledClipboardLauncher(live.options);
  assert.equal(proof.required, true);
  assert.equal(proof.endpoint.isLive(), true);
  assert.equal(proof.endpoint.input, live.input);
  assert.equal(proof.endpoint.output, live.output);
  assert.equal(live.checked.opens, 1);
  assert.equal(live.checked.closes, 1);
  assert.deepEqual(live.checked.calls, [{
    executable: live.exePath, args: ['--desktop-clipboard-verify-launcher'],
    launch: { shell: false, windowsHide: true, stdio: [live.input, 'ignore', 'pipe'], env: {} }
  }]);
  assert.deepEqual(live.checked.connects, [{
    path: String.raw`\\.\pipe\RelAiDesktop-${pipeId}-claim`, allowHalfOpen: true
  }]);
  assert.equal(live.checked.writes.length, 2);
  assert.match(live.checked.writes[0], /^claim-pipe probe [0-9a-f]{32}\n$/);
  assert.equal(live.checked.writes[1], JSON.stringify({
    phase: 'claim', version: 1, profileSha256: sha256(live.utilityConfigPath)
  }) + '\n', 'only the paired client may carry a real profile equality claim');
  assert.equal(String(live.stdout.read()), 'ordinary stdout noise\n');
  assert.deepEqual(await claimInstalledClipboardLauncher(live.options), { required: true },
    'the same stream pair cannot admit a second launcher session or replay its receipt');
  assert.equal(live.checked.calls.length, 1);
  proof.endpoint.dispose();
  proof.endpoint.dispose();
  assert.equal(proof.endpoint.isLive(), false);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(live.output.destroyed, true);
  assert.equal(live.output.listenerCount('error'), 0);
  assert.equal(live.input.listenerCount('error'), 0);
  assert.equal(unexpectedRefusals, 0, 'success and deliberate final disposal are not early refusals');

  const severed = fixture();
  const severedProof = await claimInstalledClipboardLauncher(severed.options);
  severed.output.emit('close');
  assert.equal(severedProof.endpoint.isLive(), false);
  severedProof.endpoint.dispose();
  await verifySeparateKernelPipe();
  await verifyInstalledClipboardExecutor();
}

if (import.meta.main) {
  assert.equal(process.argv.length, 4);
  assert.equal(process.argv[2], '--inert-claim-pipe-child');
  const endpointPath = process.argv[3];
  if (process.platform === 'win32') {
    const prefix = String.raw`\\.\pipe\RelAiDesktop-`;
    assert(endpointPath.startsWith(prefix));
    assert.match(endpointPath.slice(prefix.length), /^[0-9a-f]{32}-claim$/);
  } else assert.equal(endpointPath, '');
  await inertClaimPipeChild(endpointPath);
}

async function verifyInertElectronDirectionalClaim(recordStage, noInlet = false) {
  const manifest = JSON.parse(await readFile(new URL('../../electron/package.json', import.meta.url), 'utf8'));
  assert.equal(process.platform, 'win32');
  assert.equal(process.type, 'browser');
  assert.equal(process.versions.electron, manifest.devDependencies.electron);
  recordStage('before-verifier');
  await inertClaimPipeChild(undefined, { electronMain: true, recordStage, noInlet });
}

export { verifyInertElectronDirectionalClaim, verifyInstalledClipboardLauncherClaim };

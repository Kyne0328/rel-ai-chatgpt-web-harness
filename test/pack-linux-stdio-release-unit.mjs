import assert from 'node:assert/strict';
import childProcess, { spawnSync } from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { mock } from 'node:test';
import { installedStdioRpc } from './helpers/http-mcp.mjs';
import { readInstalledHttpShutdownProgress, readInstalledHttpShutdownResources, withHeadedHttpPeerDrain } from './helpers/http-test-server.mjs';
import { classifyHttpShutdownResources } from '../src/http/close-server.js';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { list } from 'tar';
import { packLinuxStdioRelease } from '../scripts/pack-linux-stdio-release.mjs';
import { verifyPackedReadSidecar } from '../scripts/packaged-read-sidecar.mjs';

// Only complete, ordered, fixed acceptance lines identify a shutdown stage.
const shutdownLine = stage => 'RELAI_HTTP_SHUTDOWN_PROGRESS=' + stage + '\n';
const entered = shutdownLine('entered'), listener = shutdownLine('listener-closed');
const failed = shutdownLine('listener-failed'), joined = shutdownLine('requests-settled');
assert.deepEqual(readInstalledHttpShutdownProgress('private output\n' + entered + listener + joined),
  {stage:'requests-settled',listenerFailed:false});
assert.deepEqual(readInstalledHttpShutdownProgress(entered + failed + listener),
  {stage:'listener-closed',listenerFailed:true});
for (const invalid of [
  '', entered + entered, entered + joined, listener + entered, failed + entered,
  entered + failed + failed, entered + shutdownLine('other-secret'),
  entered + listener.trimEnd(), entered + 'quoted ' + listener,
  entered + shutdownLine('exit-ready'), entered + 'x'.repeat(16_384) + listener
]) assert.equal(readInstalledHttpShutdownProgress(invalid),null);

const ready = entered + listener + joined + shutdownLine('transport-settled') + shutdownLine('core-settled') + shutdownLine('exit-ready');
const refs = value => 'RELAI_HTTP_SHUTDOWN_REFS=' + value + '\n';
const sampleRefs = 'timer:3plus|pipe:1|other:2';
assert.equal(classifyHttpShutdownResources(['private raw resource','Timeout','PipeWrap','Timeout','Timeout','other private resource','Timeout']),sampleRefs);
assert.equal(classifyHttpShutdownResources([]),'none');
assert.equal(readInstalledHttpShutdownResources(ready + refs(sampleRefs)),sampleRefs);
assert.equal(readInstalledHttpShutdownResources(ready + refs('none')),'none');
for (const invalid of [
  ready, entered + refs(sampleRefs), ready + '\n' + refs(sampleRefs), ready + refs(sampleRefs).trimEnd(),
  ready + refs('timer:0'), ready + refs('pipe:1|timer:2'), ready + refs('pipe:1|pipe:2'),
  ready + refs('private:1'), ready + refs('none|timer:2'), ready + refs('none') + refs(sampleRefs)
]) assert.equal(readInstalledHttpShutdownResources(invalid),null);

// No real waiting, profile, or child. A healthy sequence longer than 40 s
// must survive, but an unrelated frame must never prolong a stuck request.
mock.timers.enable({apis:['Date','setTimeout']});
try {
  const fixture = (options = {}) => {
    const server = Object.assign(new EventEmitter(), {
      stdout:new PassThrough(), stdin:new PassThrough(), kill(signal) { this.signalCode = signal; }
    });
    const call = installedStdioRpc(server,{watchdog:true,...options});
    const reply = id => server.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result:{ok:true}}) + '\n');
    return {server,call,reply};
  };
  const {server,call,reply} = fixture();
  for (const id of [963,964]) {
    const pending = call(id,'tools/call');
    await assert.rejects(call(id,'tools/call'),/duplicate pending/);
    mock.timers.tick(21_000);
    reply(id);
    assert.equal((await pending).id,id);
    assert.equal(server.signalCode,undefined);
  }
  const stalled = call(965,'tools/call');
  mock.timers.tick(39_999);
  reply(964);
  assert.equal(server.signalCode,undefined);
  mock.timers.tick(1);
  await assert.rejects(stalled,/watchdog fired: .*idleMs=40000 .*watchdog=idle/);
  assert.equal(server.signalCode,'SIGKILL');
  await assert.rejects(call(966,'tools/call'),/closed before request: .*watchdog=idle/);
  const healthy = fixture();
  for (let id = 1; id <= 3; id++) {
    const request = healthy.call(id,'tools/call');
    mock.timers.tick(29_000);
    healthy.reply(id);
    await request;
  }
  const over = healthy.call(4,'tools/call');
  mock.timers.tick(3000);
  await assert.rejects(over,/watchdog fired: .*watchdog=total/);
  const closed = fixture();
  const waiting = closed.call(1,'tools/call');
  closed.server.stdout.emit('end');
  closed.server.emit('close');
  await assert.rejects(waiting,/closed before reply: .*watchdog=no/);
  await assert.rejects(closed.call(2,'tools/call'),/closed before request: .*watchdog=no/);
  const late = fixture({fixture:'foreign',peer:2,watchdog:false});
  const discovery = late.call(1,'server/discover');
  late.reply(1);
  await discovery;
  const first = late.call('secret-id','tools/call',{name:'relai_read',arguments:{path:'secret-path'}});
  const second = late.call(3,'tools/call',{name:'secret-name'});
  late.server.stdout.emit('end');
  mock.timers.tick(249);
  late.server.exitCode = 23;
  late.server.emit('exit',23,null);
  late.server.emit('close',23,null);
  for (const [pending,suffix] of [[first,'2 operation=tools/call:relai_read'],[second,'3 operation=tools/call:other']]) {
    await assert.rejects(pending,error => {
      assert.match(error.message,/exit=23 signal=- watchdog=no fixture=foreign-2 request=/);
      assert(error.message.endsWith('request=' + suffix));
      assert.doesNotMatch(error.message,/secret/);
      return true;
    });
  }
  const unknown = fixture({fixture:'primary'});
  const unanswered = unknown.call('secret-id','secret-method');
  unknown.server.stdout.emit('end');
  mock.timers.tick(250);
  await assert.rejects(unanswered,/exit=- signal=- watchdog=no fixture=primary request=1 operation=other$/);
  assert.equal(unknown.server.listenerCount('exit'),0);
  assert.equal(unknown.server.signalCode,undefined);
  unknown.server.emit('close');
  mock.timers.tick(90_000);
  assert.equal(closed.server.signalCode,undefined);

  const headedPeer = (normalExit, marker = '') => {
    const signals = [];
    const child = Object.assign(new EventEmitter(), {
      exitCode:null, signalCode:null,
      kill(signal) {
        signals.push(signal);
        if (signal === 'SIGKILL') {
          if (this.exitCode === 0) { this.emit('close',0,null); return false; }
          this.signalCode = signal;
          this.emit('close',null,signal);
        } else if (normalExit) {
          this.exitCode = 0;
          this.emit('close',0,null);
        }
        return true;
      }
    });
    return {child,signals,getStderr:() => 'private child text\n' + marker};
  };
  const ordinary = headedPeer(true);
  const proof = Object.freeze({verifyShutdown:() => {}});
  let chromeObservations = 0;
  const headedProof = Object.freeze({...proof,watchdogChromePresent:()=>{ chromeObservations++; }});
  assert.equal(await withHeadedHttpPeerDrain(ordinary,() => headedProof), headedProof);
  assert.deepEqual(ordinary.signals,['SIGTERM']);
  assert.equal(chromeObservations,0);
  const earlyAssertion = headedPeer(true);
  await assert.rejects(withHeadedHttpPeerDrain(earlyAssertion,() => assert.fail('private discovery')),
    /exercise=assertion stage=discover lastRequest=none drain=normal watchdogExit=none watchdogClose=none$/);
  const hanging = headedPeer(false);
  const forced = withHeadedHttpPeerDrain(hanging,note => {
    note({name:'relai_browser',arguments:{action:'stop',url:'private route'}});
    return proof;
  });
  await Promise.resolve();
  assert.deepEqual(hanging.signals,['SIGTERM']);
  mock.timers.tick(9999);
  assert.deepEqual(hanging.signals,['SIGTERM']);
  mock.timers.tick(1);
  await assert.rejects(forced,/exercise=pass stage=actions lastRequest=browser:stop drain=watchdog watchdogExit=pending watchdogClose=pending$/);
  assert.deepEqual(hanging.signals,['SIGTERM','SIGKILL']);
  const pendingClose = headedPeer(false,ready + refs(sampleRefs));
  const waitingForPipes = withHeadedHttpPeerDrain(pendingClose,() => headedProof);
  await Promise.resolve();
  pendingClose.child.exitCode = 0;
  pendingClose.child.emit('exit',0,null);
  mock.timers.tick(10_000);
  await assert.rejects(waitingForPipes,/drain=watchdog watchdogExit=zero watchdogClose=pending shutdownStage=exit-ready listenerFailed=false exitReadyResources=timer:3plus\|pipe:1\|other:2 watchdogChrome=pinned$/);
  assert.equal(chromeObservations,1);
  const fadedChrome = headedPeer(false,ready + refs('none'));
  const waitingWithMismatch = withHeadedHttpPeerDrain(fadedChrome,() => ({
    ...proof,watchdogChromePresent:()=>{ throw new Error('private profile or PID'); }
  }));
  await Promise.resolve();
  mock.timers.tick(10_000);
  await assert.rejects(waitingWithMismatch,error => {
    assert.match(error.message,/exitReadyResources=none watchdogChrome=unconfirmed$/);
    assert.doesNotMatch(error.message,/private/);
    return true;
  });
  const badThenHanging = headedPeer(false,
    'RELAI_HTTP_SHUTDOWN_FAILURE=http:closed,owner:unconfirmed,ownerSteps:browserSessions\n');
  const both = withHeadedHttpPeerDrain(badThenHanging,note => {
    note({name:'relai_browser',arguments:{action:'private action'}});
    assert.fail('private assertion detail');
  });
  mock.timers.tick(10_000);
  await assert.rejects(both,error => {
    assert.match(error.message,/exercise=assertion stage=actions lastRequest=other drain=watchdog watchdogExit=pending watchdogClose=pending http=closed owner=unconfirmed steps=browserSessions$/);
    assert.doesNotMatch(error.message,/private/);
    return true;
  });
} finally { mock.timers.reset(); }

// The synthetic package below is not Read-selected. Check the outer receipt,
// not just the selected-owner precondition or the inner archive manifest.
const receiptSource = packLinuxStdioRelease.toString().split('const receipt = {')[1]?.split('return receipt;')[0];
assert.match(receiptSource, /installedUiStopOwnership:\s*packed\.installedUiStopOwnership\b/,
  'UI Stop must remain in the outer archive receipt');
assert.match(receiptSource, /installedComposeOwnership:\s*packed\.installedComposeOwnership\b/,
  'the Linux archive receipt must forward the selected Compose owner');
assert.match(receiptSource, /installedInspectAuditOwnership:\s*packed\.installedInspectAuditOwnership\b/,
  'the Linux archive receipt must forward the selected Inspect audit owner');
assert.match(receiptSource, /installedSemanticSearchOwnership:\s*packed\.installedSemanticSearchOwnership\b/,
  'the Linux archive receipt must forward the selected Semantic search owner');
const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-linux-stdio-release-unit-'));
const rootDir = path.join(temp, 'source');
const destination = path.join(temp, 'output');
const entry = fileURLToPath(new URL('../scripts/pack-linux-stdio-release.mjs', import.meta.url));
const toolchain = process.argv[2];
const options = { rootDir, destination, nativeReadToolchainBin: toolchain ?? '/no-rust/bin' };

function put(relative, body) {
  const file = path.join(rootDir, relative);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, body);
}

try {
  fs.mkdirSync(destination);
  const host = Object.getOwnPropertyDescriptor(process, 'arch');
  Object.defineProperty(process, 'arch', { ...host, value: 'arm64' });
  try {
    await assert.rejects(packLinuxStdioRelease(options), /requires a native Linux x64 host/);
  } finally {
    Object.defineProperty(process, 'arch', host);
  }

  const badCli = spawnSync(process.execPath, [entry, '--destination', destination, '--destination', destination],
    { encoding: 'utf8', timeout: 10_000 });
  assert.equal(badCli.status, 1);
  assert.equal(badCli.stdout, '');
  assert.match(badCli.stderr, /once, each with an absolute directory/);

  if (process.platform === 'linux' && process.arch === 'x64') {
    await assert.rejects(packLinuxStdioRelease({ rootDir, destination }), /absolute Rust 1\.95\.0/);
    await assert.rejects(packLinuxStdioRelease({ ...options, destination: path.join(temp, 'missing') }),
      /destination must be an existing directory/);
    const symlink = path.join(temp, 'output-link');
    fs.symlinkSync(destination, symlink);
    await assert.rejects(packLinuxStdioRelease({ ...options, destination: symlink }), /no symlink components/);

    const version = '0.0.0-test';
    const finalPath = path.join(destination, `rel-ai-mcp-${version}-linux-x64.tgz`);
    put('package.json', JSON.stringify({ name: 'rel-ai-mcp', version, private: true,
      bin: { 'rel-ai-mcp': 'bin/rel-ai-mcp.js' }, files: ['bin/','src/'] }));
    for (const name of ['bridge/execOwner','isolatedExecution','tools/workHistoryProjection',
      'mcp/installedSnapshotOwnership','bridge/snapshot','bridge/snapshotManifests',
      'mcp/installedProcessListOwnership','bridge/legacyProcessList',
      'mcp/installedProcessReadOwnership','bridge/legacyProcessRead',
      'mcp/installedProcessWriteOwnership','bridge/legacyProcessWrite',
      'mcp/installedProcessStartOwnership','bridge/legacyProcessStart',
      'mcp/installedProcessStopOwnership','bridge/legacyProcessStop',
      'mcp/installedReplayOwnership','legacyReviewReplay','bridge/legacyNativeReplay',
      'reviewCheckpointIssuer','bridge/legacyPublicDiff','bridge/legacyTidyRun','bridge/legacyTidyPlan','bridge/reviewReplayChecksum',
      'mcp/installedWorkHistoryOwnership','tools/legacyHistoryProjection',
      'mcp/installedGoalStatusOwnership','tools/legacyGoalStatus',
      'mcp/installedGoalPauseOwnership','tools/legacyGoalPause',
      'mcp/installedGoalStopOwnership','tools/legacyGoalStop',
      'mcp/installedGoalResumeOwnership','tools/legacyGoalResume',
      'mcp/installedGoalUpdateOwnership','tools/legacyGoalUpdate',
      'mcp/installedWorkResultOwnership','tools/legacyOperationResult',
      'mcp/installedWorkStatusOwnership','tools/legacyWorkStatus',
      'mcp/installedWorkBeginOwnership','tools/legacyWorkBegin',
      'mcp/installedWorkPlanOwnership','tools/legacyWorkPlan',
      'mcp/installedWorkContextOwnership','tools/legacyWorkContext',
      'mcp/installedWorkStopOwnership','tools/legacyWorkStop',
      'mcp/installedWorkCancelOwnership','tools/legacyWorkCancel',
      'mcp/installedWorkFinishOwnership','tools/legacyWorkFinish',
      'mcp/installedSearchOwnership','bridge/search','bridge/searchPlanner','bridge/searchContext',
      'bridge/searchRankingProjection','bridge/filesystemSearchCollectorWorker']) {
      put('src/' + name + '.js', fs.readFileSync(new URL('../src/' + name + '.js',import.meta.url)));
    }
    // Work Status validates the compiled shared adapter before stripping its retired effect.
    for (const input of ['nativeOrdinaryRead.js', 'contracts/mcp.ts', 'mcp/principal.ts', 'mcp/contracts.ts']) {
      put('src/' + input, fs.readFileSync(new URL('../src/' + input, import.meta.url)));
    }
    put('src/durableState.ts', fs.readFileSync(new URL('../src/durableState.ts', import.meta.url)));
    put('src/tools/history.ts', 'export function workspaceHistory() { throw Error("synthetic history must not run"); }\n');
    put('src/mcp/installedRustActions.ts', 'export function invokeInstalledGoalStatus() { throw Error("synthetic owner must not run"); }\nexport function invokeInstalledWorkHistory() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledGoalPause() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledGoalStop() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledGoalResume() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledGoalUpdate() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkStatus() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkBegin() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkPlan() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkContext() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledProcessWrite() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledProcessStart() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledProcessStop() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkStop() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkCancel() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkFinish() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkResult() { throw Error("synthetic owner must not run"); }\n');
    put('package-lock.json', JSON.stringify({ lockfileVersion: 3, packages: {} }));
    put('bin/rel-ai-mcp.js', '#!/usr/bin/env node\nthrow Error("synthetic CLI must not execute");\n');
    fs.mkdirSync(path.join(rootDir, 'node_modules'));
    // Even this synthetic package must compile the real, dependency-closed WASM modules.
    for (const crate of ['relai-work-history', 'relai-work-history-wasm', 'relai-work-summary',
      'relai-review-presentation', 'relai-review-presentation-wasm', 'relai-review-replay', 'relai-review-replay-wasm',
      'relai-diagnostics-presentation', 'relai-diagnostics-presentation-wasm',
      'relai-exact-replace', 'relai-exact-replace-wasm', 'relai-config-domain', 'relai-ordinary-read', 'relai-read-action', 'relai-read-selection-wasm', 'relai-snapshot', 'relai-process-records', 'relai-process-records-wasm', 'relai-search-ranking-wasm', 'relai-git-status-receipt']) {
      const inputs = ['Cargo.toml', 'Cargo.lock', 'src', ...(crate.endsWith('-wasm') || ['relai-snapshot', 'relai-git-status-receipt'].includes(crate) ? ['build.rs'] : [])];
      for (const input of inputs) fs.cpSync(new URL(`../crates/${crate}/${input}`, import.meta.url),
        path.join(rootDir, 'crates', crate, input), { recursive: true });
    }

    fs.writeFileSync(finalPath, 'existing output');
    await assert.rejects(packLinuxStdioRelease(options), /output already exists/);
    assert.equal(fs.readFileSync(finalPath, 'utf8'), 'existing output');
    fs.unlinkSync(finalPath);

    if (toolchain) {
      // Use only an inert std-only fixture; this does not install or launch the Rust artifact.
      await assert.rejects(packLinuxStdioRelease(options), /Cargo.toml|ENOENT/);
      assert.deepEqual(fs.readdirSync(destination), []);
    }
    for (const binary of ['relai-mcp-read', 'relai-mcp']) {
      put(`crates/${binary}/Cargo.toml`, `[package]\nname = "${binary}"\nversion = "0.0.0"\nedition = "2024"\n`);
      put(`crates/${binary}/Cargo.lock`, `version = 4\n\n[[package]]\nname = "${binary}"\nversion = "0.0.0"\n`);
      put(`crates/${binary}/src/main.rs`, 'fn main() {}\n');
    }
    // Stub only the subprocess result in the existing ordinary producer. The
    // helpers are inert and no real compiler, Wasm build or npm pack runs.
    const stubBin = path.join(temp, 'halted-toolchain');
    fs.mkdirSync(stubBin);
    for (const file of ['rustc', 'cargo']) fs.writeFileSync(path.join(stubBin, file), '', { mode: 0o700 });
    for (const [mode, helperElapsed, tail, message] of [
      ['helper-timeout', 0, [], 'native Cargo timed out (relai-mcp-read; 600s shared budget)'],
      ['canonical-timeout', 128_000, [472_000], 'native Cargo timed out (relai-mcp; 600s shared budget)'],
      ['exhausted', 600_000, [], 'native Cargo budget exhausted before relai-mcp (600s shared budget)'],
      ['canonical-signal', 1_000, [599_000], '(SIGTERM): ']
    ]) {
      let now = 0, staging;
      const calls = [];
      const clock = mock.method(performance, 'now', () => now);
      const child = mock.method(childProcess, 'spawnSync', (file, args, opts) => {
        if (file === path.join(stubBin, 'rustc')) {
          assert.equal(opts.timeout, 15_000);
          now += 77; // The probe does not spend the shared Cargo budget.
          return { status:0, stdout:'release: 1.95.0\nhost: x86_64-unknown-linux-gnu\n' };
        }
        assert.equal(file, path.join(stubBin, 'cargo'));
        const binary = args[args.indexOf('--bin') + 1];
        calls.push([binary, opts.timeout]);
        staging = opts.cwd;
        if (mode === 'canonical-signal' && binary === 'relai-mcp') {
          return { status:null, signal:'SIGTERM', stderr:'' };
        }
        if (mode === 'helper-timeout' || binary === 'relai-mcp') {
          return { error:Object.assign(new Error('private fixture detail'), { code:'ETIMEDOUT' }) };
        }
        const filePath = path.join(args[args.indexOf('--target-dir') + 1], 'x86_64-unknown-linux-gnu/release', binary);
        const bytes = Buffer.alloc(64);
        bytes.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
        bytes.writeUInt16LE(2, 16); bytes.writeUInt16LE(62, 18);
        fs.mkdirSync(path.dirname(filePath), { recursive:true });
        fs.writeFileSync(filePath, bytes);
        now += helperElapsed;
        return { status:0, stdout:'' };
      });
      syncBuiltinESMExports();
      try {
        await assert.rejects(packLinuxStdioRelease({ ...options, nativeReadToolchainBin:stubBin }),
          { message:'Read sidecar build failed' + (mode === 'canonical-signal' ? ' ' : ': ') + message });
        assert.deepEqual(calls, [['relai-mcp-read', 600_000], ...tail.map(ms => ['relai-mcp', ms])]);
        assert.deepEqual(fs.readdirSync(destination), []);
        assert.equal(fs.existsSync(staging), false);
      } finally {
        child.mock.restore();
        clock.mock.restore();
        syncBuiltinESMExports();
      }
    }
    console.log('Shared native Cargo budget and fail-closed output verified without compiling.');
    if (toolchain) {
      const receipt = await packLinuxStdioRelease(options);
      assert.equal(receipt.artifactPath, finalPath);
      assert.equal(receipt.filename, path.basename(finalPath));
      assert.equal(receipt.version, version);
      const bytes = fs.readFileSync(finalPath);
      assert.equal(receipt.size, bytes.length);
      assert.equal(receipt.sha256, createHash('sha256').update(bytes).digest('hex'));
      assert.equal(receipt.nativeRead.platform, 'linux');
      assert.equal(receipt.nativeRead.arch, 'x64');
      assert.match(receipt.nativeRead.sha256, /^[a-f0-9]{64}$/);
      assert.equal(receipt.installedSnapshotOwnership.selected,true);
      assert.equal(receipt.installedProcessListOwnership.selected,true);
      assert.equal(receipt.installedProcessReadOwnership.selected,true);
      assert.equal(receipt.installedProcessWriteOwnership.selected,true);
      assert.equal(receipt.installedProcessStartOwnership.selected,true);
      assert.equal(receipt.installedProcessStopOwnership.selected,true);
      assert.equal(receipt.installedProcessListOwnership.modulePath,'src/mcp/installedProcessListOwnership.js');
      assert.equal(receipt.installedProcessReadOwnership.modulePath,'src/mcp/installedProcessReadOwnership.js');
      assert.equal(receipt.installedProcessWriteOwnership.modulePath,'src/mcp/installedProcessWriteOwnership.js');
      assert.equal(receipt.installedProcessStartOwnership.modulePath,'src/mcp/installedProcessStartOwnership.js');
      assert.equal(receipt.installedProcessStopOwnership.modulePath,'src/mcp/installedProcessStopOwnership.js');
      assert.equal(receipt.installedReplayOwnership.selected,true);
      assert.equal(receipt.installedReplayOwnership.modulePath,'src/mcp/installedReplayOwnership.js');
      assert.equal(receipt.installedGoalStatusOwnership.selected,true);
      assert.equal(receipt.installedGoalPauseOwnership.selected,true);
      assert.equal(receipt.installedGoalStopOwnership.selected,true);
      assert.equal(receipt.installedGoalResumeOwnership.selected,true);
      assert.equal(receipt.installedGoalUpdateOwnership.selected,true);
      assert.equal(receipt.installedGoalStatusOwnership.modulePath,'src/mcp/installedGoalStatusOwnership.js');
      assert.equal(receipt.installedGoalPauseOwnership.modulePath,'src/mcp/installedGoalPauseOwnership.js');
      assert.equal(receipt.installedGoalStopOwnership.modulePath,'src/mcp/installedGoalStopOwnership.js');
      assert.equal(receipt.installedGoalResumeOwnership.modulePath,'src/mcp/installedGoalResumeOwnership.js');
      assert.equal(receipt.installedGoalUpdateOwnership.modulePath,'src/mcp/installedGoalUpdateOwnership.js');
      assert.equal(receipt.installedWorkResultOwnership.selected,true);
      assert.equal(receipt.installedWorkStatusOwnership.selected,true);
      assert.equal(receipt.installedWorkBeginOwnership.selected,true);
      assert.equal(receipt.installedWorkPlanOwnership.selected,true);
      assert.equal(receipt.installedWorkContextOwnership.selected,true);
      assert.equal(receipt.installedWorkStopOwnership.selected,true);
      assert.equal(receipt.installedWorkCancelOwnership.selected,true);
      assert.equal(receipt.installedWorkFinishOwnership.selected,true);
      assert.equal(receipt.installedWorkResultOwnership.modulePath,'src/mcp/installedWorkResultOwnership.js');
      assert.equal(receipt.installedWorkStatusOwnership.modulePath,'src/mcp/installedWorkStatusOwnership.js');
      assert.equal(receipt.installedWorkBeginOwnership.modulePath,'src/mcp/installedWorkBeginOwnership.js');
      assert.equal(receipt.installedWorkPlanOwnership.modulePath,'src/mcp/installedWorkPlanOwnership.js');
      assert.equal(receipt.installedWorkContextOwnership.modulePath,'src/mcp/installedWorkContextOwnership.js');
      assert.equal(receipt.installedWorkStopOwnership.modulePath,'src/mcp/installedWorkStopOwnership.js');
      assert.equal(receipt.installedWorkCancelOwnership.modulePath,'src/mcp/installedWorkCancelOwnership.js');
      assert.equal(receipt.installedWorkFinishOwnership.modulePath,'src/mcp/installedWorkFinishOwnership.js');
      assert.equal(receipt.installedWorkHistoryOwnership.selected,true);
      assert.equal(receipt.installedWorkHistoryOwnership.modulePath,'src/mcp/installedWorkHistoryOwnership.js');
      assert.equal(receipt.installedSearchOwnership.selected,true);
      assert.equal(receipt.installedSearchOwnership.modulePath,'src/mcp/installedSearchOwnership.js');
      assert.equal(receipt.installedExecOwnership.selected,true);
      assert.equal(receipt.installedExecOwnership.modulePath,'src/bridge/execOwner.js');
      assert.equal(receipt.nativeAction.binary, 'relai-mcp');
      assert.equal(receipt.nativeAction.protocol, 2);
      assert.match(receipt.nativeAction.sha256, /^[a-f0-9]{64}$/);
      verifyPackedReadSidecar(finalPath, receipt);
      const summaryAdapter = [];
      list({ file: finalPath, sync: true, strict: true,
        filter: entry => entry === 'package/src/nativeOrdinaryRead.js',
        onReadEntry(entry) { entry.on('data', chunk => summaryAdapter.push(chunk)); } });
      const sharedHelper = Buffer.concat(summaryAdapter).toString('utf8');
      assert.match(sharedHelper, /function withPinnedRetainedSource\b/);
      assert.match(sharedHelper, /\bfunction readAdmittedNativeProjectSkill\b/, 'an unselected Read keeps its stock named-skill effect');
      assert.doesNotMatch(sharedHelper, /\b(?:nativeWorkSummaryAvailable|projectNativeWorkSummary|workSummary)\b/);
      assert.deepEqual(fs.readdirSync(destination), [receipt.filename], 'no ordinary or temporary artifact should remain');
      console.log('Linux stdio release synthetic native archive and receipt verified.');
    }
  }
  console.log('Linux stdio release host, arguments and no-overwrite guards verified.');
} finally {
  fs.rmSync(temp, { recursive: true });
}

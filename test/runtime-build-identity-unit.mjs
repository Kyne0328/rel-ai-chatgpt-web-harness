import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import childProcess from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { stageLinuxRuntimeBuildStatus, verifyLinuxRuntimeBuildStatus, stageWindowsRuntimeBuildStatus, verifyWindowsRuntimeBuildStatus,
  WINDOWS_RETIRED_BUILD_PROVENANCE, WINDOWS_RUNTIME_BUILD_IDENTITY, WINDOWS_RUNTIME_BUILD_STATUS_HTTP } from '../scripts/packaged-windows-runtime-build-status.mjs';
import { createRuntimeBuildIdentityReader, assessSourceParity } from '../src/runtimeBuildIdentity.js';
import { assertPackagedRuntimeParity } from '../scripts/packaged-runtime-parity.mjs';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-runtime-identity-'));
const stamp = '2026-10-05T00:02:26.913Z';
const provenance = { schemaVersion: 1, version: '1.1.4', builtAt: stamp,
  sourceRevision: 'a'.repeat(40), sourceFingerprint: 'b'.repeat(64), dirty: true };
try {
  fs.writeFileSync(path.join(root, 'build-provenance.json'), JSON.stringify(provenance));
  let reads = 0;
  const reader = createRuntimeBuildIdentityReader({ packageRoot: root, startedAt: stamp,
    readFile(file) { reads += 1; return fs.readFileSync(file, 'utf8'); } });
  const identity = reader('same-schema-digest');
  assert.equal(identity.buildId, 'b'.repeat(12));
  assert.equal(identity.dirty, true);
  assert.equal(identity.sourceRevision, provenance.sourceRevision);
  assert.equal(identity.startedAt, stamp);
  assert.equal(identity.schemaDigest, 'same-schema-digest');
  assert.equal(identity.state, 'recorded');
  assert.equal(reads, 1);
  fs.writeFileSync(path.join(root, 'build-provenance.json'), JSON.stringify({ ...provenance,
    sourceRevision: 'c'.repeat(40), sourceFingerprint: 'd'.repeat(64), dirty: false }));
  for (let i = 0; i < 100; i += 1) assert.equal(reader('new-on-disk-schema'), identity);
  assert.equal(reads, 1, 'status polling must not re-read provenance or hash the repository');
  assert.equal(identity.sourceFingerprint, provenance.sourceFingerprint, 'a running process retains its launched package identity after an on-disk build changes');
  const restarted = createRuntimeBuildIdentityReader({ packageRoot: root, startedAt: '2026-10-05T01:00:00.000Z' })('same-schema-digest');
  assert.notEqual(restarted.buildId, identity.buildId);
  assert.notEqual(restarted.startedAt, identity.startedAt);
  assert.equal(restarted.sourceRevision, 'c'.repeat(40));
  assert.equal(restarted.dirty, false);
  assert.equal(assessSourceParity(identity).status, 'unknown', 'same release/schema metadata is not proof of current source bytes');
  assert.equal(assessSourceParity(identity, { sourceFingerprint: 'd'.repeat(64) }).status, 'different');
  assert.equal(assessSourceParity(identity, { sourceFingerprint: provenance.sourceFingerprint }).status, 'matches');
  const unavailable = createRuntimeBuildIdentityReader({ packageRoot: path.join(root, 'absent'), startedAt: stamp })('schema');
  assert.equal(unavailable.state, 'unavailable');
  assert.equal(unavailable.buildId, null);
  assert.equal(unavailable.dirty, null, 'missing provenance must not be reported as a clean build');
  assert.equal(assessSourceParity(unavailable, provenance).status, 'unknown');
  console.log('Runtime build provenance is cached per launched process and source parity is separate from release/schema agreement.');

  const source = fileURLToPath(new URL('..', import.meta.url));
  const staged = fs.realpathSync(fs.mkdtempSync(path.join(root, 'windows-resources-')));
  fs.mkdirSync(path.join(staged, 'src'));
  const oldSource = fs.readFileSync(path.join(source, WINDOWS_RETIRED_BUILD_PROVENANCE));
  for (const file of [WINDOWS_RUNTIME_BUILD_IDENTITY, WINDOWS_RUNTIME_BUILD_STATUS_HTTP,
    WINDOWS_RETIRED_BUILD_PROVENANCE, 'src/packageMetadata.js']) {
    fs.copyFileSync(path.join(source, file), path.join(staged, file));
  }
  fs.writeFileSync(path.join(staged, 'package.json'), JSON.stringify({ type:'module', version:provenance.version }));
  fs.writeFileSync(path.join(staged, 'build-provenance.json'), JSON.stringify(provenance));
  stageWindowsRuntimeBuildStatus(staged, source);
  const stagedIdentityFile = path.join(staged, WINDOWS_RUNTIME_BUILD_IDENTITY);
  const { identity:changed, httpEntry } = verifyWindowsRuntimeBuildStatus(staged, source);
  const stagedHttp = path.join(staged, WINDOWS_RUNTIME_BUILD_STATUS_HTTP);
  const originalHttp = fs.readFileSync(path.join(source, WINDOWS_RUNTIME_BUILD_STATUS_HTTP));
  const firstEol = originalHttp.toString('utf8').match(/\r?\n/)[0];
  const preload = "import './runtimeBuildIdentity.js';" + firstEol;
  assert.deepEqual(httpEntry, Buffer.concat([Buffer.from(preload), originalHttp]));
  fs.appendFileSync(stagedHttp, '// changed startup\n');
  assert.throws(() => verifyWindowsRuntimeBuildStatus(staged, source), /Rust projection/);
  fs.writeFileSync(stagedHttp, httpEntry);
  const oldFile = path.join(staged, WINDOWS_RETIRED_BUILD_PROVENANCE);
  assert.deepEqual(changed, fs.readFileSync(stagedIdentityFile));
  assert.equal(fs.existsSync(oldFile), false);
  assert.deepEqual(fs.readFileSync(path.join(source, WINDOWS_RETIRED_BUILD_PROVENANCE)), oldSource);
  fs.writeFileSync(oldFile, oldSource);
  assert.throws(() => verifyWindowsRuntimeBuildStatus(staged, source), /legacy owner/);
  fs.unlinkSync(oldFile);
  fs.appendFileSync(stagedIdentityFile, '// altered\n');
  assert.throws(() => verifyWindowsRuntimeBuildStatus(staged, source), /Rust projection/);
  fs.writeFileSync(stagedIdentityFile, changed);

  function httpStageFixture(stockHttp) {
    const fixture = fs.realpathSync(fs.mkdtempSync(path.join(root, 'windows-entry-')));
    const sourceRoot = path.join(fixture, 'source'), packageRoot = path.join(fixture, 'package');
    for (const side of [sourceRoot, packageRoot]) {
      fs.mkdirSync(path.join(side, 'src'), { recursive:true });
      for (const file of [WINDOWS_RUNTIME_BUILD_IDENTITY, WINDOWS_RETIRED_BUILD_PROVENANCE]) {
        fs.copyFileSync(path.join(source, file), path.join(side, file));
      }
      fs.writeFileSync(path.join(side, WINDOWS_RUNTIME_BUILD_STATUS_HTTP), stockHttp);
    }
    return { sourceRoot, packageRoot };
  }

  const anchor = 'import * as http from "node:http";';
  for (const eol of ['\n', '\r\n']) {
    const stockHttp = Buffer.from(originalHttp.toString('utf8').replace(/\r?\n/g, eol));
    const { sourceRoot, packageRoot } = httpStageFixture(stockHttp);
    stageWindowsRuntimeBuildStatus(packageRoot, sourceRoot);
    assert.deepEqual(verifyWindowsRuntimeBuildStatus(packageRoot, sourceRoot).httpEntry,
      Buffer.concat([Buffer.from("import './runtimeBuildIdentity.js';" + eol), stockHttp]));
  }
  for (const invalid of [
    Buffer.from(originalHttp.toString('utf8').replace(anchor, 'import http from "node:http";')),
    Buffer.concat([originalHttp, Buffer.from('\n' + anchor + '\n')]),
    Buffer.concat([Buffer.from(preload), originalHttp])
  ]) {
    const { sourceRoot, packageRoot } = httpStageFixture(invalid);
    assert.throws(() => stageWindowsRuntimeBuildStatus(packageRoot, sourceRoot), /source contract changed/);
    assert.deepEqual(fs.readFileSync(path.join(packageRoot, WINDOWS_RUNTIME_BUILD_STATUS_HTTP)), invalid);
    assert.deepEqual(fs.readFileSync(path.join(packageRoot, WINDOWS_RETIRED_BUILD_PROVENANCE)), oldSource);
  }

  const linux = httpStageFixture(originalHttp);
  for (const side of [linux.sourceRoot, linux.packageRoot]) {
    fs.copyFileSync(path.join(staged, 'src', 'packageMetadata.js'), path.join(side, 'src', 'packageMetadata.js'));
  }
  fs.copyFileSync(path.join(staged, 'package.json'), path.join(linux.packageRoot, 'package.json'));
  fs.copyFileSync(path.join(staged, 'build-provenance.json'), path.join(linux.packageRoot, 'build-provenance.json'));
  stageLinuxRuntimeBuildStatus(linux.packageRoot, linux.sourceRoot);
  const parity = { platform:'linux', linuxRuntimeBuildStatus:true, sourceRoot:linux.sourceRoot, resourcesRoot:linux.packageRoot,
    rootPackage:{ files:['src/'] }, electronPackage:{ build:{ extraResources:[{ from:'../src', to:'src', filter:['**/*'] }] } } };
  assert.deepEqual(assertPackagedRuntimeParity(parity), [{ root:'src', files:3 }]);
  assert.throws(() => assertPackagedRuntimeParity({ ...parity, platform:'darwin' }), /exact Linux source/);
  const linuxOwner = path.join(linux.packageRoot, WINDOWS_RUNTIME_BUILD_IDENTITY);
  const retired = path.join(linux.packageRoot, WINDOWS_RETIRED_BUILD_PROVENANCE);
  assert.deepEqual(verifyLinuxRuntimeBuildStatus(linux.packageRoot, linux.sourceRoot).httpEntry, httpEntry);
  assert.throws(() => verifyWindowsRuntimeBuildStatus(linux.packageRoot, linux.sourceRoot), /Rust projection/);
  assert.equal(fs.existsSync(retired), false);
  fs.writeFileSync(retired, oldSource);
  assert.throws(() => verifyLinuxRuntimeBuildStatus(linux.packageRoot, linux.sourceRoot), /legacy owner/);
  fs.unlinkSync(retired);

  // Execute the generated production module with the process boundary mocked.
  // The real Windows package test exercises the same module and exact PE.
  const actualExec = childProcess.execFile;
  let calls = 0;
  let closedInputs = 0;
  const native = {
    state:'recorded', version:provenance.version, buildId:'c'.repeat(12), builtAt:stamp,
    sourceRevision:'d'.repeat(40), sourceFingerprint:'c'.repeat(64), sourceDirty:false
  };
  let command;
  let started;
  let completeChild;
  async function beforeNativeClose(url) {
    const called = new Promise(resolve => { started = resolve; });
    let settled = false;
    const importing = import(url).finally(() => { settled = true; });
    await Promise.race([called, importing.then(() => {
      throw new Error('Packaged module skipped the native startup read.');
    })]);
    // The utility loop can proceed while the native child is outstanding, but
    // the listener's existing ESM await must not get a placeholder owner.
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(settled, false);
    return { importing };
  }
  try {
    childProcess.execFile = (...args) => {
      calls++;
      command = args.slice(0, 3);
      completeChild = args[3];
      started();
      return { stdin:{ on() {}, end() { closedInputs++; } } };
    };
    syncBuiltinESMExports();
    const stagedURL = pathToFileURL(stagedIdentityFile);
    const testEntry = path.join(staged, 'src', 'startup-evaluation.mjs');
    fs.writeFileSync(testEntry, httpEntry.toString('utf8').split('\n', 1)[0] + '\nexport const ready = true;');
    const positive = await beforeNativeClose(pathToFileURL(testEntry).href);
    completeChild(null, JSON.stringify(native), '');
    assert.ok((await positive.importing).ready);
    const owner = await import(stagedURL.href);
    assert.deepEqual(command.slice(0, 2), [
      path.join(staged, 'bin', 'relai-native', 'desktop-backend', 'relai-mcp.exe'), ['--desktop-build-status']
    ]);
    assert.equal(path.resolve(command[2].cwd), staged);
    assert.equal(command[2].shell, false);
    assert.equal(command[2].timeout, 4000);
    assert.equal(command[2].killSignal, 'SIGKILL');
    assert.equal(closedInputs, 1);
    const nativeIdentity = owner.runtimeBuildIdentity('schema');
    assert.equal(nativeIdentity.buildId, native.buildId);
    assert.equal(nativeIdentity.dirty, false);
    assert.equal(nativeIdentity.sourceRevision, native.sourceRevision);
    assert.equal(nativeIdentity.provenanceSchemaVersion, 1);
    assert.equal(owner.runtimeBuildIdentity('changed'), nativeIdentity);
    assert.equal(calls, 1);
    const negative = await beforeNativeClose(stagedURL.href + '?withheld');
    completeChild(Object.assign(new Error('Synthetic deadline'), { killed:true, signal:'SIGKILL' }),
      JSON.stringify(native), '');
    const withoutOwner = await negative.importing;
    assert.equal(withoutOwner.runtimeBuildIdentity('schema').state, 'unavailable');
    assert.equal(withoutOwner.runtimeBuildIdentity('schema').sourceFingerprint, null);
    assert.equal(calls, 2, 'a valid old provenance document must not cause another attempt or fallback');
    assert.equal(closedInputs, 2);

    const linuxURL = pathToFileURL(linuxOwner).href;
    const linuxPositive = await beforeNativeClose(linuxURL);
    assert.deepEqual(command.slice(0, 2), [
      path.join(linux.packageRoot, 'bin', 'relai-native', 'desktop-backend', 'relai-mcp'),
      ['--desktop-window-session', 'build-status']
    ]);
    assert.equal(path.resolve(command[2].cwd), linux.packageRoot);
    assert.deepEqual(command[2].env, {});
    assert.equal(command[2].shell, false);
    assert.equal(command[2].timeout, 4000);
    completeChild(null, JSON.stringify(native), '');
    const linuxBuild = (await linuxPositive.importing).runtimeBuildIdentity('schema');
    assert.deepEqual(linuxBuild, { ...nativeIdentity, startedAt:linuxBuild.startedAt });
    assert.equal(calls, 3);
    assert.equal(closedInputs, 3);
    const linuxNegative = await beforeNativeClose(linuxURL + '?withheld');
    completeChild(Object.assign(new Error('Synthetic owner unavailable'), { code:'ENOENT' }), '', '');
    assert.equal((await linuxNegative.importing).runtimeBuildIdentity('schema').state, 'unavailable');
    assert.equal(calls, 4, 'Linux must not fall back to the receipt even when the document remains available');
    assert.equal(closedInputs, 4);

  } finally {
    childProcess.execFile = actualExec;
    syncBuiltinESMExports();
  }
  console.log('Windows and Linux staging retire the Node provenance reader and preserve the cached fixed Rust projection.');
} finally {
  fs.rmSync(root, { recursive: true, force: true });
}

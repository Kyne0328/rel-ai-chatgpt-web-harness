import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { gzipSync } from 'node:zlib';
import { resolveCurrentUnpacked } from '../scripts/current-unpacked.mjs';
import { releaseArtifactNames } from '../scripts/release-artifacts.mjs';
import { electronPlatformSpec, normalizeElectronArch, normalizeElectronPlatform } from '../scripts/electron-platform.mjs';

assert.equal(normalizeElectronPlatform('windows'), 'win32');
assert.equal(normalizeElectronPlatform('WIN32'), 'win32');
assert.equal(normalizeElectronPlatform('linux'), 'linux');
assert.equal(normalizeElectronPlatform('darwin'), 'darwin');
assert.equal(normalizeElectronPlatform('macOS'), 'darwin');
assert.equal(normalizeElectronArch('amd64'), 'x64');
assert.equal(normalizeElectronArch('arm64'), 'arm64');
assert.throws(() => normalizeElectronPlatform('freebsd'), /Unsupported Electron target platform/);
assert.throws(() => normalizeElectronArch('ia32'), /Unsupported Electron target architecture/);

assert.deepEqual(electronPlatformSpec('win32'), {
  platform: 'win32',
  builderFlag: '--win',
  unpackedDirectory: 'win-unpacked',
  executableName: 'Rel.AI MCP.exe',
  resourcesDirectory: 'resources',
  tunnelClientDirectory: 'win32',
  tunnelClientFile: 'tunnel-client.exe',
  markerName: 'current-unpacked.json'
});
assert.deepEqual(electronPlatformSpec('linux'), {
  platform: 'linux',
  builderFlag: '--linux',
  unpackedDirectory: 'linux-unpacked',
  executableName: 'rel-ai-mcp',
  resourcesDirectory: 'resources',
  tunnelClientDirectory: 'linux',
  tunnelClientFile: 'tunnel-client',
  markerName: 'current-unpacked-linux.json'
});
assert.deepEqual(electronPlatformSpec('darwin', 'x64'), {
  platform: 'darwin',
  builderFlag: '--mac',
  unpackedDirectory: 'mac',
  executableName: 'Rel.AI MCP.app/Contents/MacOS/Rel.AI MCP',
  resourcesDirectory: 'Rel.AI MCP.app/Contents/Resources',
  tunnelClientDirectory: 'darwin',
  tunnelClientFile: 'tunnel-client',
  markerName: 'current-unpacked-mac-x64.json'
});
assert.equal(electronPlatformSpec('darwin', 'arm64').unpackedDirectory, 'mac-arm64');
assert.equal(electronPlatformSpec('darwin', 'arm64').markerName, 'current-unpacked-mac-arm64.json');

console.log('Electron platform contract tests passed.');

// Reuse the same command and executable with inert fixture bytes. No installer
// or updater is run. The destination is always the current project's dist.
export function verifyWindowsDistOwner(owner, root) {
  const stage = path.join(root, 'staged Ω');
  const dist = path.join(root, 'dist');
  fs.mkdirSync(stage);
  fs.mkdirSync(dist);
  const version = '2.4.6';
  const names = releaseArtifactNames(version);
  const files = [names.installer, names.blockmap, names.portable, names.metadata];
  const run = (directory = stage, ...extra) => {
    const result = spawnSync(owner, [directory, version, '--windows-dist', ...extra],
      { cwd: root, windowsHide: true, encoding: 'utf8', timeout: 10000 });
    assert.ifError(result.error);
    assert.equal(result.signal, null);
    return result;
  };
  const expected = 'RELAI_WINDOWS_DIST=rust files=4 metadata-last=true version=' + version;
  const assertDist = value => {
    assert.deepEqual(fs.readdirSync(dist).sort(), [...files, 'unrelated'].sort());
    for (const name of files) assert.equal(fs.readFileSync(path.join(dist, name), 'utf8'), value + name);
    assert.equal(fs.readFileSync(path.join(dist, 'unrelated'), 'utf8'), 'untouched');
  };
  const refused = result => {
    assert.equal(result.status, 1, result.stderr);
    assert.doesNotMatch(result.stdout, /RELAI_WINDOWS_DIST=/);
    assertDist('old:');
  };
  fs.writeFileSync(path.join(dist, 'unrelated'), 'untouched');
  fs.writeFileSync(path.join(stage, 'builder-debug.yml'), 'not a release file');
  for (const name of files) {
    fs.writeFileSync(path.join(stage, name), 'new:' + name);
    fs.writeFileSync(path.join(dist, name), 'old:' + name);
  }
  refused(run(stage, path.join(root, 'alternate')));
  refused(run(dist));
  const alias = path.join(root, 'alias');
  for (const directory of [dist, stage]) {
    // Invalid final slot or source must fail before changing the first file.
    fs.linkSync(path.join(directory, names.metadata), alias);
    refused(run());
    assert.equal(fs.readFileSync(alias, 'utf8'), (directory === dist ? 'old:' : 'new:') + names.metadata);
    fs.unlinkSync(alias);
  }
  if (process.platform === 'win32') {
    const slot = path.join(dist, names.metadata);
    fs.chmodSync(slot, 0o444);
    try { refused(run()); } finally { fs.chmodSync(slot, 0o644); }
    // Node's ordinary opens share delete. Use a real Windows read handle
    // which allows a reader but bars replacement of this final output.
    const locked = spawnSync('pwsh', ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command', `
      $ErrorActionPreference = 'Stop'
      $PSNativeCommandUseErrorActionPreference = $false
      $file = [IO.File]::Open($env:RELAI_DIST_SLOT, 'Open', 'Read', 'Read')
      try {
        & $env:RELAI_DIST_OWNER $env:RELAI_DIST_STAGE $env:RELAI_DIST_VERSION '--windows-dist'
        $code = $LASTEXITCODE
        Write-Output "locked destination exit=$code"
        exit $code
      } finally { $file.Dispose() }
    `], {
      cwd: root, windowsHide: true, encoding: 'utf8', timeout: 30000,
      env: { ...process.env, RELAI_DIST_OWNER: owner, RELAI_DIST_SLOT: slot,
        RELAI_DIST_STAGE: stage, RELAI_DIST_VERSION: version }
    });
    assert.ifError(locked.error);
    assert.match(locked.stdout, /locked destination exit=1/, locked.stderr);
    refused(locked);
  }
  const metadata = path.join(stage, names.metadata);
  fs.truncateSync(metadata);
  refused(run());
  fs.writeFileSync(metadata, 'new:' + names.metadata);
  fs.unlinkSync(path.join(dist, names.portable)); // test a fresh slot alongside replacements
  for (const value of ['new:', 'again:']) {
    for (const name of files) fs.writeFileSync(path.join(stage, name), value + name);
    const result = run();
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim(), expected);
    assertDist(value);
    for (const name of files) {
      assert.equal(fs.lstatSync(path.join(dist, name)).nlink, 1);
      assert.equal(fs.readFileSync(path.join(stage, name), 'utf8'), value + name);
    }
  }
  console.log('RELAI_WINDOWS_DIST_GUARDS=canonical repeated prior-preserved no-links metadata-last');
  verifyCurrentUnpackedOwner(owner, root);
}

function verifyCurrentUnpackedOwner(owner, root) {
  // Inert bytes only. The old Node copy is an oracle in this test, not a
  // fallback in packaging. In particular, a junction is not a symlink.
  const project = path.join(root, 'current');
  const stage = path.join(project, 'stage Ω');
  const app = path.join(stage, 'win-unpacked');
  const dist = path.join(project, 'dist');
  const record = path.join(dist, 'current-unpacked.json');
  const preferred = path.join(dist, 'win-unpacked');
  const fallback = 'win32-2026-12-14T05-23-12-123Z-42';
  const updater = path.join(app, 'resources', 'app-update.yml');
  fs.mkdirSync(dist, { recursive: true });
  fs.mkdirSync(path.join(app, 'resources', 'empty Ω'), { recursive: true });
  fs.writeFileSync(path.join(app, 'Rel.AI MCP.exe'), 'fixture');
  fs.writeFileSync(path.join(app, 'resources', 'empty'), '');
  fs.writeFileSync(updater, 'inert config');
  const data = path.join(app, 'fixture Ω');
  fs.writeFileSync(data, Buffer.from([0, 0xff, 0x40]));
  fs.linkSync(data, path.join(app, 'hardlink'));
  fs.symlinkSync(path.basename(data), path.join(app, 'file link'), 'file');
  fs.symlinkSync(path.join(app, 'resources'), path.join(app, 'directory link'), 'dir');
  if (process.platform === 'win32') {
    fs.symlinkSync(path.join(app, 'resources'), path.join(app, 'junction'), 'junction');
  }
  const oracle = path.join(project, 'reference');
  fs.cpSync(app, oracle, { recursive: true, force: true, verbatimSymlinks: false });
  function compare(expected, actual) {
    const source = fs.lstatSync(expected);
    const copied = fs.lstatSync(actual);
    assert.equal(copied.isSymbolicLink(), source.isSymbolicLink(), actual);
    if (source.isSymbolicLink()) {
      assert.equal(fs.readlinkSync(actual), fs.readlinkSync(expected));
    } else if (source.isDirectory()) {
      assert.deepEqual(fs.readdirSync(actual).sort(), fs.readdirSync(expected).sort());
      for (const name of fs.readdirSync(expected)) compare(path.join(expected, name), path.join(actual, name));
    } else {
      assert.ok(copied.isFile());
      assert.equal(copied.nlink, 1);
      assert.deepEqual(fs.readFileSync(actual), fs.readFileSync(expected));
    }
  }
  function run(slot, ...extra) {
    const result = spawnSync(owner, ['--windows-current-unpacked', stage, slot, ...extra],
      { cwd: project, windowsHide: true, encoding: 'utf8', timeout: 10000 });
    assert.ifError(result.error);
    assert.equal(result.signal, null);
    return result;
  }
  function published(slot, relativePath) {
    const result = run(slot);
    assert.equal(result.status, 0, result.stderr);
    const first = slot === 'win-unpacked';
    assert.equal(result.stdout.trim(), 'RELAI_WINDOWS_CURRENT_UNPACKED=rust preferred=' + first + ' marker=2');
    const destination = path.join(dist, relativePath);
    compare(oracle, destination);
    const raw = fs.readFileSync(record, 'utf8');
    const { generatedAt } = JSON.parse(raw);
    assert.equal(raw, JSON.stringify({
      schemaVersion: 2, generatedAt: new Date(generatedAt).toISOString(), platform: 'win32',
      relativePath, preferredPathAvailable: first
    }, null, 2) + '\n');
    assert.equal(resolveCurrentUnpacked(project, { platform: 'win32' }), destination);
    return raw;
  }
  const previous = published('win-unpacked', 'win-unpacked');
  function refused(...args) {
    const result = run(...args);
    assert.equal(result.status, 1, result.stderr);
    assert.doesNotMatch(result.stdout, /RELAI_WINDOWS_CURRENT_UNPACKED=/);
    assert.equal(fs.readFileSync(record, 'utf8'), previous);
    compare(oracle, preferred);
  }
  refused('win-unpacked');
  refused('../outside');
  refused(fallback, 'extra');
  const alias = path.join(project, 'marker-alias');
  fs.linkSync(record, alias);
  refused(fallback);
  fs.unlinkSync(alias);
  fs.unlinkSync(updater);
  refused(fallback);
  fs.writeFileSync(updater, 'inert config');
  const link = path.join(app, 'invalid');
  for (const [index, value] of [record, path.join(app, 'missing')].entries()) {
    fs.symlinkSync(value, link, 'file');
    refused(fallback + index);
    fs.unlinkSync(link);
  }
  published(fallback, 'unpacked-builds/' + fallback);
  compare(oracle, preferred);
  console.log('RELAI_WINDOWS_CURRENT_GUARDS=preferred fallback links marker-last prior-preserved');
}

// Stage inert builder outputs while both child handles are still live. Even
// successful children cannot hand off a partial set or replace an existing feed.
function stageArchiveOutputs(stage, targets, version, outcome) {
  const names = releaseArtifactNames(version);
  const nsis = path.join(targets, 'nsis-output');
  const portable = path.join(targets, 'portable-output');
  const metadata = path.join(nsis, names.metadata);
  fs.mkdirSync(nsis);
  fs.mkdirSync(portable);
  const setup = Buffer.alloc(512);
  setup.write('MZ'); setup.writeUInt32LE(128, 60); setup.write('PE', 128); setup.writeUInt16LE(0x014c, 132);
  // BLAKE2b-144 of the fixed 512-byte PE above, independent of the verifier.
  const checksum = 'j5DDDtz1mjlBnVq0vy0Vajzf';
  const size = outcome === 'bad-map' ? setup.length - 1 : setup.length;
  fs.writeFileSync(path.join(nsis, names.installer), setup);
  fs.writeFileSync(path.join(nsis, names.blockmap), gzipSync(JSON.stringify({ version: '2', files: [
    { name: 'file', offset: 0, sizes: [size], checksums: [checksum] }
  ] })));
  if (outcome !== 'missing-portable') fs.writeFileSync(path.join(portable, names.portable), 'inert portable');
  if (outcome === 'occupied-feed') fs.writeFileSync(metadata, 'do not replace');
  const staged = () => fs.readdirSync(stage, { withFileTypes: true }).filter(entry => entry.isFile()).map(entry => entry.name).sort();
  assert.deepEqual(staged(), []);
  return stdout => {
    const complete = outcome === 'success';
    assert.equal(stdout.includes('RELAI_WINDOWS_UPDATER_FEED=rust version=' + version + ' nsis=true'), complete);
    assert.equal(stdout.includes('RELAI_WINDOWS_COLLECTION=rust files=4 version=' + version), complete);
    if (complete) {
      const files = [names.installer, names.blockmap, names.portable, names.metadata];
      assert.deepEqual(staged(), files.sort());
      for (const name of files) assert.deepEqual(fs.readFileSync(path.join(stage, name)),
        fs.readFileSync(path.join(name === names.portable ? portable : nsis, name)));
    } else {
      assert.deepEqual(staged(), []);
      if (outcome !== 'missing-portable') {
        if (outcome === 'occupied-feed') assert.equal(fs.readFileSync(metadata, 'utf8'), 'do not replace');
        else assert.equal(fs.existsSync(metadata), false);
        return;
      }
    }
    // A missing portable must fail collection after the private feed was
    // generated, without exposing even one file in the assembled stage.
    const feed = fs.readFileSync(metadata, 'utf8');
    assert.ok(feed.startsWith('version: ' + version + '\n'));
    assert.ok(feed.includes('path: ' + names.installer + '\nsha512: ' + createHash('sha512').update(setup).digest('base64') + '\n'));
  };
}

// Stock CI passes the same Rust binary which just staged the real app and
// built both archives. Exercise its normal child handles with inert builders; there
// is no test mode, alternate executable or alternate builder flag in Rust.
async function verifyArchiveOwner(owner) {
  assert.equal(process.platform, 'win32');
  assert.equal(path.basename(owner), 'relai-appimage-feed.exe');
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'relai archive Ω-')));
  const extra = ['--config.extraMetadata.test=two words', 'tab\there', 'tail \\', 'x\\"y', '', '日本語'];
  const controller = String.raw`
    const fs = require('node:fs');
    const { spawnSync } = require('node:child_process');
    const [owner, flag, stage, cli, version, ...extras] = process.argv.slice(1);
    const prefix = flag === '--windows-archives' ? [flag, version] : [flag];
    const result = spawnSync(owner, [...prefix, stage, process.execPath, cli, ...extras],
      { stdio: 'inherit', windowsHide: true });
    if (result.error || result.signal) process.exit(91);
    for (const target of ['nsis', 'portable', 'staging']) {
      if (!fs.existsSync(target)) continue;
      try { process.kill(JSON.parse(fs.readFileSync(target, 'utf8')).pid, 0); process.exit(92); }
      catch (error) { if (error.code !== 'ESRCH') throw error; }
    }
    console.log('Builders drained, owner status=' + result.status);
    process.exitCode = result.status;
  `;
  const builder = String.raw`
    const fs = require('node:fs');
    const target = process.argv[3] === '--dir' ? 'staging' : process.argv[3];
    if (!['nsis', 'portable', 'staging'].includes(target)) process.exit(93);
    if (target !== 'portable') {
      const input = Buffer.alloc(1);
      if (fs.readSync(0, input, 0, 1, null) !== 1 || input[0] !== 120) process.exit(94);
    }
    fs.writeSync(1, target + ' stdout\n');
    fs.writeSync(2, target + ' stderr\n');
    fs.writeFileSync(target + '.tmp', JSON.stringify({
      argv: process.argv, cwd: process.cwd(), pid: process.pid, parent: process.ppid,
      platform: process.env.REL_AI_TARGET_PLATFORM, level: process.env.ELECTRON_BUILDER_COMPRESSION_LEVEL,
      buildTarget: process.env.REL_AI_WINDOWS_BUILD_TARGET, provenance: process.env.REL_AI_BUILD_PROVENANCE
    }));
    fs.renameSync(target + '.tmp', target);
    setInterval(() => {
      if (fs.existsSync('fail-' + target)) process.exit(7);
      if (fs.existsSync('release')) process.exit(0);
    }, 20);
    setTimeout(() => process.exit(95), 45000);
  `;
  function gone(pid) {
    try { process.kill(pid, 0); return false; } catch (error) {
      if (error.code !== 'ESRCH') throw error;
      return true;
    }
  }
  try {
    // This is the ordinary archive owner, not the fresh private backend
    // bootstrap. Neither a substituted build argument nor an arbitrary cwd
    // may launch Cargo or write a desktop backend here.
    for (const extra of [[], ['--features', 'other'], ['--manifest-path', 'other']]) {
      const denied = spawnSync(owner, ['--windows-build-desktop-backend', ...extra], {
        cwd: root, windowsHide: true, encoding: 'utf8', timeout: 10000
      });
      assert.ifError(denied.error);
      assert.equal(denied.status, 1);
      assert.match(denied.stderr, extra.length ? /build accepts no arguments/ : /private Windows backend build slot/);
      assert.deepEqual(fs.readdirSync(root), []);
    }
    console.log('RELAI_WINDOWS_DESKTOP_BUILD_GUARDS=fixed-context no-arguments');
    const version = '2.4.6';
    const cases = [
      ...['success', 'fail-nsis', 'fail-portable', 'parent-loss', 'bad-map', 'missing-portable', 'occupied-feed']
        .map(outcome => ['archives', outcome]),
      ...['release', 'unpacked'].flatMap(mode =>
        ['success', 'fail-staging', 'parent-loss'].map(outcome => [mode, outcome]))
    ];
    for (const [mode, outcome] of cases) {
      const staging = mode !== 'archives';
      const flag = staging ? '--windows-' + mode + '-stage' : '--windows-archives';
      const names = staging ? ['staging'] : ['nsis', 'portable'];
      const phase = path.join(root, mode, outcome);
      const electron = path.join(phase, 'electron');
      const cli = path.join(electron, 'node_modules', 'electron-builder', 'cli.js');
      const stage = path.join(phase, 'release');
      const targets = path.join(stage, '.artifact-targets');
      const inputs = [path.join(stage, 'win-unpacked'), path.join(targets, 'portable-win-unpacked')];
      fs.mkdirSync(path.dirname(cli), { recursive: true });
      fs.writeFileSync(cli, builder);
      const buildTarget = mode === 'unpacked' ? stage : path.join(targets, 'feed-target');
      const env = { ...process.env, REL_AI_TARGET_PLATFORM: 'win32',
        ELECTRON_BUILDER_COMPRESSION_LEVEL: staging ? 'unchanged' : '5' };
      if (staging) {
        fs.mkdirSync(buildTarget, { recursive: true });
        env.REL_AI_WINDOWS_BUILD_TARGET = buildTarget;
        env.REL_AI_BUILD_PROVENANCE = 'source measurement';
        if (outcome === 'success') {
          const deny = (extra, target, reason) => {
            const result = spawnSync(owner, [flag, stage, process.execPath, cli, ...extra], {
              cwd: electron, windowsHide: true, encoding: 'utf8', timeout: 10000,
              env: { ...env, REL_AI_WINDOWS_BUILD_TARGET: target }
            });
            assert.equal(result.status, 1, result.error?.message);
            assert.match(result.stderr, reason);
            assert.equal(fs.existsSync(path.join(electron, 'staging')), false);
          };
          for (const arg of ['--publish=always', '-p', '--config.directories.output=other',
            '--config.npmRebuild=true', '--prepackaged=untrusted']) {
            deny([arg], buildTarget, /reserved Windows builder argument/);
          }
          deny([], path.join(phase, 'other'), /staging and provenance targets differ/);
        }
      } else {
        for (const dir of inputs) fs.mkdirSync(path.join(dir, 'resources'), { recursive: true });
        fs.writeFileSync(path.join(inputs[0], 'resources', 'app-update.yml'), 'fixture');
      }
      const host = spawn(process.execPath, ['-e', controller, owner, flag, stage, cli, version, ...extra], {
        cwd: electron, windowsHide: true, stdio: 'pipe', env
      });
      const closed = once(host, 'close');
      let stdout = '', stderr = '';
      host.stdout.on('data', chunk => { stdout += chunk; });
      host.stderr.on('data', chunk => { stderr += chunk; });
      host.stdin.end('x');
      try {
        const files = names.map(target => path.join(electron, target));
        const deadline = Date.now() + 30000;
        while (host.exitCode == null && !files.every(file => fs.existsSync(file)) && Date.now() < deadline) {
          await delay(25);
        }
        assert.ok(files.every(file => fs.existsSync(file)), 'all builders must start before release: ' + stderr);
        const workers = files.map(file => JSON.parse(fs.readFileSync(file, 'utf8')));
        const parent = workers[0].parent;
        assert.notEqual(parent, host.pid);
        assert.equal(new Set(workers.map(worker => worker.pid)).size, names.length);
        for (const [i, target] of names.entries()) {
          const { pid, cwd, argv, platform, level } = workers[i];
          assert.equal(workers[i].parent, parent);
          assert.ok(!gone(pid));
          assert.equal(cwd, electron);
          assert.deepEqual([platform, level], ['win32', staging ? 'unchanged' : '5']);
          if (staging) {
            assert.equal(workers[i].buildTarget, buildTarget);
            assert.equal(workers[i].provenance, 'source measurement');
            const output = mode === 'release' ? stage : '../dist/build-check';
            assert.deepEqual(argv, [process.execPath, cli, '--win', '--dir', '--config.npmRebuild=false',
              '--config.directories.output=' + output, '--publish', 'never', ...extra]);
          } else {
            assert.deepEqual(argv, [process.execPath, cli, '--win', target, '--prepackaged', inputs[i],
              '--config.directories.output=' + path.join(targets, target + '-output'), '--publish', 'never', ...extra]);
          }
        }
        const checkHandoff = staging ? null : stageArchiveOutputs(stage, targets, version, outcome);
        if (outcome === 'parent-loss') assert.ok(host.kill());
        else fs.writeFileSync(path.join(electron, outcome.startsWith('fail-') ? outcome : 'release'), '');
        const limit = Date.now() + 10000;
        const result = await Promise.race([closed, delay(10000, null, { ref: false })]);
        assert.ok(result, 'Windows builders did not drain');
        const [code] = result;
        assert.equal(code === 0, outcome === 'success', stderr);
        const marker = staging ? 'RELAI_WINDOWS_UNPACKED_STAGE=rust mode=' + mode
          : 'RELAI_WINDOWS_ARCHIVE_BUILDS=rust nsis=true portable=true';
        assert.equal(stdout.includes(marker), outcome === 'success');
        for (const target of names) {
          assert.ok(stdout.includes(target + ' stdout') && stderr.includes(target + ' stderr'));
        }
        checkHandoff?.(stdout);
        if (outcome !== 'parent-loss') {
          assert.ok(stdout.includes('Builders drained, owner status=' + (outcome === 'success' ? '0' : '1')));
          if (outcome.startsWith('fail-')) assert.ok(stderr.includes('failed with exit code 7'));
          if (outcome === 'bad-map') assert.match(stderr, /block map does not describe the complete artifact/);
        }
        const pids = [...workers.map(worker => worker.pid), parent];
        while (!pids.every(gone) && Date.now() < limit) await delay(20);
        assert.ok(pids.every(gone), 'no builder or archive owner may survive');
      } finally {
        fs.writeFileSync(path.join(electron, 'release'), '');
        if (host.exitCode == null && host.signalCode == null) host.kill();
        await closed;
      }
    }
    verifyWindowsDistOwner(owner, root);
    console.log('RELAI_WINDOWS_UNPACKED_GUARDS=release unpacked argv stdio provenance reserved failure-drain parent-loss');
    console.log('RELAI_WINDOWS_ARCHIVE_GUARDS=argv stdio parallel failure-drain parent-loss');
    console.log('RELAI_WINDOWS_ARCHIVE_HANDOFF=feed four-files bad-map missing-portable occupied-feed');
  } finally {
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}

if (process.argv[2] === '--verify-windows-archive-owner') await verifyArchiveOwner(process.argv[3]);

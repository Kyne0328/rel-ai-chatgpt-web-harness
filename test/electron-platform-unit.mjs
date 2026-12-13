import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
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

// Stock CI passes the same temporary Rust binary which just built both real
// archives. Exercise its normal child handles with inert builders only; there
// is no test mode, alternate executable or alternate builder flag in Rust.
async function verifyArchiveOwner(owner) {
  assert.equal(process.platform, 'win32');
  assert.equal(path.basename(owner), 'relai-appimage-feed.exe');
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'relai archive Ω-')));
  const extra = ['--config.extraMetadata.test=two words', 'tab\there', 'tail \\', 'x\\"y', '', '日本語'];
  const controller = String.raw`
    const fs = require('node:fs');
    const { spawnSync } = require('node:child_process');
    const [owner, stage, cli, ...extras] = process.argv.slice(1);
    const result = spawnSync(owner, ['--windows-archives', stage, process.execPath, cli, ...extras],
      { stdio: 'inherit', windowsHide: true });
    if (result.error || result.signal) process.exit(91);
    for (const target of ['nsis', 'portable']) {
      if (!fs.existsSync(target)) continue;
      try { process.kill(JSON.parse(fs.readFileSync(target, 'utf8')).pid, 0); process.exit(92); }
      catch (error) { if (error.code !== 'ESRCH') throw error; }
    }
    console.log('Both builders drained, owner status=' + result.status);
    process.exitCode = result.status;
  `;
  const builder = String.raw`
    const fs = require('node:fs');
    const target = process.argv[3];
    if (!['nsis', 'portable'].includes(target)) process.exit(93);
    if (target === 'nsis') {
      const input = Buffer.alloc(1);
      if (fs.readSync(0, input, 0, 1, null) !== 1 || input[0] !== 120) process.exit(94);
    }
    fs.writeSync(1, target + ' stdout\n');
    fs.writeSync(2, target + ' stderr\n');
    fs.writeFileSync(target + '.tmp', JSON.stringify({
      argv: process.argv, cwd: process.cwd(), pid: process.pid, parent: process.ppid,
      platform: process.env.REL_AI_TARGET_PLATFORM, level: process.env.ELECTRON_BUILDER_COMPRESSION_LEVEL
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
    for (const outcome of ['success', 'fail-nsis', 'fail-portable', 'parent-loss']) {
      const phase = path.join(root, outcome);
      const electron = path.join(phase, 'electron');
      const cli = path.join(electron, 'node_modules', 'electron-builder', 'cli.js');
      const stage = path.join(phase, 'release');
      const targets = path.join(stage, '.artifact-targets');
      const inputs = [path.join(stage, 'win-unpacked'), path.join(targets, 'portable-win-unpacked')];
      fs.mkdirSync(path.dirname(cli), { recursive: true });
      fs.writeFileSync(cli, builder);
      for (const dir of inputs) fs.mkdirSync(path.join(dir, 'resources'), { recursive: true });
      fs.writeFileSync(path.join(inputs[0], 'resources', 'app-update.yml'), 'fixture');
      const host = spawn(process.execPath, ['-e', controller, owner, stage, cli, ...extra], {
        cwd: electron, windowsHide: true, stdio: 'pipe',
        env: { ...process.env, REL_AI_TARGET_PLATFORM: 'win32', ELECTRON_BUILDER_COMPRESSION_LEVEL: '5' }
      });
      const closed = once(host, 'close');
      let stdout = '', stderr = '';
      host.stdout.on('data', chunk => { stdout += chunk; });
      host.stderr.on('data', chunk => { stderr += chunk; });
      host.stdin.end('x');
      try {
        const files = ['nsis', 'portable'].map(target => path.join(electron, target));
        const deadline = Date.now() + 30000;
        while (host.exitCode == null && !files.every(file => fs.existsSync(file)) && Date.now() < deadline) {
          await delay(25);
        }
        assert.ok(files.every(file => fs.existsSync(file)), 'both builders must start before release: ' + stderr);
        const [a, b] = files.map(file => JSON.parse(fs.readFileSync(file, 'utf8')));
        assert.equal(a.parent, b.parent);
        assert.notEqual(a.parent, host.pid);
        assert.notEqual(a.pid, b.pid);
        for (const [i, target] of ['nsis', 'portable'].entries()) {
          const { pid, cwd, argv, platform, level } = [a, b][i];
          assert.ok(!gone(pid));
          assert.equal(cwd, electron);
          assert.deepEqual([platform, level], ['win32', '5']);
          assert.deepEqual(argv, [process.execPath, cli, '--win', target, '--prepackaged', inputs[i],
            '--config.directories.output=' + path.join(targets, target + '-output'), '--publish', 'never', ...extra]);
        }
        if (outcome === 'parent-loss') assert.ok(host.kill());
        else fs.writeFileSync(path.join(electron, outcome === 'success' ? 'release' : outcome), '');
        const limit = Date.now() + 10000;
        const result = await Promise.race([closed, delay(10000, null, { ref: false })]);
        assert.ok(result, 'archive builders did not drain');
        const [code] = result;
        assert.equal(code === 0, outcome === 'success', stderr);
        assert.equal(stdout.includes('RELAI_WINDOWS_ARCHIVE_BUILDS=rust nsis=true portable=true'), outcome === 'success');
        for (const target of ['nsis', 'portable']) {
          assert.ok(stdout.includes(target + ' stdout') && stderr.includes(target + ' stderr'));
        }
        if (outcome !== 'parent-loss') {
          assert.ok(stdout.includes('Both builders drained, owner status=' + (outcome === 'success' ? '0' : '1')));
          if (outcome !== 'success') assert.ok(stderr.includes('failed with exit code 7'));
        }
        const pids = [a.pid, b.pid, a.parent];
        while (!pids.every(gone) && Date.now() < limit) await delay(20);
        assert.ok(pids.every(gone), 'no builder or archive owner may survive');
      } finally {
        fs.writeFileSync(path.join(electron, 'release'), '');
        if (host.exitCode == null && host.signalCode == null) host.kill();
        await closed;
      }
    }
    console.log('RELAI_WINDOWS_ARCHIVE_GUARDS=argv stdio parallel failure-drain parent-loss');
  } finally {
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}

if (process.argv[2] === '--verify-windows-archive-owner') await verifyArchiveOwner(process.argv[3]);

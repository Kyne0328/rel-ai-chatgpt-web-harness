import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { runInNewContext } from 'node:vm';
import {
  clearUpdateInstallMarker, clearUpdateInstallMarkerSync, completeUpdateInstallMarker, createUpdateInstallMarker,
  markUpdateInstallPhase, readUpdateInstallMarker, updateInstallLaunchGuard,
  updateCheckTime, updateInstallMarkerPath
} from '../electron/update-install-marker.js';

// The existing package verifier supplies its already-checked resources and
// disposable profile. The standalone source suite builds the same private
// feature into a temporary test payload, never the Linux or macOS package.
export async function verifyUpdateHandoff(resources, profile, loadUpdateState = () => import('../electron/app-updater-state.js')) {
  assert.equal(process.versions.electron, undefined);
  const previous = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
  Object.defineProperty(process, 'resourcesPath', { value:resources, configurable:true });
  const app = { getPath(name) { assert.equal(name, 'userData'); return profile; } };
  const file = updateInstallMarkerPath(app);
  const before = fs.readdirSync(profile);
  const launch = (...argv) => updateInstallLaunchGuard(app, { platform:'win32', packaged:true, argv });
  const seed = value => fs.writeFileSync(file, JSON.stringify(value), { mode:0o600 });
  // Run the real pre-lock preamble after identity selection on a first
  // launch. Only the existing crash directory should create userData.
  const main = fs.readFileSync(new URL('../electron/main.js', import.meta.url), 'utf8');
  const identity = main.indexOf('configureApplicationIdentity(app);');
  const start = main.indexOf('const crashDumpsPath =');
  const end = main.indexOf('async function launchDesktop()');
  assert(identity >= 0 && identity < start && start < end
    && end < main.indexOf('app.requestSingleInstanceLock()'));
  const firstLaunch = ownerPresent => {
    const userData = path.join(profile, 'fresh userData');
    assert(!fs.existsSync(userData));
    const calls = [];
    const boot = () => runInNewContext(main.slice(start, end) + '\nupdateLaunchGuard', {
      app:{
        isPackaged:true,
        getPath(key) { assert.equal(key, 'userData'); return userData; },
        setPath(key, value) {
          calls.push('setPath');
          assert.equal(key, 'crashDumps');
          assert.equal(value, path.join(userData, 'diagnostics', 'crashes'));
        }
      },
      fs:{ mkdirSync(...args) { calls.push('mkdir'); return fs.mkdirSync(...args); } },
      path, process:{ platform:'win32', argv:[] }, protocol:{}, smokeLog() {},
      crashReporter:{ start() { calls.push('crashReporter'); } },
      registerLocalScheme() { calls.push('scheme'); },
      updateInstallLaunchGuard(...args) { calls.push('guard'); return updateInstallLaunchGuard(...args); }
    });
    if (ownerPresent) assert.deepEqual(boot(), { blocked:false, marker:null, reason:'' });
    else assert.throws(boot, /Windows update handoff is unavailable/);
    assert.deepEqual(calls, ['mkdir', 'setPath', 'crashReporter', 'scheme', 'guard']);
    assert.deepEqual(fs.readdirSync(userData, { recursive:true }).sort(),
      ['diagnostics', path.join('diagnostics', 'crashes')]);
    fs.rmSync(userData, { recursive:true });
  };
  try {
    firstLaunch(true);
    assert.equal(readUpdateInstallMarker(app), null);
    assert.deepEqual(launch(), { blocked:false, marker:null, reason:'' });
    const created = await createUpdateInstallMarker(app, { targetVersion:' v1.1.0 ' });
    assert.equal(created.path, path.join(profile, 'update-installing.json'));
    assert.equal(created.targetVersion, '1.1.0');
    assert.equal(created.phase, 'preparing');
    assert.equal(created.sourcePid, process.pid, 'the source is the Electron host, not a short-lived journal writer');
    assert.equal(created.events.preparing, created.startedAt);
    assert.equal(created.startedAt, created.updatedAt);
    assert(Number.isFinite(Date.parse(created.startedAt)));
    const { path:markerPath, ...disk } = created;
    assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')), disk);
    assert.equal(disk.schemaVersion, 2);
    const binary = path.join(resources, 'bin/relai-native/desktop-backend/relai-mcp.exe');
    const direct = input => spawnSync(binary, ['--desktop-update-handoff'], {
      input:JSON.stringify(input), cwd:profile, encoding:'utf8', timeout:15000,
      env:process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {}, windowsHide:true, maxBuffer:16384
    });
    const independent = direct({ op:'read' });
    assert.equal(independent.status, 0);
    assert.equal(independent.stderr, '');
    assert.deepEqual(JSON.parse(independent.stdout), disk);
    assert.equal(direct({ op:'clear', path:'config.json' }).status, 1);
    // Withhold the whole resource root from this test process only. Do not
    // rename, modify or replace any actual package byte.
    Object.defineProperty(process, 'resourcesPath', { value:path.join(profile, 'missing-resources'), configurable:true });
    try {
      firstLaunch(false);
      assert.throws(() => launch(), 'a missing owner must not fall back to a JS launch decision');
      await assert.rejects(createUpdateInstallMarker(app), 'a missing owner must not write through JS');
      assert.deepEqual(JSON.parse(fs.readFileSync(markerPath, 'utf8')), disk);
    } finally {
      Object.defineProperty(process, 'resourcesPath', { value:resources, configurable:true });
    }
    assert.deepEqual(launch(), { blocked:true, marker:created, reason:'update_in_progress' });
    for (const options of [{ platform:'linux', packaged:true }, { platform:'win32', packaged:false }]) {
      assert.equal(updateInstallLaunchGuard(app, { ...options, argv:['--updated'] }).blocked, false);
      assert.deepEqual(readUpdateInstallMarker(app), created, 'non-Windows or unpackaged startup must not consume the marker');
    }

    // Real independent reader while a phase write is outstanding. The native
    // unit below also stops at the exact before-rename point deterministically.
    const pending = markUpdateInstallPhase(app, 'stopping');
    assert.equal(launch().blocked, true);
    const stopping = await pending;
    assert.equal(stopping.phase, 'stopping');
    assert.equal((await markUpdateInstallPhase(app, 'stopping')).events.stopping, stopping.events.stopping);
    const closing = await markUpdateInstallPhase(app, 'closing');
    assert.equal(closing.phase, 'closing');
    assert.equal(launch().blocked, true);
    assert.equal((await markUpdateInstallPhase(app, 'installing')).phase, 'installing');
    const updated = launch('--updated');
    assert.equal(updated.blocked, false);
    assert.equal(updated.reason, 'updated_launch');
    assert.equal(updated.marker.phase, 'starting');
    assert.deepEqual(readUpdateInstallMarker(app), updated.marker);
    assert.equal(launch().blocked, true);
    const seenMarker = fs.readFileSync(file);
    const { phase:previousPhase, startedAt:previousStart, events:previousEvents } = updated.marker;
    const malformed = direct({
      op:'complete', previous:{ phase:previousPhase, startedAt:previousStart, events:previousEvents, clock:1000 }
    });
    assert.equal(malformed.status, 1, 'completion only accepts the prior timing observation');
    assert.deepEqual(fs.readFileSync(file), seenMarker);
    Object.defineProperty(process, 'resourcesPath', { value:path.join(profile, 'missing-resources'), configurable:true });
    try {
      await assert.rejects(completeUpdateInstallMarker(app, updated.marker), /Windows update handoff is unavailable/);
      assert.deepEqual(fs.readFileSync(file), seenMarker, 'the missing Rust owner cannot complete or project elapsed timing in JS');
    } finally {
      Object.defineProperty(process, 'resourcesPath', { value:resources, configurable:true });
    }
    const completed = await completeUpdateInstallMarker(app, updated.marker);
    const complete = readUpdateInstallMarker(app);
    const phases = ['preparing', 'stopping', 'closing', 'installing', 'starting', 'complete'];
    assert.equal(complete.phase, 'complete');
    assert.equal(completed.targetVersion, created.targetVersion);
    for (let i = 0; i < phases.length; i += 1) {
      const phase = phases[i], start = Date.parse(complete.events[phase]);
      assert(Number.isFinite(start), phase);
      const end = Date.parse(complete.events[phases[i + 1] || 'complete']);
      assert.equal(completed.timing[phase + 'Ms'], end - start);
    }
    assert.equal(completed.timing.totalMs, Date.parse(complete.updatedAt) - Date.parse(created.startedAt));
    assert.equal(launch('--updated').reason, 'terminal_complete');
    assert.equal(fs.existsSync(file), false);

    // The owner admitted this observation at Guard; after the marker is gone
    // it can supply elapsed timing but must never recreate the marker.
    // Bracket the call with the same native clock, not V8's separately
    // interpolated Windows Date.now(). The samples use a disposable sibling
    // journal, leaving the marker under test absent throughout.
    const clockProfile = fs.mkdtempSync(path.join(path.dirname(profile), 'relai-handoff-clock-'));
    const clockApp = { getPath(name) { assert.equal(name, 'userData'); return clockProfile; } };
    const sampleNativeClock = async () => {
      const sample = await createUpdateInstallMarker(clockApp, { targetVersion:'1.1.0' });
      const time = Date.parse(sample.startedAt);
      assert(Number.isSafeInteger(time) && time >= 0);
      assert.equal(await clearUpdateInstallMarker(clockApp), true);
      return time;
    };
    try {
      const beforeLost = await sampleNativeClock();
      assert.equal(fs.existsSync(file), false);
      const lost = await completeUpdateInstallMarker(app, updated.marker);
      assert.equal(fs.existsSync(file), false, 'a lost marker stays absent');
      const afterLost = await sampleNativeClock();
      const beganAt = Date.parse(created.startedAt), startingAt = Date.parse(updated.marker.events.starting);
      assert.equal(lost.targetVersion, null);
      assert.equal(lost.timing.completeMs, undefined);
      assert(lost.timing.totalMs >= beforeLost - beganAt && lost.timing.totalMs <= afterLost - beganAt);
      assert.equal(lost.timing.startingMs, lost.timing.totalMs - (startingAt - beganAt));
      for (const phase of phases.slice(0, 4)) assert.equal(lost.timing[phase + 'Ms'], completed.timing[phase + 'Ms']);
      assert.equal(fs.existsSync(file), false);
    } finally {
      fs.rmSync(clockProfile, { recursive:true });
    }

    // A stock v1 marker can outlive its original launcher. The source PID
    // disappears before installer ownership; afterward only the long TTL wins.
    const old = minutes => new Date(Date.now() - minutes * 60_000).toISOString();
    const legacy = { targetVersion:'v1.1.1', sourcePid:2147483647, startedAt:old(1) };
    seed(legacy);
    assert.equal(launch().reason, 'source_process_exited');
    assert.equal(fs.existsSync(file), false);
    seed({ ...legacy, startedAt:old(6) });
    assert.equal(launch().reason, 'stale_marker');
    for (const phase of ['installing', 'starting']) {
      seed({ ...legacy, phase, startedAt:old(10) });
      assert.equal(launch().blocked, true);
      seed({ ...legacy, phase, startedAt:old(61) });
      assert.equal(launch().reason, 'stale_marker');
      assert.equal(fs.existsSync(file), false);
    }
    seed({ ...legacy, startedAt:old(61) });
    assert.equal(launch('--updated').reason, 'updated_launch', 'replacement launch precedes stale checks');
    const failed = await markUpdateInstallPhase(app, 'failed', { message:'  startup\r\n\tfailed  ' });
    assert.equal(failed.message, 'startup failed');
    assert.equal(launch().reason, 'terminal_failed');
    assert.equal(fs.existsSync(file), false);
    fs.writeFileSync(file, '{not-json');
    assert.equal(readUpdateInstallMarker(app), null);
    assert.equal(fs.existsSync(file), false, 'a corrupt marker must fail open after removal');
    assert.equal(await markUpdateInstallPhase(app, 'closing'), null);
    await createUpdateInstallMarker(app, { targetVersion:'1.1.2' });
    assert.equal(clearUpdateInstallMarkerSync(app), true);
    assert.equal(clearUpdateInstallMarkerSync(app), false);
    await createUpdateInstallMarker(app, { targetVersion:'1.1.3' });
    assert.equal(await clearUpdateInstallMarker(app), true);
    assert.equal(await clearUpdateInstallMarker(app), false);
    assert.deepEqual(fs.readdirSync(profile), before, 'no extra state or temporary files');
    await verifyCheckTime(resources, profile, direct, loadUpdateState);
    assert.deepEqual(fs.readdirSync(profile), before, 'check-time persistence did not clean its fixture');
  } finally {
    if (previous) Object.defineProperty(process, 'resourcesPath', previous);
    else delete process.resourcesPath;
  }
}

// Linux has package eligibility and timestamps on its existing private desktop
// interface. Do not install, check a feed or enable the Windows journal.
export async function verifyLinuxUpdateCheck(resources, profile, loadUpdateState) {
  assert.equal(process.platform, 'linux');
  assert.equal(process.versions.electron, undefined);
  const previous = Object.getOwnPropertyDescriptor(process, 'resourcesPath');
  const binary = path.join(resources, 'bin/relai-native/desktop-backend/relai-mcp');
  const args = ['--desktop-window-session', 'update-check'];
  const options = { cwd:profile, env:{}, encoding:'utf8', timeout:15000, maxBuffer:16384 };
  const direct = request => spawnSync(binary, args, { ...options, input:JSON.stringify(request) });
  const before = fs.readdirSync(profile);
  Object.defineProperty(process, 'resourcesPath', { value:resources, configurable:true });
  try {
    for (const request of [{ op:'read' }, { op:'clear' }, { op:'guard', updated:true },
      { op:'create', sourcePid:process.pid, targetVersion:'1.0.0' },
      { op:'saveCheck', lastCheckAt:Number.MAX_SAFE_INTEGER + 1 }]) {
      const rejected = direct(request);
      assert.equal(rejected.status, 1);
      assert.equal(rejected.stdout, '');
      assert.match(rejected.stderr, /Desktop update-check time unavailable/);
    }
    // Use the exact ASAR adapter and already-verified backend, without
    // installing, making a feed request, or reading any real profile.
    const { detectUpdateSupport } = await loadUpdateState();
    const app = { isPackaged:true };
    const detect = env => detectUpdateSupport({ app, platform:'linux', env });
    const appImage = { APPIMAGE:'/inert/Rel.AI-MCP.AppImage' };
    assert.deepEqual(await detect(appImage), { supported:true, reason:'' });
    const request = { op:'checkSupport', appImage:true };
    assert.equal(direct(request).status, 1, 'the profile is not the installed resources directory');
    for (const bad of [{ ...request, path:'package-type' }, { ...request, appImage:'yes' },
      { ...request, lastCheckAt:1 }, { op:'checkSupport' }]) {
      const invalid = spawnSync(binary, args, { ...options, cwd:resources, input:JSON.stringify(bad) });
      assert.equal(invalid.status, 1);
      assert.equal(invalid.stdout, '');
    }
    const withheld = path.join(profile, 'withheld-support-owner');
    fs.mkdirSync(withheld, { mode:0o700 });
    try {
      // Affirmative evidence for both legacy branches must not bypass Rust.
      fs.writeFileSync(path.join(withheld, 'package-type'), 'deb\n', { flag:'wx', mode:0o600 });
      Object.defineProperty(process, 'resourcesPath', { value:withheld, configurable:true });
      for (const env of [appImage, {}]) {
        const rejected = await detect(env);
        assert.equal(rejected.supported, false);
        assert.match(rejected.reason, /support check is unavailable/);
      }
      assert.deepEqual(fs.readdirSync(withheld), ['package-type']);
    } finally {
      Object.defineProperty(process, 'resourcesPath', { value:resources, configurable:true });
      fs.rmSync(withheld, { recursive:true });
    }
    assert.deepEqual(await detect(appImage), { supported:true, reason:'' });
    console.log('RELAI_LINUX_UPDATE_SUPPORT=rust appimage fixed-package owner-withheld no-fallback restored');
    await verifyCheckTime(resources, profile, direct, loadUpdateState, true);
    assert.deepEqual(fs.readdirSync(profile), before);
  } finally {
    if (previous) Object.defineProperty(process, 'resourcesPath', previous);
    else delete process.resourcesPath;
  }
}

async function verifyLinuxCheckInterruption(resources, dir, previous) {
  const binary = path.join(resources, 'bin/relai-native/desktop-backend/relai-mcp');
  const args = ['--desktop-window-session', 'update-check'];
  const options = { cwd:dir, env:{}, timeout:15000, killSignal:'SIGKILL' };
  const file = path.join(dir, 'update-state.json');
  const read = name => fs.readFileSync(name, 'utf8');
  const state = lastCheckAt => JSON.stringify({ lastCheckAt }, null, 2) + '\n';
  const request = JSON.stringify({ op:'saveCheck', lastCheckAt:previous + 1 });
  // No EOF: even a complete JSON prefix must not commit on cancellation.
  const cancelled = spawn(binary, args, options);
  const closed = once(cancelled, 'close');
  await new Promise((resolve, reject) => {
    cancelled.stdin.on('error', reject);
    cancelled.stdin.write(request, resolve);
  });
  assert.ok(cancelled.kill('SIGKILL'));
  assert.deepEqual(await closed, [null, 'SIGKILL']);
  assert.equal(read(file), state(previous));
  assert.equal(read(file + '.bak'), state(previous));
  // Closing the reply pipe before EOF loses the receipt, not the commit.
  // Exactly one write leaves the prior bytes, not the new value, in .bak.
  const disconnected = spawn(binary, args, options);
  const done = once(disconnected, 'close');
  const ended = once(disconnected.stdout, 'close');
  disconnected.stdout.destroy();
  await ended;
  disconnected.stdin.end(request);
  assert.deepEqual(await done, [1, null]);
  assert.equal(read(file), state(previous + 1));
  assert.equal(read(file + '.bak'), state(previous));
  assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  assert.equal(fs.statSync(file + '.bak').mode & 0o777, 0o600);
}

async function verifyCheckTime(resources, profile, direct, loadUpdateState, linux = false) {
  const dir = path.join(profile, 'Update check Ω');
  fs.mkdirSync(dir, { mode:0o700 });
  // The standalone Windows feature test also runs on a non-packaged Unix host.
  const app = { isPackaged:linux || process.platform === 'win32', getPath(key) { assert.equal(key, 'userData'); return dir; } };
  const file = path.join(dir, 'update-state.json');
  const backup = file + '.bak';
  const stamp = Date.parse('2026-07-24T23:59:00.000Z');
  const pretty = lastCheckAt => JSON.stringify({ lastCheckAt }, null, 2) + '\n';
  const stock = JSON.stringify({ lastCheckAt:stamp }) + '\n';
  const read = name => fs.readFileSync(name, 'utf8');
  const setRoot = value => Object.defineProperty(process, 'resourcesPath', { value, configurable:true });
  try {
    assert.equal(direct({ op:'saveCheck', lastCheckAt:stamp, file:'config.json' }).status, 1);
    assert.equal(direct({ op:'readCheck', path:'config.json' }).status, 1);
    fs.writeFileSync(backup, stock, { flag:'wx' });
    assert.deepEqual(await updateCheckTime(app), { lastCheckAt:0 });
    assert(!fs.existsSync(file), 'a missing primary is not a corrupt primary');
    fs.writeFileSync(file, '{', { flag:'wx' });
    assert.deepEqual(await updateCheckTime(app), { lastCheckAt:stamp });
    assert.equal(read(backup), stock);
    assert.equal(read(file), pretty(stamp));
    fs.writeFileSync(file, stock);
    await updateCheckTime(app, stamp + 1);
    assert.equal(read(backup), stock);
    assert.equal(read(file), pretty(stamp + 1));
    const unrelated = path.join(dir, 'unrelated.json');
    fs.linkSync(backup, unrelated);
    await assert.rejects(updateCheckTime(app, stamp + 2));
    assert.equal(read(file), pretty(stamp + 1));
    assert.equal(read(unrelated), stock);
    fs.unlinkSync(unrelated);
    fs.linkSync(file, unrelated);
    await assert.rejects(updateCheckTime(app));
    await assert.rejects(updateCheckTime(app, stamp + 2));
    assert.equal(read(unrelated), pretty(stamp + 1));
    fs.unlinkSync(unrelated);
    if (linux) {
      fs.renameSync(file, unrelated);
      fs.symlinkSync(unrelated, file);
      await assert.rejects(updateCheckTime(app));
      await assert.rejects(updateCheckTime(app, stamp + 2));
      assert.equal(read(unrelated), pretty(stamp + 1));
      fs.unlinkSync(file);
      fs.renameSync(unrelated, file);
    }
    if (app.isPackaged) {
      // Same ASAR-verified store used by startup, explicit checks and events.
      const { createUpdateStateStore } = await loadUpdateState();
      const warnings = [];
      const open = () => createUpdateStateStore({ app, onLog:(line, options) => warnings.push({ line, options }) });
      const state = open();
      assert.equal(await state.readLastCheck(), stamp + 1);
      await Promise.all([state.writeLastCheck(stamp + 2), state.writeLastCheck(stamp + 3)]);
      assert.equal(read(file), pretty(stamp + 3));
      assert.equal(read(backup), pretty(stamp + 2));
      assert.deepEqual(warnings, []);
      setRoot(path.join(profile, 'withheld-check-owner'));
      const missing = open();
      assert.equal(await missing.readLastCheck(), 0);
      await missing.writeLastCheck(stamp + 4);
      assert.equal(await missing.readLastCheck(), stamp + 4, 'failure retains the process-local throttle');
      assert.equal(warnings.length, 2);
      assert.match(warnings[0].line, /^Could not read update-check time:/);
      assert.match(warnings[1].line, /^Could not save update-check time:/);
      for (const { options } of warnings) assert.deepEqual(options, { source:'updater', level:'warning' });
      assert.equal(read(file), pretty(stamp + 3));
      assert.equal(read(backup), pretty(stamp + 2));
      setRoot(resources);
      assert.equal(await open().readLastCheck(), stamp + 3);
      fs.writeFileSync(file, '{');
      assert.equal(await open().readLastCheck(), stamp + 2);
      assert.equal(read(file), pretty(stamp + 2));
      assert.equal(read(backup), pretty(stamp + 2));
      assert.equal(warnings.length, 2);
      if (linux) {
        await verifyLinuxCheckInterruption(resources, dir, stamp + 2);
        assert.equal(await open().readLastCheck(), stamp + 3);
        assert.equal(warnings.length, 2);
        console.log('RELAI_LINUX_UPDATE_CHECK=rust serialized fixed-state atomic-backup recovered owner-withheld no-fallback restored cancelled lost-reply');
      } else {
        console.log('RELAI_WINDOWS_UPDATE_CHECK=rust serialized fixed-state atomic-backup recovered owner-withheld no-fallback restored');
      }
    }
    assert.deepEqual(fs.readdirSync(dir).sort(), ['update-state.json', 'update-state.json.bak']);
  } finally {
    setRoot(resources);
    fs.rmSync(dir, { recursive:true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === import.meta.filename) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-update-marker-race-'));
  try {
    const profile = path.join(temp, 'profile');
    fs.mkdirSync(profile, { mode:0o700 });
    const args = ['--manifest-path', path.resolve(import.meta.dirname, '../crates/relai-mcp/Cargo.toml'),
      '--bin', 'relai-mcp', '--locked', '--offline', '--features', 'desktop-update-handoff',
      '--target-dir', process.env.CARGO_TARGET_DIR || path.join(temp, 'target')];
    const cargo = (command, ...extra) => {
      const run = spawnSync('cargo', ['+1.95.0', command, ...args, ...extra],
        { encoding:'utf8', timeout:210_000, maxBuffer:8 * 1024 * 1024, windowsHide:true });
      assert.equal(run.status, 0, run.error?.message || run.stderr || run.stdout);
      return run.stdout;
    };
    const tests = cargo('test', 'desktop_update_handoff::tests::');
    assert.match(tests, /prior_complete_marker_until_publish .* ok/);
    assert.match(tests, /stale_boundaries .* ok/);
    assert.match(tests, /check_time_recovers_only_corruption_and_publishes_backup_first .* ok/);
    assert.match(tests, /check_time_rejects_links_overflow_and_unrelated_fields .* ok/);
    const artifacts = cargo('build', '--message-format=json').trim().split('\n').map(line => JSON.parse(line));
    const host = artifacts.find(row => row.target?.name === 'relai-mcp' && row.executable)?.executable;
    assert(host, 'the locked feature build must produce the real desktop backend');
    const binary = path.join(temp, 'bin/relai-native/desktop-backend/relai-mcp.exe');
    fs.mkdirSync(path.dirname(binary), { recursive:true });
    fs.copyFileSync(host, binary, fs.constants.COPYFILE_EXCL);
    await verifyUpdateHandoff(temp, profile);
    console.log('Windows update lifecycle and atomic publication checks passed.');
  } finally {
    fs.rmSync(temp, { recursive:true, force:true });
  }
}

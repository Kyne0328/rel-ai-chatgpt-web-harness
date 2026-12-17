import { createHash } from 'node:crypto';
import { channel } from 'node:diagnostics_channel';
import { lstatSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, isAbsolute } from 'node:path';
import type { ChildProcess } from 'node:child_process';

const WRAPPER = '/opt/google/chrome/google-chrome';
const CHROME = '/opt/google/chrome/chrome';
const browserSpawn = channel('tracing:child_process.spawn:end');

export const UI_LAUNCH_HEADER = 'x-relai-acceptance-ui-launch';
export const BROWSER_LAUNCH_HEADER = 'x-relai-acceptance-browser-launch';
export type LaunchFixture = 'ui' | 'browser';

interface ProfileIdentity {
  readonly profile: string;
  readonly rootDev: bigint;
  readonly rootIno: bigint;
  readonly dev: bigint;
  readonly ino: bigint;
}

function profileIdentity(profile: string): ProfileIdentity | null {
  if (!isAbsolute(profile) || !/^playwright_chromiumdev_profile-[A-Za-z0-9]+$/.test(basename(profile))
    || dirname(profile) !== realpathSync(tmpdir()) || realpathSync(profile) !== profile) return null;
  const root = lstatSync(dirname(profile), {bigint:true});
  const leaf = lstatSync(profile, {bigint:true});
  if (!root.isDirectory() || !leaf.isDirectory() || leaf.uid !== BigInt(process.getuid?.() ?? -1)
    || (leaf.mode & 0o077n) !== 0n) return null;
  return Object.freeze({profile,rootDev:root.dev,rootIno:root.ino,dev:leaf.dev,ino:leaf.ino});
}

function launchProfile(file: string, args: unknown, fixture: LaunchFixture): ProfileIdentity | null {
  if (!Array.isArray(args) || args.length > 256 || args[0] !== file
    || args.some(arg => typeof arg !== 'string' || arg.length > 16_384 || arg.includes('\0'))
    || args.reduce((bytes, arg) => bytes + Buffer.byteLength(arg) + 1, 0) > 16_384) return null;
  // Capture only the actual pre-exec token vector. Never parse a process title.
  const flags = Object.freeze(args.slice(1));
  if (flags.includes('--') || flags.some(flag => /^-{1,2}(?:type|version|product-version)(?:=|$)/i.test(flag))
    || flags.some(flag => /^-{1,2}remote-debugging-port(?:=|$)/i.test(flag))) return null;
  const headless = flags.filter(flag => /^-{1,2}(?:headless|disable-headless)(?:=|$)/i.test(flag));
  const pipe = flags.filter(flag => /^-{1,2}remote-debugging-pipe(?:=|$)/i.test(flag));
  const dir = flags.filter(flag => /^-{1,2}user-data-dir(?:=|$)/i.test(flag));
  if ((fixture === 'browser' ? headless.length !== 0 : headless.length !== 1 || headless[0] !== '--headless')
    || pipe.length !== 1 || pipe[0] !== '--remote-debugging-pipe'
    || dir.length !== 1 || !dir[0].startsWith('--user-data-dir=')) return null;
  return profileIdentity(dir[0].slice('--user-data-dir='.length));
}

function directChildEpoch(pid: number): string | null {
  const value = readFileSync('/proc/' + pid + '/stat', 'utf8');
  const close = value.lastIndexOf(') ');
  const fields = close < 0 ? [] : value.slice(close + 2).trim().split(/\s+/);
  const stamp = fields[19];
  return fields[1] === String(process.pid) && stamp && /^[1-9][0-9]{0,19}$/.test(stamp) ? stamp : null;
}

function kernelChrome(pid: number) {
  const proc = '/proc/' + pid;
  if (realpathSync(proc + '/exe') !== CHROME) return null;
  const executable = statSync(proc + '/exe', {bigint:true});
  const pinned = statSync(CHROME, {bigint:true});
  const stamp = directChildEpoch(pid);
  if (!stamp || !executable.isFile() || executable.dev !== pinned.dev || executable.ino !== pinned.ino) return null;
  return {stamp,dev:executable.dev,ino:executable.ino};
}

export function observeInstalledUiLaunch(nonce: unknown, isLaunch: () => boolean, fixture: LaunchFixture) {
  if (process.platform !== 'linux' || process.versions.node !== '26.8.2'
    || typeof nonce !== 'string' || !/^[a-f0-9]{32}$/.test(nonce)) return null;

  let active = true, invalid = false, seen = false, pid = 0;
  let child: ChildProcess | undefined, profile: ProfileIdentity | null = null, spawnEpoch: string | null = null;
  function onSpawn() {
    const childPid = child?.pid;
    if (!active || !isLaunch() || typeof childPid !== 'number' || !Number.isSafeInteger(childPid) || childPid <= 1) {
      invalid = true;
      return;
    }
    try {
      // The wrapper need not have exec'd Chrome yet; the PID birth does not
      // change at exec. Pin the direct parent and start ticks before launch returns.
      spawnEpoch = directChildEpoch(childPid);
      if (!spawnEpoch) { invalid = true; return; }
      pid = childPid;
    } catch { invalid = true; }
  }
  function onSpawnEnd(event: unknown) {
    if (!active || !isLaunch()) return;
    const candidate = (event as {process?: ChildProcess} | null)?.process;
    const file = candidate?.spawnfile;
    if (file !== '/usr/bin/google-chrome' && file !== WRAPPER) return;
    if (seen) {
      invalid = true;
      return;
    }
    seen = true;
    try {
      if (!candidate || realpathSync(file) !== WRAPPER) return;
      profile = launchProfile(file, candidate.spawnargs, fixture);
      if (!profile) return;
      child = candidate;
      // Node 26.8.2 publishes end before assigning ChildProcess.pid.
      child.once('spawn', onSpawn);
    } catch { invalid = true; }
  }

  browserSpawn.subscribe(onSpawnEnd);
  function dispose() {
    if (!active) return;
    active = false;
    browserSpawn.unsubscribe(onSpawnEnd);
    child?.off('spawn', onSpawn);
    child = undefined;
    profile = null;
  }
  return {
    dispose,
    confirm(sessionId: string): string | null {
      const session = fixture === 'browser' ? /^browser_[A-Za-z0-9_-]{32}$/ : /^ui_[A-Za-z0-9_-]{32}$/;
      if (!active || invalid || !pid || !spawnEpoch || !profile || !session.test(sessionId)) return null;
      try {
        const before = kernelChrome(pid);
        const current = profileIdentity(profile.profile);
        const after = kernelChrome(pid);
        if (!before || !after || !current || before.stamp !== spawnEpoch || after.stamp !== spawnEpoch
          || before.dev !== after.dev
          || before.ino !== after.ino || profile.dev !== current.dev || profile.ino !== current.ino
          || profile.rootDev !== current.rootDev || profile.rootIno !== current.rootIno) return null;
        return createHash('sha256').update([
          fixture === 'browser' ? 'relai-deb-browser-launch-v1' : 'relai-deb-ui-launch-v1',
          nonce, sessionId, process.pid, pid, before.stamp, before.dev, before.ino,
          current.rootDev,current.rootIno,basename(current.profile),current.dev,current.ino
        ].join('\0')).digest('hex');
      } catch { return null; }
      finally { dispose(); }
    }
  };
}

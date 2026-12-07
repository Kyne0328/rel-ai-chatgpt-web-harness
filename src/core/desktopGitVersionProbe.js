// Instantiated by the packaged Electron utility, never by a connector or
// workspace handler. The Rust helper takes no paths, arguments, or input.
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import * as fs from 'node:fs';
import { fileURLToPath } from 'node:url';

const SYSTEM_GIT = '/usr/bin/git';
const ROOT = new URL('../../bin/relai-native/linux-x64/', import.meta.url);
const BIN = fileURLToPath(new URL('relai-git-system-probe', ROOT));
const MANIFEST = fileURLToPath(new URL('git-system-probe.json', ROOT));
const OUT_MAX = 4096;
const HELPER_MAX = 8 * 1024 * 1024;
const STAT = { bigint:true };
const readFlags = fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK;
const fail = () => new Error('Packaged system Git version check is unavailable.');
function requireFact(value) { if (!value) throw fail(); }
function validFile(st, limit) {
  return st.isFile() && st.nlink === 1n && st.size > 0n && st.size <= BigInt(limit)
    && st.uid === 0n && !(st.mode & 0o022n);
}
function sameFile(a, b) {
  return a.isFile() && b.isFile() && ['dev','ino','uid','gid','mode','nlink','size','mtimeNs','ctimeNs']
    .every(key => a[key] === b[key]);
}
function capture() {
  let manifestFd;
  try {
    requireFact(fs.realpathSync.native(BIN) === BIN && fs.realpathSync.native(MANIFEST) === MANIFEST);
    const manifest = fs.lstatSync(MANIFEST, STAT), binary = fs.lstatSync(BIN, STAT);
    requireFact(validFile(manifest,512) && validFile(binary,HELPER_MAX) && Boolean(binary.mode & 0o111n));
    manifestFd = fs.openSync(MANIFEST, readFlags);
    requireFact(sameFile(manifest, fs.fstatSync(manifestFd, STAT)));
    const bytes = Buffer.alloc(Number(manifest.size) + 1);
    const n = fs.readSync(manifestFd, bytes, 0, bytes.length, 0);
    requireFact(n === Number(manifest.size) && sameFile(manifest,fs.fstatSync(manifestFd, STAT)));
    const record = JSON.parse(new TextDecoder('utf8',{fatal:true}).decode(bytes.subarray(0,n)));
    requireFact(record && typeof record === 'object' && Object.keys(record).length === 6
      && record.schemaVersion === 1 && record.platform === 'linux' && record.arch === 'x64'
      && record.binary === 'relai-git-system-probe' && record.size === Number(binary.size)
      && /^[a-f0-9]{64}$/.test(record.sha256));
    return { binary, sha256:record.sha256 };
  } catch { return null; }
  finally { if (manifestFd !== undefined) fs.closeSync(manifestFd); }
}
async function invoke(pinned) {
  requireFact(pinned);
  let fd;
  try {
    fd = fs.openSync(BIN, readFlags);
    requireFact(sameFile(pinned.binary, fs.fstatSync(fd,STAT)));
    const hash = createHash('sha256'), chunk = Buffer.allocUnsafe(64 * 1024);
    let offset = 0;
    while (offset < Number(pinned.binary.size)) {
      const n = fs.readSync(fd, chunk, 0, Math.min(chunk.length,Number(pinned.binary.size)-offset),offset);
      requireFact(n > 0);
      hash.update(chunk.subarray(0,n));
      offset += n;
    }
    requireFact(hash.digest('hex') === pinned.sha256 && sameFile(pinned.binary, fs.fstatSync(fd,STAT)));
    return await new Promise((resolve,reject) => {
      const child = spawn('/proc/' + process.pid + '/fd/' + fd, [], {
        cwd:'/', env:{}, shell:false, stdio:['ignore','pipe','pipe']
      });
      let failed = false, output = 0;
      const chunks = [];
      const abort = () => {
        if (failed) return;
        failed = true;
        child.kill('SIGKILL');
      };
      const timeout = setTimeout(abort,5000);
      child.stdout.on('data', bytes => {
        output += bytes.length;
        if (output > OUT_MAX) abort();
        else if (!failed) chunks.push(bytes);
      });
      child.stderr.on('data', abort);
      child.on('error', abort);
      child.once('close',(code,signal) => {
        clearTimeout(timeout);
        if (failed || code !== 0 || signal !== null) { reject(fail()); return; }
        try {
          const text = new TextDecoder('utf8',{fatal:true}).decode(Buffer.concat(chunks,output));
          requireFact(/^git version [0-9][^\r\n\0]*\n$/.test(text));
          resolve(text.trimEnd());
        } catch { reject(fail()); }
      });
    });
  } catch { throw fail(); }
  finally { if (fd !== undefined) fs.closeSync(fd); }
}

/**
 * Called before the packaged Electron utility registers its server routes.
 * null means use the existing JS path, only before a native attempt.
 * @returns {((effectiveGit: string) => Promise<string | null>) | undefined}
 */
export function createDesktopGitVersionProbe() {
  if (process.platform !== 'linux' || process.arch !== 'x64' || typeof process.geteuid !== 'function'
    || process.geteuid() === 0) return undefined;
  const packageDir = fileURLToPath(ROOT).replace(/\/$/, '');
  try {
    const directory = fs.lstatSync(packageDir, STAT);
    // An unpacked/unprivileged resource tree is not an authenticated native
    // capability. Use the old desktop check before attempting anything native.
    if (!directory.isDirectory() || directory.uid !== 0n || (directory.mode & 0o022n) !== 0n
      || fs.realpathSync.native(packageDir) !== packageDir) return undefined;
  } catch { return undefined; }
  const pinned = capture();
  let sample;
  return async effectiveGit => {
    if (effectiveGit !== SYSTEM_GIT) return null;
    if (!sample || Date.now() - sample.at >= 30000) sample = { at:Date.now(), pending:invoke(pinned) };
    return sample.pending;
  };
}

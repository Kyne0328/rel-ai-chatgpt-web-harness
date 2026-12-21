// The same private, one-shot Linux claim name is used by native Unix setup.
// No SQLite connection, waiting, retry, or stale-claim takeover participates.
import * as fs from 'node:fs';
import * as path from 'node:path';

const CLAIM = '.relai-local-setup-claim-v1';
const error = () => new Error('Local setup is already owned or could not establish ownership.');
const same = (a, b) => a.dev === b.dev && a.ino === b.ino;
const stat = { bigint:true };

export function claimLinuxLocalSetup(directories) {
  if (process.platform !== 'linux') return {verify() {}, release() {}};
  const held = [];
  const openDirs = [];
  const openClaims = [];
  const locations = [];
  const unsigned = value => BigInt.asUintN(64,value);
  const compare = (a,b) => {
    for (const key of ['dev','ino']) {
      const left = unsigned(a.dirIdentity[key]), right = unsigned(b.dirIdentity[key]);
      if (left !== right) return left < right ? -1 : 1;
    }
    return 0;
  };
  const owned = info => info.uid === BigInt(process.geteuid());
  function verifyClaim(record) {
    const observed = fs.lstatSync(record.marker, stat);
    if (!observed.isFile() || observed.nlink !== 1n || !owned(observed)
      || !same(observed, record.identity) || !same(fs.fstatSync(record.claimFd,stat),observed)) throw error();
  }
  function verify() {
    for (const item of locations) {
      const directory = fs.lstatSync(item.directory,stat);
      if (!directory.isDirectory() || !owned(directory) || (directory.mode & 0o077n) !== 0n
        || !same(directory,item.dirIdentity)) throw error();
    }
    for (const item of held) verifyClaim(item);
  }
  function release() {
    let failure;
    for (const record of held.splice(0).reverse()) {
      try {
        verifyClaim(record);
        fs.unlinkSync(record.marker);
      } catch { failure = error(); }
    }
    for (const fd of [...openClaims.splice(0).reverse(), ...openDirs.splice(0).reverse()]) {
      try { fs.closeSync(fd); } catch { failure = error(); }
    }
    if (failure) throw failure;
  }
  try {
    for (const directory of directories) {
      if (!path.isAbsolute(directory)) throw error();
      const fd = fs.openSync(directory,fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW);
      openDirs.push(fd);
      const dirIdentity = fs.fstatSync(fd,stat);
      if (!dirIdentity.isDirectory() || !owned(dirIdentity) || (dirIdentity.mode & 0o077n) !== 0n) throw error();
      locations.push({fd,directory,dirIdentity});
    }
    verify();
    let prior;
    for (const {fd,dirIdentity} of locations.toSorted(compare)) {
      if (prior && same(prior,dirIdentity)) continue;
      prior = dirIdentity;
      const marker = path.join('/proc/self/fd/' + fd, CLAIM);
      const claimFd = fs.openSync(marker,fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL
        | fs.constants.O_NOFOLLOW,0o600);
      // Retain the marker fd through cleanup, so a removed inode cannot
      // be recycled into another process's replacement before verification.
      openClaims.push(claimFd);
      held.push({claimFd,marker,identity:fs.fstatSync(claimFd,stat)});
    }
    verify();
    return {verify,release};
  } catch {
    try { release(); } catch { /* Never delete an unverified replacement. */ }
    throw error();
  }
}

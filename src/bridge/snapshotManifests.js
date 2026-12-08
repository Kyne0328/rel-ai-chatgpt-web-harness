// Filesystem adapter only. No path, workspace root, or file-opening authority
// crosses into the manifest decoder. Only the stock ten named leaves qualify.
import fs from 'node:fs';
import path from 'node:path';
import {isPathInside,isSecretPath,resolveSafePath} from '../safety.js';
import { snapshotManifestCatalog, snapshotManifestBody } from './snapshotProjection.js';

const LEAVES = new Set(['package.json','pnpm-lock.yaml','yarn.lock','package-lock.json',
  'pyproject.toml','requirements.txt','Cargo.toml','go.mod','pubspec.yaml','Makefile']);
const BIG = {bigint:true};
const flags = fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW || 0) | (fs.constants.O_NONBLOCK || 0);
const sameFile = (a,b) => a.isFile() && b.isFile() && a.nlink === 1n && a.ino !== 0n
  && ['dev','ino','mode','uid','gid','size','nlink','mtimeNs','ctimeNs'].every(k => a[k] === b[k]);

// A stable symlink may select an independently allowed *in-primary* target.
// No bytes are read while checking its destination. Omit external/protected
// targets and unknown hard-link aliases; discovering all aliases would need
// a filesystem-wide scan. Root symlinks are accepted if they remain stable.
function observe(root, base, dir, name, scratch) {
  let fd, result;
  try {
    const alias = path.join(base, name);
    const link = fs.lstatSync(alias,BIG);
    let leaf=alias;
    if (link.isSymbolicLink()) {
      if (!isPathInside(path.resolve(base,fs.readlinkSync(alias)),base)) return null;
      const resolved=fs.realpathSync(alias), relative=path.relative(base,resolved);
      if (!relative || !isPathInside(resolved,base) || isSecretPath(relative)) return null;
      if (resolveSafePath(base,relative,{operation:'read'}).realPath!==resolved) return null;
      leaf=resolved;
    }
    const named = leaf===alias ? link : fs.lstatSync(leaf,BIG);
    if (!named.isFile() || named.nlink !== 1n) return null;
    fd = fs.openSync(leaf,flags);
    const before = fs.fstatSync(fd,BIG);
    if (!sameFile(named,before)) return null;
    const n = Number(before.size < BigInt(scratch.byteLength) ? before.size : BigInt(scratch.byteLength));
    let at = 0;
    while (at < n) {
      const bytes = fs.readSync(fd,scratch,at,n-at,at);
      if (bytes === 0) return null;
      at += bytes;
    }
    const afterDir = fs.lstatSync(base,BIG);
    if (!sameFile(before,fs.fstatSync(fd,BIG)) || !sameFile(before,fs.lstatSync(leaf,BIG))
      || !afterDir.isDirectory() || afterDir.dev !== dir.dev || afterDir.ino !== dir.ino
      || fs.realpathSync(root) !== base) return null;
    if (leaf!==alias) {
      const afterLink=fs.lstatSync(alias,BIG);
      if (!afterLink.isSymbolicLink() || !['dev','ino','mode','nlink','size','ctimeNs','mtimeNs'].every(k=>afterLink[k]===link[k])
        || fs.realpathSync(alias)!==leaf) return null;
    }
    result=n;
  } catch { return null; }
  finally { if (fd!==undefined) try {fs.closeSync(fd);} catch {result=null;} }
  return result;
}

export function readSnapshotManifests(root) {
  const names = snapshotManifestCatalog(LEAVES);
  let dir, base;
  try {
    base=fs.realpathSync(root); dir=fs.lstatSync(base,BIG);
    if (!dir.isDirectory() || dir.ino === 0n) return {};
  } catch { return {}; }
  const out={};
  for (const name of names) {
    const text=snapshotManifestBody(scratch => observe(root,base,dir,name,scratch));
    if (text !== null) out[name]=text;
  }
  return out;
}

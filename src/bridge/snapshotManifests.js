// Unselected Snapshot adapter. No path, workspace root, or file-opening authority
// crosses into the manifest decoder. Only the stock ten named leaves qualify.
import fs from 'node:fs';
import path from 'node:path';
import {isPathInside,isSecretPath,resolveSafePath} from '../safety.js';
import { snapshotModule as load, checkSnapshot as check, snapshotReceipt as receipt,
  materializeSnapshot as materialize } from './snapshotProjection.js';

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

// Rust does not grant path access. Confirm exact membership in the existing
// independent host allowlist before passing a name to fs.
export function snapshotManifestCatalog(allowed) {
  const {manifests} = load();
  check(manifests.length === allowed.size && manifests.every(path => allowed.has(path)));
  return manifests;
}

export function planStockSnapshot(configured, requested, active, config) {
  return receipt(api => api.stock_plan(Number(configured), Number(requested), active ? 1 : 0,
    active ? Number(config?.trustedBudgetMultiplier) : NaN));
}

export function finishStockSnapshot(plan, includeFiles, treeTruncated, evidence) {
  const mask = load().manifests.reduce((bits, name, i) =>
    Object.hasOwn(evidence.manifestContents, name) ? bits | (1 << i) : bits, 0);
  return materialize(receipt(api => api.stock_receipt(
    plan.maxEntries, plan.budgetMultiplied ? 1 : 0, includeFiles ? 1 : 0, treeTruncated ? 1 : 0,
    mask, evidence.files.length, evidence.skipped.length, evidence.git ? 1 : 0
  )), evidence);
}

// The host only fills a bounded buffer. Rust returns exact UTF-16 units,
// including lone surrogates when the stock prefix ends mid-scalar.
export function snapshotManifestBody(observe) {
  const {api,input,output}=load();
  const raw=new Uint8Array(api.memory.buffer,input,60003);
  const body=Buffer.from(api.memory.buffer,output,40000);
  try {
    const size=observe(raw);
    if (size===null) return null;
    check(Number.isSafeInteger(size) && size>=0 && size<=raw.byteLength);
    const units=api.manifest_units(size);
    check(Number.isSafeInteger(units) && units>=0 && units*2<=body.length);
    return body.toString('utf16le',0,units*2);
  } finally { raw.fill(0); body.fill(0); }
}

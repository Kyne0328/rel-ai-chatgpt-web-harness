// Linux live-Work producer lifetime. SQLite's rollback-journal VFS supplies
// the OS locks on a separate, permanently EMPTY file, not on durable-state's
// WAL. This is exclusion, never a receipt of clean shutdown or past writes.
import * as fs from 'node:fs';
import * as path from 'node:path';
import { DatabaseSync } from 'node:sqlite';

const NAME = 'work-writer-lifetime-v1.sqlite';
const BUSY = 'WORK_WRITER_COHORT_BUSY';
const REFUSED = 'WORK_WRITER_COHORT_UNAVAILABLE';
type Identity = Readonly<{ dev: bigint; ino: bigint }>;
type Directory = Readonly<{ actual: string; directory: Identity; alias?: Identity }>;
type Held = Readonly<{ dir: string; source: Directory; fd: number; slot: Identity; db: DatabaseSync }>;
const producers = new Map<string, Held>();

// This name is reserved exclusively by explicit v2 publication. A surviving
// slot is never permission to downgrade after an interrupted setup/restore.
export function hasWorkWriterLifetimeSlot(directory:string):boolean {
  return process.platform==='linux' && fs.lstatSync(path.join(directory,NAME),{throwIfNoEntry:false})!==undefined;
}

function unavailable(code = REFUSED): Error {
  return Object.assign(new Error('The Work writer lifetime could not be established.'), { code });
}

function same(a: Identity, b: Identity): boolean {
  return a.dev === b.dev && a.ino === b.ino;
}

function ownerDirectory(stat: fs.BigIntStats): boolean {
  return stat.isDirectory() && stat.uid === BigInt(process.geteuid!()) && (stat.mode & 0o022n) === 0n;
}

function directoryAt(dir: string): Directory {
  const entry = fs.lstatSync(dir, { bigint: true });
  if (ownerDirectory(entry)) return { actual: dir, directory: entry };
  // Stock permits an explicit stateDir alias. Follow it only into a verified
  // owner-controlled directory, never by treating the symlink as the root.
  if (!entry.isSymbolicLink() || entry.uid !== BigInt(process.geteuid!()) || entry.nlink !== 1n
    || !ownerDirectory(fs.statSync(path.dirname(dir), {bigint:true}))) throw unavailable();
  const actual = fs.realpathSync.native(dir);
  const directory = fs.lstatSync(actual, {bigint:true});
  if (!ownerDirectory(directory)) throw unavailable();
  return { actual, directory, alias: entry };
}

function sameSource(a: Directory, b: Directory): boolean {
  return a.actual === b.actual && same(a.directory, b.directory)
    && (a.alias ? Boolean(b.alias && same(a.alias,b.alias)) : !b.alias);
}

function namedSlot(dir: string, parent: Identity): fs.BigIntStats | undefined {
  const file = path.join(dir, NAME);
  const stat = fs.lstatSync(file, { bigint: true, throwIfNoEntry: false });
  if (stat && (!stat.isFile() || stat.uid !== BigInt(process.geteuid!()) || stat.dev !== parent.dev
    || stat.nlink !== 1n || stat.size !== 0n || (stat.mode & 0o022n) !== 0n)) throw unavailable();
  // This zero-data coordination file never has journals, tables, or WAL.
  for (const suffix of ['-wal', '-shm', '-journal']) {
    if (fs.lstatSync(file + suffix, { throwIfNoEntry: false })) throw unavailable();
  }
  return stat;
}

function verify(held: Held): boolean {
  try {
    if (!held.db.isTransaction || !sameSource(directoryAt(held.dir), held.source)
      || !same(fs.fstatSync(held.fd, {bigint:true}),held.source.directory)) return false;
    const actual = namedSlot('/proc/self/fd/' + held.fd, held.source.directory);
    return actual !== undefined && same(actual, held.slot);
  } catch { return false; }
}

type WriterLifetime = Readonly<{ current: () => boolean; databaseFile: string }>;
function lifetime(held: Held): WriterLifetime {
  return { current: () => verify(held), databaseFile: '/proc/self/fd/' + held.fd + '/durable-state.sqlite' };
}

/** Before a writable state open or accepting a deferred Work snapshot, join
 * the profile's compatible Node producer cohort. There is no release on DB
 * close, listener close, failed flush, or a merely empty pending map. Only
 * retirement of this producer process/worker releases its transaction.
 * Non-Linux has no corresponding live Rust writer transfer. */
export function retainWorkWriterLifetime(directory: string, existingOnly = false): WriterLifetime | undefined {
  if (process.platform !== 'linux') return undefined;
  const dir = path.resolve(directory);
  const existing = producers.get(dir);
  if (existing) {
    if (!verify(existing)) throw unavailable();
    return lifetime(existing);
  }
  let db: DatabaseSync | undefined;
  let fd: number | undefined;
  try {
    const source = directoryAt(dir);
    fd = fs.openSync(source.actual, fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW);
    if (!same(fs.fstatSync(fd,{bigint:true}),source.directory)) throw unavailable();
    const anchor = '/proc/self/fd/' + fd;
    const before = namedSlot(anchor, source.directory);
    if (existingOnly && !before) throw unavailable();
    // SQLite must be the ONLY code opening this slot. Never open+close a
    // raw fd to inspect or initialize it: that can remove another SQLite
    // connection's process-owned POSIX locks, including in worker threads.
    db = new DatabaseSync(path.join(anchor, NAME), { readOnly: before !== undefined, timeout: 0 });
    db.exec('PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN DEFERRED');
    // BEGIN by itself has no shared lock. Force a real read on the database.
    if (db.prepare('SELECT count(*) AS n FROM main.sqlite_schema').get()?.n !== 0
      || db.prepare('PRAGMA main.journal_mode').get()?.journal_mode !== 'delete') throw unavailable();
    const slot = namedSlot(anchor, source.directory);
    if (!slot || (before && !same(before, slot))) throw unavailable();
    const held = { dir, source, fd, slot, db };
    if (!verify(held)) throw unavailable();
    producers.set(dir, held);
    return lifetime(held);
  } catch (cause) {
    try { db?.close(); } catch { /* no successful admission */ }
    try { if (fd !== undefined) fs.closeSync(fd); } catch { /* no successful admission */ }
    const errcode = Number((cause as { errcode?: number } | null)?.errcode);
    throw unavailable((errcode & 0xff) === 5 ? BUSY : REFUSED);
  }
}

// The installed local stdio host can delegate a single already admitted
// ordinary-file read. The private helper receives no paths or authority.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { classifySensitivePath } from './safety.js';
import { principalKind } from './mcp/principal.ts';
import { PRINCIPAL_KIND } from './mcp/contracts.ts';

const VERSION = 1;
const PROC_ROOT = '/proc/self/fd';
const BASE = fileURLToPath(new URL('../bin/relai-native/linux-x64/', import.meta.url));
const BINARY = path.join(BASE, 'relai-mcp-read');
const MANIFEST = path.join(BASE, 'manifest.json');
const MAX_BINARY = 32 * 1024 * 1024;
const MAX_FILE = 96 * 1024;
const MAX_OUTPUT = 128 * 1024;
const MAX_MANIFEST = 4096;
const MAX_ACTIVE = 4;
const MAX_MS = 3000;
// Node does not expose O_PATH. This branch is Linux x64 only.
const O_PATH = 0o10000000;
const { O_RDONLY, O_NOFOLLOW, O_NONBLOCK, O_DIRECTORY } = fs.constants;
const PIN = O_PATH | O_NOFOLLOW;
const RO = O_RDONLY | O_NONBLOCK;
const open = fs.promises.open;
const generic = () => Error('Native ordinary-file read unavailable.');
let active = 0;

function exactFields(value, keys) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    && Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key));
}

function sameInode(a, b) {
  return a.ino === b.ino && a.dev === b.dev;
}

function sameFile(a, b) {
  return a.isFile() && b.isFile() && sameInode(a, b) && a.mode === b.mode && a.uid === b.uid
    && a.gid === b.gid && a.nlink === b.nlink && a.size === b.size
    && a.mtimeNs === b.mtimeNs && a.ctimeNs === b.ctimeNs;
}

function regular(stat, ceiling) {
  return stat.isFile() && stat.nlink === 1n && stat.size >= 0n && stat.size <= BigInt(ceiling);
}

function packagedRegular(stat, ceiling) {
  const user = BigInt(process.geteuid());
  return regular(stat, ceiling) && stat.size > 0n && (stat.uid === 0n || stat.uid === user)
    && (stat.mode & 0o022n) === 0n;
}

const statOptions = { bigint: true };
const platformSupported = process.platform === 'linux' && process.arch === 'x64'
  && typeof process.geteuid === 'function';

function existingPackageEntry(file) {
  try { return fs.lstatSync(file, statOptions); }
  catch (error) { if (error?.code === 'ENOENT') return null; throw error; }
}

function pinPackageAtStartup() {
  if (!platformSupported) return { state: 'absent' };
  let fd;
  try {
    const manifest = existingPackageEntry(MANIFEST);
    const binary = existingPackageEntry(BINARY);
    if (!manifest && !binary) return { state: 'absent' };
    if (!manifest || !binary || !packagedRegular(manifest, MAX_MANIFEST) || !packagedRegular(binary, MAX_BINARY)
      || (binary.mode & 0o111n) === 0n) throw generic();
    const packageDir = path.resolve(BASE);
    if (fs.realpathSync.native(packageDir) !== packageDir) throw generic();
    fd = fs.openSync(MANIFEST, RO | O_NOFOLLOW);
    if (!sameFile(manifest, fs.fstatSync(fd, statOptions))) throw generic();
    const buf = Buffer.alloc(MAX_MANIFEST + 1);
    let size = 0;
    while (size < buf.length) {
      const n = fs.readSync(fd, buf, size, buf.length - size, size);
      if (n === 0) break;
      size += n;
    }
    if (size !== Number(manifest.size) || !sameFile(manifest, fs.fstatSync(fd, statOptions))
      || !sameFile(manifest, fs.lstatSync(MANIFEST, statOptions))) throw generic();
    const record = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(buf.subarray(0, size)));
    const fields = ['schemaVersion', 'platform', 'arch', 'binary', 'protocol', 'sha256', 'size'];
    if (!exactFields(record, fields) || record.schemaVersion !== VERSION || record.protocol !== VERSION
      || record.platform !== 'linux' || record.arch !== 'x64' || record.binary !== 'relai-mcp-read'
      || !Number.isSafeInteger(record.size) || record.size !== Number(binary.size)
      || typeof record.sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(record.sha256)) throw generic();
    return { state: 'pinned', packageDir, manifest, binary, record };
  } catch {
    return { state: 'broken' };
  } finally {
    if (fd !== undefined) fs.closeSync(fd);
  }
}

// mcpServer preloads this module before registering any public tools. Never
// establish executable trust from a mutable manifest after a tool can write.
const startupPackage = pinPackageAtStartup();

function contains(root, candidate) {
  const relative = path.relative(root, candidate);
  return relative === '' || (!relative.startsWith('..' + path.sep) && relative !== '..' && !path.isAbsolute(relative));
}

function assertPackageOutsideConfiguredRoots(config, packageDir) {
  for (const workspace of Object.values(config.workspaces || {})) {
    for (const raw of [workspace?.path, ...(Array.isArray(workspace?.sourcePaths) ? workspace.sourcePaths : [])]) {
      if (typeof raw !== 'string' || !raw.trim()) continue;
      const lexical = path.resolve(raw.trim());
      if (contains(lexical, packageDir)) throw generic();
      let physical;
      try { physical = fs.realpathSync.native(lexical); }
      catch (error) {
        if (error?.code === 'ENOENT' || error?.code === 'ENOTDIR') continue;
        throw generic();
      }
      if (contains(physical, packageDir)) throw generic();
    }
  }
}

async function verifyPackagedHelper(config) {
  let binary;
  try {
    const { packageDir, manifest, binary: initialBinary, record } = startupPackage;
    assertPackageOutsideConfiguredRoots(config, packageDir);
    if (fs.realpathSync.native(packageDir) !== packageDir
      || !sameFile(manifest, await fs.promises.lstat(MANIFEST, statOptions))
      || !sameFile(initialBinary, await fs.promises.lstat(BINARY, statOptions))) throw generic();
    // Retain the inspected executable fd. Never re-open the path for launch.
    binary = await open(BINARY, RO | O_NOFOLLOW);
    if (!sameFile(initialBinary, await binary.stat(statOptions))) throw generic();
    const sha = createHash('sha256');
    let size = 0;
    for await (const chunk of binary.createReadStream({ autoClose: false })) {
      size += chunk.length;
      if (size > record.size) throw generic();
      sha.update(chunk);
    }
    if (size !== record.size || sha.digest('hex') !== record.sha256
      || !sameFile(initialBinary, await binary.stat(statOptions))
      || !sameFile(initialBinary, await fs.promises.lstat(BINARY, statOptions))
      || !sameFile(manifest, await fs.promises.lstat(MANIFEST, statOptions))
      || fs.realpathSync.native(packageDir) !== packageDir) throw generic();
    assertPackageOutsideConfiguredRoots(config, packageDir);
    const pinned = binary;
    binary = undefined;
    return pinned;
  } finally {
    if (binary) await binary.close();
  }
}

function boundedReadShape(workspace, args, request, context) {
  if (!platformSupported
    || context.connector !== false || context.transportType !== 'stdio'
    || principalKind(context.principal) !== PRINCIPAL_KIND.STDIO_SESSION
    || workspace.directFilesystem || context.workspaceOverride || request.sessionActive
    || request.guidanceMode !== 'none' || args.guidanceMode !== 'none'
    || args.asResource !== undefined || args.outputRef !== undefined || args.skill !== undefined
    || args.byteOffset !== undefined || args.ranges !== undefined
    || !Array.isArray(args.paths) || args.paths.length !== 1
    || typeof args.paths[0] !== 'string') return null;
  const leaf = args.paths[0];
  // A root-level exact ordinary name needs no traversal and no sensitive-path
  // exception on either side of the descriptor boundary.
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(leaf)
    || classifySensitivePath(leaf).sensitive) return null;
  const { startLine, endLine, maxBytes } = args;
  if (![startLine, endLine, maxBytes].every(Number.isSafeInteger)
    || startLine < 1 || endLine < startLine || endLine > 10_000_000
    || endLine - startLine + 1 > 256 || maxBytes < 1000 || maxBytes > 16_384
    || request.maxBytes !== maxBytes) return null;
  return { leaf, startLine, endLine, maxBytes };
}

function runHelper(helper, source, request, signal, deadline) {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) return reject(generic());
    const timeout = deadline > 0 ? Math.min(MAX_MS, deadline - Date.now()) : MAX_MS;
    if (timeout <= 0) return reject(generic());
    // Address the parent-owned pinned ELF without inheriting its fd. Only
    // the admitted file is explicitly inherited, at its agreed fd 3.
    const exec = `/proc/${process.pid}/fd/${helper.fd}`;
    const child = spawn(exec, [], {
      cwd: '/', env: {}, shell: false, stdio: ['pipe', 'pipe', 'pipe', source.fd]
    });
    let failed = false, stdoutBytes = 0;
    const chunks = [];
    const stop = () => {
      if (failed) return;
      failed = true;
      child.kill('SIGKILL');
    };
    const watchdog = setTimeout(stop, timeout);
    signal?.addEventListener('abort', stop, { once: true });
    if (signal?.aborted) stop();
    child.stdout.on('data', chunk => {
      stdoutBytes += chunk.length;
      if (stdoutBytes > MAX_OUTPUT) return stop();
      if (!failed) chunks.push(chunk);
    });
    child.stderr.on('data', stop);
    child.on('error', stop);
    child.stdin.on('error', stop);
    child.once('close', (code, why) => {
      clearTimeout(watchdog);
      signal?.removeEventListener('abort', stop);
      if (failed || code !== 0 || why !== null) return reject(generic());
      try {
        const text = new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(chunks, stdoutBytes));
        if (!text.endsWith('\n') || text.indexOf('\n') !== text.length - 1) throw generic();
        resolve(JSON.parse(text));
      } catch { reject(generic()); }
    });
    child.stdin.end(JSON.stringify(request) + '\n');
  });
}

function fileItem(parcel, shape, stat) {
  if (!exactFields(parcel, ['version', 'receipt']) || parcel.version !== VERSION) throw generic();
  const r = parcel.receipt;
  if (!exactFields(r, ['sha256','bytes','returnedBytes','lineCount','truncated','lineRange','content'])
    || typeof r.sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(r.sha256)
    || r.bytes !== Number(stat.size) || !Number.isSafeInteger(r.lineCount) || r.lineCount < 0
    || r.lineCount > r.bytes + 1 || (r.bytes === 0) !== (r.lineCount === 0)
    || !Number.isSafeInteger(r.returnedBytes) || r.returnedBytes < 0 || r.returnedBytes > shape.maxBytes
    || typeof r.truncated !== 'boolean' || typeof r.content !== 'string'
    || Buffer.byteLength(r.content, 'utf8') !== r.returnedBytes || r.content.includes('\0')
    || !exactFields(r.lineRange, ['startLine','endLine','totalLines'])
    || r.lineRange.startLine !== shape.startLine || r.lineRange.totalLines !== r.lineCount
    || r.lineRange.endLine !== (shape.startLine > r.lineCount ? shape.startLine - 1 : Math.min(shape.endLine, r.lineCount))
    || (shape.startLine > r.lineCount && (r.returnedBytes !== 0 || r.truncated))) throw generic();
  return {
    type: 'file', path: shape.leaf, sha256: r.sha256, bytes: r.bytes, returnedBytes: r.returnedBytes,
    lineCount: r.lineCount, truncated: r.truncated,
    ...(r.truncated ? { hint: `Content truncated. Re-call relai_read with startLine/endLine (file has ${r.lineCount} lines).` } : {}),
    lineRange: r.lineRange, content: r.content
  };
}

/** A null return means excluded before native admission, not native failure. */
async function readAdmittedNativeOrdinaryFile(workspace, config, args, request, context, resolveAdmittedPath) {
  const shape = boundedReadShape(workspace, args, request, context);
  // The optional broad direct-filesystem write mode makes configured roots
  // insufficient to rule out package writes. Preserve the legacy reader.
  if (!shape || startupPackage.state === 'absent' || config?.projectAccess?.directFilesystem === true) return null;
  const stats = { bigint: true };
  let root, pinned, source, helper;
  let ownsSlot = false;
  try {
    if (startupPackage.state !== 'pinned' || context.signal?.aborted || active >= MAX_ACTIVE) throw generic();
    active++;
    ownsSlot = true;

    // Re-run the original path/sensitive gate for exactly the one leaf.
    // No user-based path transformation or native path reconstruction.
    const canonicalRoot = fs.realpathSync.native(workspace.path);
    const rootBefore = fs.statSync(canonicalRoot, stats);
    const safe = resolveAdmittedPath(shape.leaf);
    const absolute = path.join(canonicalRoot, shape.leaf);
    if (!safe.primarySource || safe.sourceNumber !== 1 || safe.relativePath !== shape.leaf
      || safe.absolutePath !== absolute || safe.realPath !== absolute) return null;
    root = await open(canonicalRoot, PIN | O_DIRECTORY);
    if (!sameInode(rootBefore, await root.stat(stats))
      || !sameInode(rootBefore, await fs.promises.stat(workspace.path, stats))) throw generic();
    const entry = `${PROC_ROOT}/${root.fd}/${shape.leaf}`;
    // Use O_PATH to inspect without opening a substituted FIFO or device
    // for I/O. Reopening the pinned, validated regular fd cannot follow a
    // caller path. The owner opens it once and never reads its data.
    pinned = await open(entry, PIN);
    const observed = await pinned.stat(stats);
    if (!regular(observed, MAX_FILE)) return null;
    if (!sameFile(observed, await fs.promises.lstat(absolute, stats))) throw generic();
    source = await open(`${PROC_ROOT}/${pinned.fd}`, RO);
    if (!sameFile(observed, await source.stat(stats))) throw generic();
    helper = await verifyPackagedHelper(config);
    const { startLine, endLine, maxBytes } = shape;
    const parcel = await runHelper(helper, source, { version: VERSION, startLine, endLine, maxBytes },
      context.signal, Number(context.deadlineAtMs) || 0);
    if (context.signal?.aborted || (context.deadlineAtMs > 0 && Date.now() >= context.deadlineAtMs)
      || fs.realpathSync.native(workspace.path) !== canonicalRoot
      || !sameInode(rootBefore, await fs.promises.stat(canonicalRoot, stats))
      || !sameFile(observed, await source.stat(stats))
      || !sameFile(observed, await fs.promises.lstat(entry, stats))
      || !sameFile(observed, await fs.promises.lstat(absolute, stats))) throw generic();
    return { item: fileItem(parcel, shape, observed) };
  } catch {
    return { skipped: { path: shape.leaf, reason: generic().message } };
  } finally {
    await Promise.allSettled([helper, source, pinned, root].filter(Boolean).map(handle => handle.close()));
    if (ownsSlot) active--;
  }
}

export { readAdmittedNativeOrdinaryFile };

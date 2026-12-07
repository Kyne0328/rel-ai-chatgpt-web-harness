// The installed local stdio host can delegate a single already admitted
// ordinary-file read. The private helper receives no paths or authority.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { classifySensitivePath } from './safety.js';
import { principalKind } from './mcp/principal.ts';
import { PRINCIPAL_KIND } from './mcp/contracts.ts';

const VERSION = 6;
const MANIFEST_SCHEMA_VERSION = 1;
const PROC_ROOT = '/proc/self/fd';
const PROC_FDINFO = '/proc/self/fdinfo';
const MAX_DEPTH = 8;
const MAX_PATH = 512;
const BASE = fileURLToPath(new URL('../bin/relai-native/linux-x64/', import.meta.url));
const BINARY = path.join(BASE, 'relai-mcp-read');
const MANIFEST = path.join(BASE, 'manifest.json');
const MAX_BINARY = 32 * 1024 * 1024;
const MAX_FILE = 96 * 1024;
const MAX_WHOLE_BYTES = 16 * 1024;
const MAX_OUTPUT = 128 * 1024;
const MAX_MANIFEST = 4096;
const MAX_REPLAY_BYTES = 120 * 1024;
const MAX_REPLAY_METADATA = 1024;
const MAX_HEALTH_BODY = 20 * 1024;
const MAX_PROCESS_ROWS = 512;
const MAX_WORK_SUMMARY_BYTES = 64 * 1024;
const WORK_SUMMARY_KEYS = new Set(['goal', 'summary', 'changes', 'plan', 'validation', 'hostContextSummary', 'current', 'recentEvidence', 'status']);
const PROCESS_PHASES = new Set(['starting', 'running', 'stopping', 'orphaned', 'exited', 'stopped', 'failed']);
const PROCESS_ACTIVE_PHASES = new Set(['starting', 'running', 'stopping', 'orphaned']);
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
    if (!exactFields(record, fields) || record.schemaVersion !== MANIFEST_SCHEMA_VERSION || record.protocol !== VERSION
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
    || args.asResource !== undefined || args.outputRef !== undefined || args.skill !== undefined
    || args.byteOffset !== undefined || args.ranges !== undefined
    || !Array.isArray(args.paths) || args.paths.length !== 1
    || typeof args.paths[0] !== 'string') return null;
  const label = args.paths[0];
  if (label.length > MAX_PATH) return null;
  const parts = label.split('/');
  if (parts.length > MAX_DEPTH || parts.some(part => !/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(part))) return null;
  // No lexical normalization, traversal, or sensitive-path exception is
  // delegated. Each exact root-relative prefix must be ordinary as well.
  let prefix = '';
  for (const part of parts) {
    prefix = prefix ? `${prefix}/${part}` : part;
    if (classifySensitivePath(prefix).sensitive) return null;
  }
  const { startLine, endLine, maxBytes } = args;
  if (startLine === undefined && endLine === undefined) {
    // A whole-file request keeps the original budget and guidance policy.
    // The native lane owns only complete small text; a larger body is
    // excluded before the file descriptor is admitted.
    if (!Number.isFinite(request.maxBytes) || request.maxBytes < 1000
      || !['none', 'compact', 'full'].includes(request.guidanceMode)) return null;
    return { label, parts, whole: true, maxBytes: Math.min(MAX_WHOLE_BYTES, Math.floor(request.maxBytes)) };
  }
  if (request.guidanceMode !== 'none' || args.guidanceMode !== 'none'
    || ![startLine, endLine, maxBytes].every(Number.isSafeInteger)
    || startLine < 1 || endLine < startLine || endLine > 10_000_000
    || endLine - startLine + 1 > 256 || maxBytes < 1000 || maxBytes > 16_384
    || request.maxBytes !== maxBytes) return null;
  return { label, parts, whole: false, startLine, endLine, maxBytes };
}

function runHelper(helper, source, request, signal, deadline, replayData = null) {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) return reject(generic());
    const timeout = deadline > 0 ? Math.min(MAX_MS, deadline - Date.now()) : MAX_MS;
    if (timeout <= 0) return reject(generic());
    // Address the parent-owned pinned ELF without inheriting its fd. Only
    // the admitted file is explicitly inherited, at its agreed fd 3.
    const exec = `/proc/${process.pid}/fd/${helper.fd}`;
    const child = spawn(exec, [], {
      cwd: '/', env: {}, shell: false, stdio: ['pipe', 'pipe', 'pipe', replayData ? 'pipe' : source.fd]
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
    if (replayData) {
      child.stdio[3].on('error', stop);
      child.stdio[3].end(replayData);
    }
    child.stdin.end(JSON.stringify(request) + '\n');
  });
}

function fileItem(parcel, shape, stat, readGuidance) {
  if (!exactFields(parcel, ['version', 'receipt']) || parcel.version !== VERSION) throw generic();
  const r = parcel.receipt;
  const fields = ['sha256','bytes','returnedBytes','lineCount','truncated','content'];
  if (!shape.whole) fields.push('lineRange');
  if (!exactFields(r, fields)
    || typeof r.sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(r.sha256)
    || r.bytes !== Number(stat.size) || !Number.isSafeInteger(r.lineCount) || r.lineCount < 0
    || r.lineCount > r.bytes + 1 || (r.bytes === 0) !== (r.lineCount === 0)
    || !Number.isSafeInteger(r.returnedBytes) || r.returnedBytes < 0 || r.returnedBytes > shape.maxBytes
    || typeof r.truncated !== 'boolean' || typeof r.content !== 'string'
    || Buffer.byteLength(r.content, 'utf8') !== r.returnedBytes || r.content.includes('\0')) throw generic();

  const common = {
    type: 'file', path: shape.label, sha256: r.sha256, bytes: r.bytes, returnedBytes: r.returnedBytes,
    lineCount: r.lineCount, truncated: r.truncated
  };
  if (shape.whole) {
    if (r.truncated || r.returnedBytes !== r.bytes) throw generic();
    // Only pure legacy presentation runs in JavaScript, over the whole
    // already returned text. Neither guidance nor validation reopens it.
    return { ...common, ...readGuidance(shape.label, r.content), content: r.content };
  }
  if (!exactFields(r.lineRange, ['startLine','endLine','totalLines'])
    || r.lineRange.startLine !== shape.startLine || r.lineRange.totalLines !== r.lineCount
    || r.lineRange.endLine !== (shape.startLine > r.lineCount ? shape.startLine - 1 : Math.min(shape.endLine, r.lineCount))
    || (shape.startLine > r.lineCount && (r.returnedBytes !== 0 || r.truncated))) throw generic();
  return {
    ...common,
    ...(r.truncated ? { hint: `Content truncated. Re-call relai_read with startLine/endLine (file has ${r.lineCount} lines).` } : {}),
    lineRange: r.lineRange, content: r.content
  };
}

function sameDirectory(a, b) {
  return a.isDirectory() && b.isDirectory() && sameInode(a, b)
    && a.mode === b.mode && a.uid === b.uid && a.gid === b.gid;
}

function assertLive(context) {
  if (context.signal?.aborted || (context.deadlineAtMs > 0 && Date.now() >= context.deadlineAtMs)) throw generic();
}

async function mountIdentity(handle) {
  // Linux dev/inode alone cannot detect a same-device bind mount. Only
  // inspect kernel fd metadata for this held handle (never source bytes).
  const info = await open(`${PROC_FDINFO}/${handle.fd}`, RO | O_NOFOLLOW);
  try {
    const buffer = Buffer.alloc(1024);
    const { bytesRead } = await info.read(buffer, 0, buffer.length, 0);
    const ids = buffer.subarray(0, bytesRead).toString('ascii').split('\n')
      .filter(line => line.startsWith('mnt_id:')).map(line => line.slice(7).trim());
    if (ids.length !== 1 || !/^[0-9]{1,20}$/.test(ids[0])) throw generic();
    return ids[0];
  } finally {
    await info.close();
  }
}

async function pinNestedParents(root, dirs, parts, rootBefore, mount, context) {
  let parent = root;
  for (const part of parts.slice(0, -1)) {
    assertLive(context);
    // A single previously checked component relative to a held dir fd.
    const entry = `${PROC_ROOT}/${parent.fd}/${part}`;
    const handle = await open(entry, PIN | O_DIRECTORY);
    // Register the handle before awaiting validation so failure closes it.
    const next = { entry, handle, observed: null };
    dirs.push(next);
    const mounted = await handle.stat(statOptions);
    if (mounted.dev !== rootBefore.dev || !sameDirectory(mounted, await fs.promises.lstat(entry, statOptions))
      || await mountIdentity(handle) !== mount) throw generic();
    next.observed = mounted;
    parent = handle;
  }
  return parent;
}

async function assertCurrentNamespace(workspace, canonicalRoot, rootBefore, root, dirs, entry, absolute, observed, mount, context) {
  assertLive(context);
  if (fs.realpathSync.native(workspace.path) !== canonicalRoot
    || !sameDirectory(rootBefore, await root.stat(statOptions))
    || !sameDirectory(rootBefore, await fs.promises.stat(canonicalRoot, statOptions))) throw generic();
  for (const dir of dirs) {
    assertLive(context);
    // Check the current namespace for each held parent, including mounts
    // which might have been attached while the Rust process was running.
    const current = await open(dir.entry, PIN | O_DIRECTORY);
    try {
      if (!sameDirectory(dir.observed, await dir.handle.stat(statOptions))
        || !sameDirectory(dir.observed, await current.stat(statOptions))
        || await mountIdentity(current) !== mount) throw generic();
    } finally {
      await current.close();
    }
  }
  if (!sameFile(observed, await fs.promises.lstat(entry, statOptions))
    || !sameFile(observed, await fs.promises.lstat(absolute, statOptions))) throw generic();
  if (mount !== null) {
    const current = await open(entry, PIN);
    try {
      if (!sameFile(observed, await current.stat(statOptions))
        || await mountIdentity(current) !== mount) throw generic();
    } finally {
      await current.close();
    }
  }
  assertLive(context);
}

/** A null return means excluded before native admission, not native failure. */
async function readAdmittedNativeOrdinaryFile(workspace, config, args, request, context, resolveAdmittedPath, readGuidance) {
  const shape = boundedReadShape(workspace, args, request, context);
  // The optional broad direct-filesystem write mode makes configured roots
  // insufficient to rule out package writes. Preserve the legacy reader.
  if (!shape || startupPackage.state === 'absent' || config?.projectAccess?.directFilesystem === true) return null;
  let root, pinned, source, helper;
  const dirs = [];
  let ownsSlot = false;
  try {
    if (startupPackage.state !== 'pinned' || active >= MAX_ACTIVE) throw generic();
    assertLive(context);
    active++;
    ownsSlot = true;

    // Re-run the existing configured-source/path gate before handing a
    // descriptor to Rust. Already-excluded legacy shapes are untouched.
    const canonicalRoot = fs.realpathSync.native(workspace.path);
    const rootBefore = fs.statSync(canonicalRoot, statOptions);
    const safe = resolveAdmittedPath(shape.label);
    const absolute = path.join(canonicalRoot, ...shape.parts);
    if (!safe.primarySource || safe.sourceNumber !== 1 || safe.relativePath !== shape.label
      || safe.absolutePath !== absolute || safe.realPath !== absolute) return null;
    const expected = fs.lstatSync(absolute, statOptions);
    if (expected.isSymbolicLink()) throw generic();
    if (!regular(expected, shape.whole ? shape.maxBytes : MAX_FILE)) return null;

    root = await open(canonicalRoot, PIN | O_DIRECTORY);
    if (!sameDirectory(rootBefore, await root.stat(statOptions))
      || !sameDirectory(rootBefore, await fs.promises.stat(workspace.path, statOptions))) throw generic();
    const mount = shape.parts.length > 1 ? await mountIdentity(root) : null;
    const parent = await pinNestedParents(root, dirs, shape.parts, rootBefore, mount, context);
    const entry = `${PROC_ROOT}/${parent.fd}/${shape.parts.at(-1)}`;
    // Validate the exact non-link inode without opening an unexpected device or
    // FIFO. After admission, a path/identity change cannot go to the JS reader.
    pinned = await open(entry, PIN);
    const observed = await pinned.stat(statOptions);
    if (!sameFile(expected, observed)
      || (mount !== null && (observed.dev !== rootBefore.dev || await mountIdentity(pinned) !== mount))) throw generic();
    source = await open(`${PROC_ROOT}/${pinned.fd}`, RO);
    if (!sameFile(observed, await source.stat(statOptions))
      || (mount !== null && await mountIdentity(source) !== mount)) throw generic();
    helper = await verifyPackagedHelper(config);
    await assertCurrentNamespace(workspace, canonicalRoot, rootBefore, root, dirs, entry, absolute, observed, mount, context);
    const { startLine, endLine, maxBytes } = shape;
    const requestFrame = shape.whole ? { version: VERSION, mode: 'whole', maxBytes }
      : { version: VERSION, startLine, endLine, maxBytes };
    const parcel = await runHelper(helper, source, requestFrame, context.signal, Number(context.deadlineAtMs) || 0);
    if (!sameFile(observed, await source.stat(statOptions))) throw generic();
    await assertCurrentNamespace(workspace, canonicalRoot, rootBefore, root, dirs, entry, absolute, observed, mount, context);
    return { item: fileItem(parcel, shape, observed, readGuidance) };
  } catch {
    return { skipped: { path: shape.label, reason: generic().message } };
  } finally {
    await Promise.allSettled([helper, source, pinned, ...dirs.map(dir => dir.handle), root].filter(Boolean).map(handle => handle.close()));
    if (ownsSlot) active--;
  }
}

// Callers select from the admitted private checkpoint store. This adapter
// never opens checkpoint paths and a stored digest is not authorization.
function nativeReplayAvailable(config, context) {
  return platformSupported && startupPackage.state !== 'absent'
    && context?.connector === false && context.transportType === 'stdio'
    && principalKind(context.principal) === PRINCIPAL_KIND.STDIO_SESSION
    && !context.workspaceOverride && config?.projectAccess?.directFilesystem !== true;
}

async function projectNativeReplay(record, config, context) {
  const unavailable = () => Error('Native review checkpoint replay unavailable.');
  const { payloadBytes, expectedSha256, requestedId, createdAt, workspaceKey, recordWorkspaceKey } = record;
  if (!nativeReplayAvailable(config, context) || active >= MAX_ACTIVE
    || !Buffer.isBuffer(payloadBytes) || payloadBytes.length < 2 || payloadBytes.length > MAX_REPLAY_BYTES
    || typeof expectedSha256 !== 'string' || !/^[a-f0-9]{64}$/.test(expectedSha256)
    || typeof requestedId !== 'string' || !/^review_[A-Za-z0-9_-]{24,160}$/.test(requestedId)
    || typeof createdAt !== 'string' || Buffer.byteLength(createdAt) > 64
    || typeof workspaceKey !== 'string' || !/^[a-f0-9]{32}$/.test(workspaceKey)
    || workspaceKey !== recordWorkspaceKey) throw unavailable();
  const metadata = Buffer.from(JSON.stringify({ expectedSha256, requestedId, createdAt, workspaceKey, recordWorkspaceKey }));
  if (metadata.length === 0 || metadata.length > MAX_REPLAY_METADATA) throw unavailable();
  let helper, response;
  active++;
  try {
    assertLive(context);
    helper = await verifyPackagedHelper(config);
    const control = { version: VERSION, mode: 'replay', metadataBytes: metadata.length, payloadBytes: payloadBytes.length };
    response = await runHelper(helper, null, control, context.signal, Number(context.deadlineAtMs) || 0,
      Buffer.concat([metadata, payloadBytes]));
    assertLive(context);
  } catch {
    throw unavailable();
  } finally {
    if (helper) await Promise.allSettled([helper.close()]);
    active--;
  }
  if (response?.version !== VERSION || response.mode !== 'replay') throw unavailable();
  if (exactFields(response, ['version', 'mode', 'error']) && response.error === 'integrityMismatch') {
    throw Error(`Review checkpoint ${requestedId} failed its integrity check.`);
  }
  const projected = response.receipt;
  if (!exactFields(response, ['version', 'mode', 'receipt']) || !projected || typeof projected !== 'object'
    || Array.isArray(projected) || projected.checkpointId !== requestedId || projected.createdAt !== createdAt
    || projected.payloadSha256 !== expectedSha256 || projected.replayed !== true) throw unavailable();
  return projected;
}

// The HTTP caller owns target permission, request, redirects and cancellation.
// The helper sees only an already-received, complete bounded response body.
function nativeHttpHealthAvailable(config, context) {
  return nativeReplayAvailable(config, context);
}

async function projectNativeHttpHealth(bodyBytes, config, context) {
  const unavailable = () => Error('Native local health response unavailable.');
  if (!nativeHttpHealthAvailable(config, context) || active >= MAX_ACTIVE
    || !Buffer.isBuffer(bodyBytes) || bodyBytes.length === 0 || bodyBytes.length > MAX_HEALTH_BODY) throw unavailable();
  let helper, response;
  active++;
  try {
    assertLive(context);
    helper = await verifyPackagedHelper(config);
    const control = { version: VERSION, mode: 'probeReceipt', bodyBytes: bodyBytes.length };
    response = await runHelper(helper, null, control, context.signal, Number(context.deadlineAtMs) || 0, bodyBytes);
    assertLive(context);
  } catch {
    throw unavailable();
  } finally {
    if (helper) await Promise.allSettled([helper.close()]);
    active--;
  }
  if (!exactFields(response, ['version', 'mode', 'receipt'])
    || response.version !== VERSION || response.mode !== 'probeReceipt'
    || !exactFields(response.receipt, ['responseBytes', 'title'])
    || response.receipt.responseBytes !== bodyBytes.length || typeof response.receipt.title !== 'string') throw unavailable();
  return response.receipt;
}

// The process owner admits and captures the snapshot before calling this.
// Per-request scope keys correlate that snapshot; they are not credentials.
function nativeProcessListAvailable(config, context) {
  return nativeReplayAvailable(config, context);
}

async function projectNativeProcessList(rows, { status, limit }, config, context) {
  const unavailable = () => Error('Native process list unavailable.');
  const observedMs = Date.now();
  const requestedDeadline = Number(context?.deadlineAtMs) || 0;
  const expiresMs = Math.min(observedMs + MAX_MS, requestedDeadline > 0 ? requestedDeadline : Infinity);
  const goodTime = value => Number.isSafeInteger(value) && value >= 0 && value <= observedMs;
  const phase = status || null;
  if (!nativeProcessListAvailable(config, context) || active >= MAX_ACTIVE || expiresMs <= observedMs
    || !Number.isSafeInteger(limit) || limit < 1 || limit > 500
    || (phase !== null && !PROCESS_ACTIVE_PHASES.has(phase))
    || !Array.isArray(rows) || rows.length > MAX_PROCESS_ROWS
    || rows.some(row => !exactFields(row, ['phase', 'startedMs', 'endedMs'])
      || !PROCESS_PHASES.has(row.phase) || !goodTime(row.startedMs)
      || (row.endedMs !== null && (!goodTime(row.endedMs) || row.endedMs < row.startedMs
        || PROCESS_ACTIVE_PHASES.has(row.phase))))) throw unavailable();
  const scope = { ownerKey: randomBytes(32).toString('hex'), workspaceKey: randomBytes(32).toString('hex') };
  let helper, response;
  active++;
  try {
    assertLive(context);
    helper = await verifyPackagedHelper(config);
    const nowMs = Date.now();
    if (nowMs < observedMs || nowMs >= expiresMs) throw unavailable();
    const body = Buffer.from(JSON.stringify({
      admittedScope: scope, nowMs,
      selection: { phase, includeTerminal:false, terminalOnly:false, limit },
      observation: { state:'observed', scope, observedMs, expiresMs, rows }
    }));
    if (body.length === 0 || body.length > MAX_REPLAY_BYTES) throw unavailable();
    response = await runHelper(helper, null, { version: VERSION, mode:'processList', bodyBytes:body.length },
      context.signal, expiresMs, body);
    assertLive(context);
    const finishedMs = Date.now();
    if (finishedMs < observedMs || finishedMs >= expiresMs) throw unavailable();
  } catch {
    throw unavailable();
  } finally {
    if (helper) await Promise.allSettled([helper.close()]);
    active--;
  }
  const receipt = response?.receipt;
  if (!exactFields(response, ['version', 'mode', 'receipt']) || response.version !== VERSION
    || response.mode !== 'processList' || !exactFields(receipt, ['state', 'observedMs', 'count', 'positions'])
    || receipt.state !== 'observed' || receipt.observedMs !== observedMs || !Array.isArray(receipt.positions)
    || receipt.count !== receipt.positions.length || receipt.count > limit
    || new Set(receipt.positions).size !== receipt.count
    || receipt.positions.some(position => !Number.isSafeInteger(position) || position < 0 || position >= rows.length)) throw unavailable();
  return receipt.positions;
}

// Work authorization, storage recovery and continuity stay in the host.
// Only its bounded summary fields are sent, never a task row or raw output.
function nativeWorkSummaryAvailable(config, context) {
  return nativeReplayAvailable(config, context);
}

async function projectNativeWorkSummary(dtoBytes, config, context) {
  const unavailable = () => Error('Native work summary unavailable.');
  if (!nativeWorkSummaryAvailable(config, context) || active >= MAX_ACTIVE
    || !Buffer.isBuffer(dtoBytes) || dtoBytes.length < 2 || dtoBytes.length > MAX_WORK_SUMMARY_BYTES) throw unavailable();
  let helper, response;
  active++;
  try {
    assertLive(context);
    helper = await verifyPackagedHelper(config);
    const control = { version: VERSION, mode: 'workSummary', bodyBytes: dtoBytes.length };
    response = await runHelper(helper, null, control, context.signal, Number(context.deadlineAtMs) || 0, dtoBytes);
    assertLive(context);
  } catch {
    throw unavailable();
  } finally {
    if (helper) await Promise.allSettled([helper.close()]);
    active--;
  }
  const compact = response?.receipt;
  if (!exactFields(response, ['version', 'mode', 'receipt']) || response.version !== VERSION
    || response.mode !== 'workSummary' || !compact || typeof compact !== 'object' || Array.isArray(compact)
    || !Object.keys(compact).every(key => WORK_SUMMARY_KEYS.has(key))) throw unavailable();
  return compact;
}

export { mountIdentity, nativeHttpHealthAvailable, nativeProcessListAvailable, nativeReplayAvailable,
  nativeWorkSummaryAvailable, projectNativeHttpHealth, projectNativeProcessList, projectNativeReplay,
  projectNativeWorkSummary, readAdmittedNativeOrdinaryFile, sameDirectory, sameFile };

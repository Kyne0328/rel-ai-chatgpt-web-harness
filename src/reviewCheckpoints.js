import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { DurableStateError, readJsonFile, writeJsonAtomic } from './durableState.ts';
import { getStateDir } from './statePaths.js';
import { verifyReviewReplayChecksum } from './bridge/reviewReplayChecksum.js';

import { mountIdentity, nativeReplayAvailable, projectNativeReplay, sameDirectory, sameFile } from './nativeOrdinaryRead.js';

const REVIEW_SCHEMA_VERSION = 1;
const CHECKPOINT_ID_PATTERN = /^review_[A-Za-z0-9_-]{24,160}$/;

function createReviewCheckpoint(workspace, config, review) {
  if (!review || review.ok !== true) throw new Error('Cannot checkpoint an unsuccessful review.');
  const directory = checkpointDirectory(workspace, config);
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  const createdAt = new Date().toISOString();
  const payload = clone(review);
  const payloadSha256 = digest(payload);
  let checkpointId;
  let target;
  do {
    checkpointId = `review_${crypto.randomBytes(24).toString('base64url')}`;
    target = path.join(directory, `${checkpointId}.json`);
  } while (fs.existsSync(target));
  const record = {
    schemaVersion: REVIEW_SCHEMA_VERSION,
    checkpointId,
    workspaceKey: workspaceKey(workspace),
    workspace: workspace.alias,
    createdAt,
    payloadSha256,
    payload
  };
  writeJsonAtomic(target, record, { mode: 0o600 });
  return { ...payload, checkpointId, payloadSha256, createdAt, replayed: false };
}

function replayReviewCheckpoint(workspace, config, checkpointId) {
  const id = validateCheckpointId(checkpointId);
  const target = path.join(checkpointDirectory(workspace, config), `${id}.json`);
  const record = readJsonFile(target, { validate: isReviewRecord });
  if (!record) throw new Error(`Unknown review checkpoint: ${id}`);
  if (record.workspaceKey !== workspaceKey(workspace)) {
    throw new Error(`Review checkpoint ${id} belongs to a different workspace.`);
  }
  return projectLegacyCheckpoint(record, id);
}

// Compatibility receipt shape; the checksum decision is canonical Rust here
// as well as on the detached Linux helper path.
function projectLegacyCheckpoint(record, id) {
  const bytes = Buffer.from(JSON.stringify(record.payload), 'utf8');
  if (!verifyReviewReplayChecksum(bytes, record.payloadSha256)) {
    throw new Error(`Review checkpoint ${id} failed its integrity check.`);
  }
  return {
    ...clone(record.payload),
    checkpointId: id,
    payloadSha256: record.payloadSha256,
    createdAt: record.createdAt,
    replayed: true
  };
}

// The selected helper owns digest verification and projection of the exact bytes
// the issuer hashed. The state namespace and optional Work grant stay in this host.
const RAW_LIMIT = 256 * 1024;
const PAYLOAD_LIMIT = 120 * 1024;
const LINUX_PATH_PIN = 0o10000000 | fs.constants.O_NOFOLLOW;
const DIR_PIN = LINUX_PATH_PIN | fs.constants.O_DIRECTORY;
const BIG = { bigint: true };
const unavailable = () => new Error('Native review checkpoint replay unavailable.');
let replayAdmissions = 0;

function overlaps(a, b) {
  const inside = (root, child) => {
    const relative = path.relative(root, child);
    return relative === '' || !(relative === '..' || relative.startsWith('..' + path.sep) || path.isAbsolute(relative));
  };
  return inside(a, b) || inside(b, a);
}

function checkWorkspaceAndState(workspace, config, stateRoot, root) {
  const configured = config.workspaces[workspace.alias];
  if (!configured || fs.realpathSync.native(configured.path) !== root
    || fs.realpathSync.native(workspace.path) !== root) throw unavailable();
  // No configured source, including a source for a different workspace, may
  // contain this private state store or be contained in it.
  for (const entry of Object.values(config.workspaces)) {
    for (const source of [entry?.path, ...(entry?.sourcePaths || [])]) {
      if (!source) continue;
      const candidate = path.resolve(source);
      if (overlaps(stateRoot, candidate)) throw unavailable();
      try { if (overlaps(stateRoot, fs.realpathSync.native(candidate))) throw unavailable(); }
      catch (error) { if (!['ENOENT', 'ENOTDIR'].includes(error?.code)) throw error; }
    }
  }
}

function privateDirectory(stat, owner, isStore) {
  if (!stat.isDirectory()) return false;
  if (isStore) return stat.uid === owner && (stat.mode & 0o077n) === 0n;
  // A sticky root-owned temp directory is a valid ancestor, not a store.
  return (stat.uid === owner || stat.uid === 0n) &&
    ((stat.mode & 0o022n) === 0n || (stat.uid === 0n && (stat.mode & 0o1000n) !== 0n));
}

function portableJson(value, depth = 0) {
  if (depth > 60) return false;
  if (typeof value === 'string') return value.isWellFormed();
  if (typeof value === 'number') return Number.isSafeInteger(value);
  if (!value || typeof value !== 'object') return true;
  return Object.entries(value).every(([key, child]) => key.isWellFormed() && portableJson(child, depth + 1));
}

async function replayReviewCheckpointAsync(workspace, config, checkpointId, context = {}) {
  const id = validateCheckpointId(checkpointId);
  // Direct callers and unsupported installs keep the original synchronous API.
  if (!/^review_[A-Za-z0-9_-]{32}$/.test(id) || workspace?.directFilesystem || context.workspaceOverride
    || !Object.hasOwn(config?.workspaces || {}, workspace.alias) || !nativeReplayAvailable(config, context)) {
    return replayReviewCheckpoint(workspace, config, id);
  }
  const stateRoot = path.resolve(getStateDir(config));
  const root = fs.realpathSync.native(workspace.path);
  const key = keyForRoot(root);
  const components = stateRoot.split(path.sep).filter(Boolean);
  if (!components.length || components.length > 32 || replayAdmissions >= 4) throw unavailable();
  const directoryCount = components.length;
  components.push('review-checkpoints', key);
  const owner = BigInt(process.geteuid());
  const opened = [];
  const pins = [];
  const alive = () => {
    if (context.signal?.aborted || (context.deadlineAtMs > 0 && Date.now() >= context.deadlineAtMs)) throw unavailable();
  };
  let stateMount;
  async function pin(entry, flags, isDirectory, index) {
    const handle = await fs.promises.open(entry, flags);
    opened.push(handle);
    const stat = await handle.stat(BIG);
    if (isDirectory ? !privateDirectory(stat, owner, index >= directoryCount)
      : (!stat.isFile() || stat.uid !== owner || stat.nlink !== 1n || (stat.mode & 0o077n) !== 0n)) throw unavailable();
    const mount = await mountIdentity(handle);
    if (index === directoryCount) stateMount = mount;
    if (index >= directoryCount && stateMount !== mount) throw unavailable();
    pins.push({ entry, flags, isDirectory, handle, stat, mount });
    return handle;
  }
  async function recheck() {
    alive();
    checkWorkspaceAndState(workspace, config, stateRoot, root);
    for (const item of pins) {
      const current = await fs.promises.open(item.entry, item.flags);
      try {
        const equal = item.isDirectory ? sameDirectory : sameFile;
        if (!equal(item.stat, await current.stat(BIG)) || !equal(item.stat, await item.handle.stat(BIG))
          || item.mount !== await mountIdentity(current)) throw unavailable();
      } finally { await current.close(); }
    }
    alive();
  }
  replayAdmissions++;
  try {
    alive();
    checkWorkspaceAndState(workspace, config, stateRoot, root);
    let parent = await pin(path.sep, DIR_PIN, true, 0);
    for (const [i, part] of components.entries()) {
      parent = await pin(`/proc/self/fd/${parent.fd}/${part}`, DIR_PIN, true, i + 1);
    }
    const handle = await pin(`/proc/self/fd/${parent.fd}/${id}.json`, LINUX_PATH_PIN, false, components.length + 1);
    const { stat } = pins.at(-1);
    await recheck();
    // Older, larger review records are not a native candidate. Preserve the
    // stock receipt but read ONLY the same pinned regular inode, never reopen
    // a pathname in a changed workspace or follow a replacement.
    if (stat.size > BigInt(RAW_LIMIT)) {
      const record = readJsonFile(`/proc/self/fd/${handle.fd}`, { validate: isReviewRecord });
      if (!record || record.workspaceKey !== key) throw new Error(`Review checkpoint ${id} belongs to a different workspace.`);
      const result = projectLegacyCheckpoint(record, id);
      await recheck();
      return result;
    }
    const source = await fs.promises.open(`/proc/self/fd/${handle.fd}`, fs.constants.O_RDONLY | fs.constants.O_NONBLOCK);
    opened.push(source);
    if (!sameFile(stat, await source.stat(BIG)) || await mountIdentity(source) !== stateMount) throw unavailable();
    const bytes = Buffer.alloc(Number(stat.size) + 1);
    let size = 0;
    while (size < bytes.length) {
      const { bytesRead } = await source.read(bytes, size, bytes.length - size, size);
      if (!bytesRead) break;
      size += bytesRead;
    }
    if (size !== Number(stat.size) || !sameFile(stat, await source.stat(BIG))) throw unavailable();
    const invalid = reason => new DurableStateError('DURABLE_STATE_READ_FAILED',
      `State file ${id}.json is unreadable or invalid.`,
      { path: path.join(stateRoot, 'review-checkpoints', key, `${id}.json`), reason, backupAttempted: false });
    let record;
    try { record = JSON.parse(new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes.subarray(0, size))); }
    catch { throw invalid('malformed_json'); }
    if (!isReviewRecord(record)) throw invalid('validation_failed');
    if (record.workspaceKey !== key) throw new Error(`Review checkpoint ${id} belongs to a different workspace.`);
    await recheck();
    // Older aliases, nonobject payloads and values outside the serde contract
    // are explicitly legacy before selection. Do not reinterpret their bytes.
    const eligible = record.checkpointId === id && record.workspace === workspace.alias
      && !Array.isArray(record.payload) && record.payload.ok === true && record.payload.workspace === workspace.alias
      && typeof record.payloadSha256 === 'string'
      && record.createdAt.isWellFormed() && Buffer.byteLength(record.createdAt) <= 64 && portableJson(record.payload);
    const payloadBytes = eligible ? Buffer.from(JSON.stringify(record.payload), 'utf8') : null;
    if (!payloadBytes || payloadBytes.length > PAYLOAD_LIMIT) return projectLegacyCheckpoint(record, id);
    const receipt = await projectNativeReplay({ payloadBytes, expectedSha256: record.payloadSha256, requestedId: id,
      createdAt: record.createdAt, workspaceKey: key, recordWorkspaceKey: record.workspaceKey }, config, context);
    await recheck();
    return receipt;
  } catch (error) {
    if (error?.code === 'ENOENT') throw new Error(`Unknown review checkpoint: ${id}`, { cause: error });
    if (error?.syscall) throw unavailable();
    throw error;
  } finally {
    await Promise.allSettled(opened.map(handle => handle.close()));
    replayAdmissions--;
  }
}

function checkpointDirectory(workspace, config) {
  return path.join(getStateDir(config), 'review-checkpoints', workspaceKey(workspace));
}

function workspaceKey(workspace) {
  let root = path.resolve(String(workspace?.path || ''));
  try { root = fs.realpathSync(root); } catch {}
  return keyForRoot(root);
}

function keyForRoot(root) {
  const normalized = process.platform === 'win32' ? root.toLowerCase() : root;
  return crypto.createHash('sha256').update(normalized).digest('hex').slice(0, 32);
}

function validateCheckpointId(value) {
  const id = String(value || '').trim();
  if (!CHECKPOINT_ID_PATTERN.test(id)) throw new Error('Invalid review checkpointId.');
  return id;
}

function isReviewRecord(value) {
  return Boolean(value
    && value.schemaVersion === REVIEW_SCHEMA_VERSION
    && CHECKPOINT_ID_PATTERN.test(String(value.checkpointId || ''))
    && /^[a-f0-9]{32}$/.test(String(value.workspaceKey || ''))
    && /^[a-f0-9]{64}$/.test(String(value.payloadSha256 || ''))
    && typeof value.createdAt === 'string'
    && value.payload
    && typeof value.payload === 'object');
}

function digest(value) {
  return crypto.createHash('sha256').update(JSON.stringify(value)).digest('hex');
}

function clone(value) {
  return JSON.parse(JSON.stringify(value));
}

export { createReviewCheckpoint, replayReviewCheckpoint, replayReviewCheckpointAsync };

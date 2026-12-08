import { debuglog } from 'node:util';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const STATE_VERSION = 1;
const promotions = new WeakMap();
const STATE_FILE = 'openai-tunnel-credentials.json';

function createTunnelCredentialStore({
  stateDir = process.env.REL_AI_MCP_STATE_DIR || path.join(os.homedir(), '.rel-ai-mcp'),
  safeStorage, nativeWindows = false
} = {}) {
  requireSafeStorage(safeStorage);
  const filePath = path.join(path.resolve(String(stateDir)), STATE_FILE);

  const windows = windowsTunnelProtector(nativeWindows, stateDir);

  function status() {
    if (!fs.existsSync(filePath)) return { apiKeyConfigured: false };
    try {
      const disk = JSON.parse(fs.readFileSync(filePath, 'utf8'));
      validateDiskState(disk);
      return { apiKeyConfigured: recordConfigured(disk.encryptedApiKey, windows) };
    } catch {
      return { apiKeyConfigured: false };
    }
  }

  function getApiKey() {
    if (!fs.existsSync(filePath)) return '';
    try {
      const disk = JSON.parse(fs.readFileSync(filePath, 'utf8'));
      validateDiskState(disk);
      const decrypted = loadRecord(safeStorage, windows, '', disk.encryptedApiKey);
      return normalizeApiKey(decrypted);
    } catch (error) {
      throw new Error('OpenAI tunnel runtime key is unreadable. Enter it again in Connection settings with your OS keyring unlocked.', { cause: error });
    }
  }

  function setApiKey(value) {
    const apiKey = normalizeApiKey(value);
    const encoded = saveRecord(safeStorage, windows, '', apiKey);
    writeState(filePath, {
      version: STATE_VERSION,
      encryptedApiKey: encoded
    });
    return { apiKeyConfigured: true };
  }

  function installPromotion(ticket) {
    const record = ticket && promotions.get(ticket);
    if (!record || record.root !== path.resolve(stateDir) || !recordConfigured(record.encoded, windows)) {
      throw new Error('This stored connection cannot be promoted.');
    }
    writeState(filePath, { version: STATE_VERSION, encryptedApiKey: record.encoded });
  }

  function clear() {
    fs.rmSync(filePath, { force: true });
    return { apiKeyConfigured: false };
  }

  // Internal rollback evidence stays encrypted, including an unreadable record.
  function capture() {
    return fs.existsSync(filePath) ? fs.readFileSync(filePath) : null;
  }

  function restore(snapshot) {
    if (snapshot === null) clear();
    else {
      if (!Buffer.isBuffer(snapshot)) throw new TypeError('Encrypted credential snapshot is required.');
      writeStateBytes(filePath, snapshot);
    }
    const actual = capture();
    if (snapshot === null ? actual !== null : !actual?.equals(snapshot)) throw new Error('Previous tunnel credential was not restored.');
  }

  return Object.freeze({ status, getApiKey, setApiKey, installPromotion, clear, capture, restore, statePath: () => filePath });
}

function normalizeApiKey(value) {
  const text = String(value || '').trim();
  if (text.length < 12 || text.length > 4096 || /\s/.test(text) || hasControlCharacter(text)) {
    throw new Error('OpenAI tunnel runtime API key is invalid.');
  }
  return text;
}

function hasControlCharacter(value) {
  return [...String(value || '')].some(character => {
    const code = character.codePointAt(0);
    return code <= 0x1f || code === 0x7f;
  });
}

function validateDiskState(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Credential document is invalid.');
  if (value.version !== STATE_VERSION || typeof value.encryptedApiKey !== 'string' || !value.encryptedApiKey) {
    throw new Error('Credential document fields are invalid.');
  }
}

function writeState(filePath, disk) {
  writeStateBytes(filePath, Buffer.from(`${JSON.stringify(disk, null, 2)}\n`, 'utf8'));
}

function writeStateBytes(filePath, bytes) {
  const directory = path.dirname(filePath);
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  const temporary = `${filePath}.${process.pid}.${Date.now()}.tmp`;
  try {
    fs.writeFileSync(temporary, bytes, { mode: 0o600, flag: 'wx' });
    try { fs.chmodSync(temporary, 0o600); } catch {}
    fs.renameSync(temporary, filePath);
    try { fs.chmodSync(filePath, 0o600); } catch {}
  } finally {
    fs.rmSync(temporary, { force: true });
  }
}

function requireSafeStorage(safeStorage) {
  if (!safeStorage || typeof safeStorage.isEncryptionAvailable !== 'function' || typeof safeStorage.encryptString !== 'function' || typeof safeStorage.decryptString !== 'function') {
    throw new TypeError('Electron safeStorage is required.');
  }
}

// Check the selected provider at the point of use, after Electron is ready.
// isEncryptionAvailable() alone can also describe the Linux basic-text store.
const LINUX_KEYRINGS = new Set(['gnome_libsecret', 'kwallet', 'kwallet5', 'kwallet6']);
// Pinned Electron 45's synchronous Linux API can decrypt both historical
// v10 (basic store) and v11 (system keyring). Switching provider must never
// silently reuse a weak old record, even after an OS keyring becomes available.
// Other OSes use different envelopes (including secure v10); do not inspect them.
function isKeyringEnvelope(bytes) {
  return bytes.length > 0 && (process.platform !== 'linux' ||
    (bytes.length > 3 && bytes[0] === 0x76 && bytes[1] === 0x31 && bytes[2] === 0x31));
}

function sealEnvelope(safeStorage, value) {
  const bytes = safeStorage.encryptString(value);
  if (!(bytes instanceof Uint8Array) || !isKeyringEnvelope(bytes)) {
    throw new Error('Secure storage did not return an OS-keyring credential. Unlock your OS keyring and enter the key again in Connection settings.');
  }
  return bytes;
}

function openEnvelope(safeStorage, encoded) {
  const bytes = Buffer.from(encoded, 'base64');
  if (!isKeyringEnvelope(bytes)) throw new Error('Enter the runtime API key again in Connection settings.');
  return safeStorage.decryptString(bytes);
}

function ensureEncryptionAvailable(safeStorage, platform = process.platform) {
  if (platform === 'linux' && !LINUX_KEYRINGS.has(safeStorage.getSelectedStorageBackend?.())) {
    throw new Error('Secure storage requires an OS keyring. Enable and unlock GNOME Keyring or KWallet, restart Rel.AI without --password-store=basic, then enter the runtime API key again in Connection settings.');
  }
  if (!safeStorage.isEncryptionAvailable()) throw new Error('Secure storage is unavailable. Unlock your OS keyring and retry in Connection settings.');
}

// The only recipient of an unsealed key is the existing trusted launcher.
// No renderer/public MCP route, generic executable, protection API, file path
// parameter or caller-supplied provider. Old untagged Electron records have a
// distinct decoder. A tagged record NEVER retries with Electron.
const NATIVE_PREFIX = 'win-user-dpapi-v2:';
const MAX_SEALED = 32768;
const childDebug = debuglog('child_process');
const UNAVAILABLE = 'Windows tunnel credential unavailable. Enter the runtime API key again in Connection settings.';
function isNativeRecord(record) { return typeof record === 'string' && record.startsWith(NATIVE_PREFIX); }
function nativeBytes(record) {
  if (!isNativeRecord(record)) throw new Error(UNAVAILABLE);
  const text = record.slice(NATIVE_PREFIX.length);
  if (!text || text.length > 4 * Math.ceil(MAX_SEALED / 3)) throw new Error(UNAVAILABLE);
  const bytes = Buffer.from(text, 'base64');
  if (!bytes.length || bytes.length > MAX_SEALED || bytes.toString('base64') !== text) throw new Error(UNAVAILABLE);
  return bytes;
}
function recordConfigured(record, windows) {
  if (isNativeRecord(record)) {
    try { return Boolean(windows) && nativeBytes(record).length > 0; } catch { return false; }
  }
  if (typeof record !== 'string' || record.includes(':')) return false;
  const bytes = Buffer.from(record, 'base64');
  return (!windows || ['v10', 'v11'].includes(bytes.toString('latin1', 0, 3))) && isKeyringEnvelope(bytes);
}
function saveRecord(safeStorage, windows, slot, key) {
  if (windows) return windows.seal(slot, key);
  ensureEncryptionAvailable(safeStorage);
  return Buffer.from(sealEnvelope(safeStorage, key)).toString('base64');
}
function loadRecord(safeStorage, windows, slot, record) {
  if (isNativeRecord(record)) {
    if (!windows) throw new Error(UNAVAILABLE);
    return windows.open(slot, record);
  }
  if (!recordConfigured(record, windows)) throw new Error('Unreadable credential. Enter the runtime API key again in Connection settings.');
  ensureEncryptionAvailable(safeStorage);
  return openEnvelope(safeStorage, record);
}
function promotionFor(safeStorage, windows, stateDir, slot, encoded) {
  if (isNativeRecord(encoded)) {
    if (!windows) throw new Error(UNAVAILABLE);
    encoded = windows.rebind(slot, '', encoded);
  } else {
    // Confirm the old store can still open the selected record. Keep its exact
    // ciphertext instead of treating an existing legacy key as a re-entry.
    normalizeApiKey(loadRecord(safeStorage, windows, slot, encoded));
  }
  const ticket = Object.freeze({});
  promotions.set(ticket, { root: path.resolve(stateDir), encoded });
  return ticket;
}
function windowsTunnelProtector(enabled, stateDir) {
  if (!enabled) return null;
  if (process.platform !== 'win32' || !path.isAbsolute(process.resourcesPath || '')) throw new Error(UNAVAILABLE);
  const directory = path.join(process.resourcesPath, 'bin', 'relai-native', 'desktop-backend');
  const executable = path.join(directory, 'relai-mcp.exe');
  const root = path.resolve(stateDir);
  function profile(create) {
    if (create) fs.mkdirSync(root, { recursive: true, mode: 0o700 });
    const canonical = fs.realpathSync.native(root);
    const stat = fs.statSync(canonical, { bigint: true });
    if (!stat.isDirectory() || !stat.ino) throw new Error(UNAVAILABLE);
    return createHash('sha256').update('com.relai.mcp:desktop-profile:v2\0')
      .update(String(stat.dev)).update(':').update(String(stat.ino)).update('\0')
      .update(canonical).digest();
  }
  function exchange(op, slot, target, bytes) {
    let input, child;
    try {
      // Node logs spawnSync options, including its input Buffer, when this
      // diagnostic is enabled. Never hand it a secret, even for a failed spawn.
      if (childDebug.enabled) throw new Error(UNAVAILABLE);
      const valid = s => s === '' || (typeof s === 'string' && /^tunnel_[A-Za-z0-9_-]{8,200}$/u.test(s));
      if (!valid(slot) || !valid(target) || bytes.length === 0 || bytes.length > MAX_SEALED) throw new Error(UNAVAILABLE);
      const id = profile(op === 1);
      input = Buffer.alloc(43 + slot.length + target.length + bytes.length);
      input.write('RVK2', 0, 'ascii'); input[4] = op; id.copy(input, 5);
      input[37] = slot.length; input[38] = target.length; input.writeUInt32LE(bytes.length, 39);
      input.write(slot + target, 43, 'ascii'); bytes.copy(input, 43 + slot.length + target.length);
      const env = {};
      for (const name of ['SystemRoot', 'WINDIR', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA']) {
        if (process.env[name]) env[name] = process.env[name];
      }
      child = spawnSync(executable, ['--desktop-tunnel-key'], { input, cwd: directory, env,
        shell: false, windowsHide: true, stdio: ['pipe','pipe','ignore'], timeout: 8000, maxBuffer: MAX_SEALED + 9 });
      const output = child.stdout;
      if (child.error || child.status !== 0 || !Buffer.isBuffer(output) || output.length < 10 ||
        output.toString('latin1', 0, 4) !== 'RVK2' || output[4] !== op || output.readUInt32LE(5) !== output.length - 9 ||
        (op === 2 && output.length > 9 + 16384) || !profile(false).equals(id)) throw new Error(UNAVAILABLE);
      return op === 2 ? normalizeApiKey(new TextDecoder('utf-8', { fatal:true }).decode(output.subarray(9))) :
        NATIVE_PREFIX + output.subarray(9).toString('base64');
    } catch { throw new Error(UNAVAILABLE); }
    finally { bytes.fill(0); input?.fill(0); child?.stdout?.fill(0); }
  }
  return Object.freeze({
    seal: (slot, key) => exchange(1, slot, '', Buffer.from(key, 'utf8')),
    open: (slot, sealed) => exchange(2, slot, '', nativeBytes(sealed)),
    rebind: (old, next, sealed) => exchange(3, old, next, nativeBytes(sealed))
  });
}

export { createTunnelCredentialStore, ensureEncryptionAvailable, isNativeRecord, normalizeApiKey, recordConfigured, loadRecord, promotionFor, requireSafeStorage, saveRecord, windowsTunnelProtector };

import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const STATE_VERSION = 1;
const STATE_FILE = 'openai-tunnel-credentials.json';

function createTunnelCredentialStore({
  stateDir = process.env.REL_AI_MCP_STATE_DIR || path.join(os.homedir(), '.rel-ai-mcp'),
  safeStorage
} = {}) {
  requireSafeStorage(safeStorage);
  const filePath = path.join(path.resolve(String(stateDir)), STATE_FILE);

  function status() {
    if (!fs.existsSync(filePath)) return { apiKeyConfigured: false };
    try {
      const disk = JSON.parse(fs.readFileSync(filePath, 'utf8'));
      validateDiskState(disk);
      return { apiKeyConfigured: isKeyringEnvelope(Buffer.from(disk.encryptedApiKey, 'base64')) };
    } catch {
      return { apiKeyConfigured: false };
    }
  }

  function getApiKey() {
    if (!fs.existsSync(filePath)) return '';
    ensureEncryptionAvailable(safeStorage);
    try {
      const disk = JSON.parse(fs.readFileSync(filePath, 'utf8'));
      validateDiskState(disk);
      const decrypted = openEnvelope(safeStorage, disk.encryptedApiKey);
      return normalizeApiKey(decrypted);
    } catch (error) {
      throw new Error('OpenAI tunnel runtime key is unreadable. Enter it again in Connection settings with your OS keyring unlocked.', { cause: error });
    }
  }

  function setApiKey(value) {
    const apiKey = normalizeApiKey(value);
    ensureEncryptionAvailable(safeStorage);
    const encrypted = sealEnvelope(safeStorage, apiKey);
    writeState(filePath, {
      version: STATE_VERSION,
      encryptedApiKey: Buffer.from(encrypted).toString('base64')
    });
    return { apiKeyConfigured: true };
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

  return Object.freeze({ status, getApiKey, setApiKey, clear, capture, restore, statePath: () => filePath });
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

export { createTunnelCredentialStore, ensureEncryptionAvailable, isKeyringEnvelope, normalizeApiKey, openEnvelope, requireSafeStorage, sealEnvelope };

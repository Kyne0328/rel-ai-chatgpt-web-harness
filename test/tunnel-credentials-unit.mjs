import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createTunnelCredentialStore, ensureEncryptionAvailable, normalizeApiKey } from '../electron/tunnel-credentials.js';

import { createTunnelConnectionStore } from '../electron/tunnel-connections.js';

const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-tunnel-credentials-'));
const safeStorage = {
  getSelectedStorageBackend: () => 'gnome_libsecret', isEncryptionAvailable: () => true,
  encryptString: value => Buffer.from(`v11encrypted:${value}`, 'utf8'),
  decryptString: value => Buffer.from(value).toString('utf8').replace(/^v11encrypted:/, '')
};

try {
  const store = createTunnelCredentialStore({ stateDir, safeStorage });
  assert.deepEqual(store.status(), { apiKeyConfigured: false });
  assert.equal(store.getApiKey(), '');
  const key = 'sk-runtime-example-123456789';
  assert.deepEqual(store.setApiKey(key), { apiKeyConfigured: true });
  assert.equal(store.getApiKey(), key);
  assert.deepEqual(store.status(), { apiKeyConfigured: true });
  assert.doesNotMatch(fs.readFileSync(store.statePath(), 'utf8'), new RegExp(key));
  assert.throws(() => normalizeApiKey('bad key'), /invalid/i);
  assert.deepEqual(store.clear(), { apiKeyConfigured: false });
  assert.equal(store.getApiKey(), '');
  for (const provider of ['gnome_libsecret', 'kwallet', 'kwallet5', 'kwallet6']) {
    ensureEncryptionAvailable({ ...safeStorage, getSelectedStorageBackend: () => provider }, 'linux');
  }
  ensureEncryptionAvailable({ isEncryptionAvailable: () => true }, 'win32');
  for (const backend of ['basic_text', 'unknown', 'future-provider', undefined]) {
    assert.throws(() => ensureEncryptionAvailable({
      isEncryptionAvailable: () => true, getSelectedStorageBackend: () => backend
    }, 'linux'), /keyring.*enter.*Connection settings/i);
  }
  // No OS or session vault is touched. Stale weak records survive unchanged
  // for explicit owner replacement; merely switching providers never reads them.
  if (process.platform === 'linux') {
    let backend = 'gnome_libsecret';
    let decrypted = 0, encrypted = 0;
    const provider = { ...safeStorage, getSelectedStorageBackend: () => backend,
      encryptString: key => { encrypted++; return safeStorage.encryptString(key); },
      decryptString: value => { decrypted++; return safeStorage.decryptString(value); } };
    const primary = createTunnelCredentialStore({ stateDir, safeStorage: provider });
    const others = createTunnelConnectionStore({ stateDir, safeStorage: provider });
    const id = 'tunnel_fixtureaccount';
    primary.setApiKey(key);
    others.upsert({ tunnelId: id, apiKey: key });
    let before = [primary, others].map(s => fs.readFileSync(s.statePath()));
    backend = 'basic_text';
    assert.throws(() => primary.getApiKey(), /keyring/i);
    assert.throws(() => primary.setApiKey(key), /keyring/i);
    assert.throws(() => others.upsert({ tunnelId: id, apiKey: key }), /keyring/i);
    assert.equal(others.runtimeConnections()[0].credentialError, true);
    assert.equal(encrypted, 2); assert.equal(decrypted, 0);
    assert.deepEqual([primary, others].map(s => fs.readFileSync(s.statePath())), before);
    backend = 'kwallet6';
    for (const store of [primary, others]) {
      const doc = JSON.parse(fs.readFileSync(store.statePath(), 'utf8'));
      (doc.connections?.[0] ?? doc).encryptedApiKey = Buffer.from('v10opaque-fixture').toString('base64');
      fs.writeFileSync(store.statePath(), JSON.stringify(doc));
    }
    before = [primary, others].map(s => fs.readFileSync(s.statePath()));
    assert.equal(primary.status().apiKeyConfigured, false);
    assert.equal(others.list()[0].apiKeyConfigured, false);
    assert.throws(() => primary.getApiKey(), /enter it again/i);
    assert.equal(others.runtimeConnections()[0].credentialError, true);
    assert.equal(decrypted, 0);
    assert.deepEqual([primary, others].map(s => fs.readFileSync(s.statePath())), before);
    provider.encryptString = () => Buffer.from('v10unacceptable');
    assert.throws(() => primary.setApiKey(key), /OS-keyring credential/i);
    assert.throws(() => others.upsert({ tunnelId: id, apiKey: key }), /OS-keyring credential/i);
    assert.deepEqual([primary, others].map(s => fs.readFileSync(s.statePath())), before);
    provider.encryptString = safeStorage.encryptString;
    primary.setApiKey(key); others.upsert({ tunnelId: id, apiKey: key });
    assert.equal(primary.getApiKey(), key);
    assert.equal(others.runtimeConnections()[0].apiKey, key);
  }
  console.log('tunnel-credentials-unit: ok');
} finally {
  fs.rmSync(stateDir, { recursive: true, force: true });
}

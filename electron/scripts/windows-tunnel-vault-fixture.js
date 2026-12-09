// Native Windows/Electron CI only. Invoke with the isolated runner script.
// Never selects an existing application profile, starts a tunnel or contacts a service.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { app, safeStorage } from 'electron';
import { createTunnelCredentialStore } from '../tunnel-credentials.js';
import { createTunnelConnectionStore } from '../tunnel-connections.js';

async function run() {
  assert.equal(process.platform, 'win32');
  const root = process.env.RELAI_TUNNEL_VAULT_CI_FIXTURE;
  const tmp = process.env.RUNNER_TEMP;
  assert.ok(root && tmp && path.dirname(root) === tmp && /^relai-vault-[a-f0-9]{32}$/u.test(path.basename(root)));
  const phase = name => fs.writeFileSync(path.join(root, 'phase-' + name), '', {flag:'wx'});
  phase('entered');
  const home = path.join(root, 'chrome');
  app.setPath('userData',home); app.setPath('sessionData',home);
  assert.equal(path.resolve(app.getPath('userData')).toLowerCase(), path.resolve(home).toLowerCase());
  await app.whenReady();
  phase('ready');
  assert.ok(safeStorage.isEncryptionAvailable());
  const stateDir = path.join(root, 'private-state');
  assert.equal(fs.existsSync(stateDir), false);
  const opts = { stateDir, safeStorage };
  const legacy = createTunnelCredentialStore(opts), oldPeers = createTunnelConnectionStore(opts);
  const primaryKey = crypto.randomBytes(48).toString('hex'), nextKey = crypto.randomBytes(55).toString('hex');
  const peerKey = crypto.randomBytes(38).toString('hex');
  const A='tunnel_AlphaFixture', B='tunnel_alphaFixture', C='tunnel_RenamedFixture';
  legacy.setApiKey(primaryKey);
  oldPeers.upsert({tunnelId:A, apiKey:peerKey}); oldPeers.upsert({tunnelId:B, apiKey:primaryKey});
  const legacySnapshot = legacy.capture(), peerFile = oldPeers.statePath();
  const legacyPeers = fs.readFileSync(peerFile);
  const native = { ...opts, nativeWindows: true };
  const primary = createTunnelCredentialStore(native), peers = createTunnelConnectionStore(native);
  // Read a bona-fide safeStorage record from this synthetic Electron profile.
  assert.ok(primary.getApiKey()===primaryKey);
  assert.ok(peers.runtimeConnections().every(p=>p.apiKey && !p.credentialError));
  assert.ok(primary.capture().equals(legacySnapshot) && fs.readFileSync(peerFile).equals(legacyPeers));
  const unchangedB = JSON.parse(legacyPeers).connections.find(x=>x.tunnelId===B).encryptedApiKey;
  const promotedLegacy=peers.firstForPromotion();
  assert.ok(!('apiKey' in promotedLegacy) && JSON.stringify(promotedLegacy.ticket)==='{}');
  primary.installPromotion(promotedLegacy.ticket);
  assert.ok(JSON.parse(primary.capture()).encryptedApiKey === JSON.parse(legacyPeers).connections[0].encryptedApiKey);
  primary.restore(legacySnapshot);
  primary.setApiKey(nextKey); peers.upsert({tunnelId:A,apiKey:peerKey});
  const envelope=()=>JSON.parse(fs.readFileSync(primary.statePath())).encryptedApiKey;
  const sealed=envelope();
  assert.ok(sealed.startsWith('win-user-dpapi-v2:'));
  assert.ok(JSON.parse(fs.readFileSync(peerFile)).connections.find(x=>x.tunnelId===B).encryptedApiKey===unchangedB);
  const promotedNative=peers.firstForPromotion();
  const savedPrimary=primary.capture();
  primary.installPromotion(promotedNative.ticket);
  assert.ok(primary.getApiKey()===peerKey);
  primary.restore(savedPrimary);
  let fallbacks=0;
  const forbidden=()=>{ fallbacks++; throw new Error('legacy provider must not run'); };
  const nativeOnly={...native,safeStorage:{isEncryptionAvailable:forbidden,encryptString:forbidden,decryptString:forbidden}};
  const locked=createTunnelCredentialStore(nativeOnly);
  assert.ok(locked.getApiKey()===nextKey);
  assert.equal(fallbacks,0);
  // Rollback is still the exact old encrypted bytes, even if unreadable.
  primary.restore(legacySnapshot); assert.ok(primary.capture().equals(legacySnapshot) && primary.getApiKey()===primaryKey);
  primary.setApiKey(nextKey); const good=primary.capture();
  // No fallback/partial plaintext for a foreign profile or wrong native slot.
  const foreign=createTunnelCredentialStore({...nativeOnly,stateDir:path.join(root,'other-profile')});
  foreign.restore(good);
  assert.throws(()=>foreign.getApiKey(),/unreadable/);
  const peerDoc=JSON.parse(fs.readFileSync(peerFile)), one=peerDoc.connections.find(x=>x.tunnelId===A);
  const nativeA=one.encryptedApiKey;
  one.encryptedApiKey=sealed; fs.writeFileSync(peerFile,JSON.stringify(peerDoc));
  let bad=peers.runtimeConnections().find(x=>x.tunnelId===A);assert.ok(bad.credentialError===true && !('apiKey' in bad));
  one.encryptedApiKey=nativeA; fs.writeFileSync(peerFile,JSON.stringify(peerDoc));
  peers.upsert({originalTunnelId:A,tunnelId:C,label:'Renamed'});
  assert.ok(peers.runtimeConnections().find(x=>x.tunnelId===C).apiKey===peerKey);
  const renamed=JSON.parse(fs.readFileSync(peerFile));
  renamed.connections.find(x=>x.tunnelId===C).encryptedApiKey=nativeA;
  fs.writeFileSync(peerFile,JSON.stringify(renamed));
  bad=peers.runtimeConnections().find(x=>x.tunnelId===C);assert.ok(bad.credentialError===true && !('apiKey' in bad));
  // A damaged native envelope may be replaced, but never sent to the legacy decoder.
  const damaged=JSON.parse(good);
  const prefix='win-user-dpapi-v2:', blob=Buffer.from(damaged.encryptedApiKey.slice(prefix.length),'base64');
  blob[blob.length-1]^=0xff;damaged.encryptedApiKey=prefix+blob.toString('base64');
  fs.writeFileSync(primary.statePath(),JSON.stringify(damaged));
  const damagedBytes=primary.capture();
  assert.throws(()=>locked.getApiKey(),/unreadable/);assert.equal(fallbacks,0);
  locked.setApiKey(nextKey);assert.ok(locked.getApiKey()===nextKey);
  locked.restore(damagedBytes);assert.ok(locked.capture().equals(damagedBytes));
  locked.restore(good); assert.ok(locked.getApiKey()===nextKey);
  const max='q'.repeat(4096);
  locked.setApiKey(max);assert.ok(locked.getApiKey()===max);
  for(const file of [primary.statePath(),peerFile,foreign.statePath()]) {
    const text=fs.readFileSync(file,'utf8');
    for(const key of [primaryKey,nextKey,peerKey,max]) assert.ok(!text.includes(key));
  }
  assert.equal(fallbacks,0);
  phase('passed');
}

// Electron emits ready after its ESM entry returns. Do not await run() at module scope.
void run().then(() => {
  console.log('Windows current-user tunnel vault: legacy reads, explicit replacement, private roundtrip, slot/profile isolation, rename, and exact rollback passed.');
  app.exit(0);
}, error => {
  // Do not serialize causes or observed values into CI logs.
  console.error('Windows tunnel vault fixture failed: '+String(error?.stack||'').split('\n').slice(1,3).join(' ').replace(/[\r\n]/g,' '));
  app.exit(1);
});

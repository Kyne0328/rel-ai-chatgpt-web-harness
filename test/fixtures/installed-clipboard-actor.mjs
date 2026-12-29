import assert from 'node:assert/strict';
import { PassThrough, Writable } from 'node:stream';
import { createInstalledClipboardOwner } from '../../electron/installed-clipboard-actor.js';

const sha256 = 'a'.repeat(64);
const pin = { size: 19, sha256 };
const encoded = val => Buffer.from(JSON.stringify(val) + '\n');

function fixture({
  mode = 'ok', pinBytes = encoded(pin), active = true, attested = true, portable = false, windowsPackage = false
} = {}) {
  const records = [];
  let claims = 0;
  let disposed = false;
  let request;
  const input = new PassThrough();
  function reply(message) {
    const wire = encoded(message);
    queueMicrotask(() => {
      const accent = wire.indexOf(0xf0);
      const split = accent < 0 ? 9 : accent + 1;
      input.write(wire.subarray(0, split));
      input.write(wire.subarray(split));
    });
  }
  function result() {
    const write = request.action === 'clipboard_write';
    const known = {
      phase: 'result', requestId: request.requestId, ok: true,
      result: { ok: true, platform: 'win32', ...(!write ? {text: 'synthetic é漢 🖇'} : {}) }
    };
    return {
      phase: 'retired', requestId: request.requestId, retired: mode !== 'unretired',
      terminal: ['unretired', 'unknown'].includes(mode) ? null : known,
      ...(!['unretired', 'unknown'].includes(mode) ? {
        worker: { pid: 42, sha256: mode === 'bad-worker' ? 'b'.repeat(64) : sha256 }
      } : {})
    };
  }
  let checks = 0;
  const output = new Writable({
    write(bytes, _encoding, done) {
      const msg = JSON.parse(bytes);
      records.push(msg);
      if (msg.phase === 'portableClose') {
        if (mode === 'close-eof') queueMicrotask(() => input.end());
        else reply({ phase:'portableClosing', intent:mode === 'close-intent' ? 'different' : msg.intent,
          requestId: mode === 'close-id' ? 'stale' : msg.requestId });
      } else if (msg.version === 1) {
        request = msg;
        if (mode === 'bad-frame') {
          queueMicrotask(() => input.write(Buffer.from([0xff, 0x0a])));
        } else reply({ phase: mode === 'wrong-phase' ? 'started' : 'recheck', requestId: msg.requestId });
      } else if (msg.phase === 'recheck' && msg.ok) {
        checks++;
        if (checks % 2 === 1) reply({ phase: 'started', requestId: request.requestId });
        else reply(result());
      } else if (msg.phase === 'started' && msg.ok) {
        if (mode === 'eof') queueMicrotask(() => input.end());
        else if (mode !== 'revoked') reply({ phase: 'recheck', requestId: request.requestId });
      } else if (msg.phase === 'cancel' || (msg.phase === 'recheck' && !msg.ok)) {
        if (mode === 'revoked') reply({ phase: 'retired', requestId: request.requestId, retired: true, terminal: null });
      }
      done();
    }
  });
  const owner = createInstalledClipboardOwner({
    app: { getAppPath: () => '/owned/test/app.asar', isPackaged: windowsPackage },
    portable,
    platform: windowsPackage ? 'win32' : 'linux',
    activationExecPath: active && !portable ? 'verified-installed-layout' : null,
    utilityConfigPath: 'C:\\RelaiTest\\config.json',
    files: {
      statSync: () => {
        if (pinBytes === null) throw new Error('ENOENT');
        return { isFile: () => true, size: pinBytes.length };
      },
      readFileSync: () => pinBytes
    },
    claim: async received => {
      claims++;
      assert.equal(received.portable, portable);
      assert.deepEqual(received.packagedPin, pin);
      assert.equal(received.utilityConfigPath, 'C:\\RelaiTest\\config.json');
      return attested ? {
        required: true, endpoint: {
          input, output, isLive: () => !disposed, dispose() { disposed = true; input.pause(); }
        }
      } : { required: true };
    }
  });
  return { owner, records, input, output, claims: () => claims, disposed: () => disposed };
}

async function verifyInstalledClipboardExecutor() {
  const read = { action: 'clipboard_read', workspace: 'fixture' };
  const write = { action: 'clipboard_write', workspace: 'fixture', text: 'owned value' };
  const grant = { recheck: async () => {}, started: async () => {} };
  assert.equal(fixture({ active: false, pinBytes: Buffer.from('broken') }).owner, null);
  assert.equal(fixture({ active: false, windowsPackage: true, pinBytes: Buffer.from('null\n') }).owner, null,
    'the ordinary null-pin Windows build check keeps its legacy owner');
  assert.deepEqual(fixture({ pinBytes: Buffer.from('null\n') }).owner, {}, 'an installed split cannot downgrade through null');
  assert.deepEqual(fixture({ portable: true, pinBytes: Buffer.from('null\n') }).owner, { portable: true },
    'a Portable split cannot downgrade through null');
  for (const pinBytes of [encoded(pin), null, Buffer.from('false\n')]) {
    const direct = fixture({ active: false, windowsPackage: true, pinBytes });
    assert.deepEqual(direct.owner, {}, 'a directly started release or malformed Windows package has no fallback');
    assert.equal(direct.claims(), 0, 'the direct release cannot mint an installed actor');
  }
  assert.deepEqual(fixture({ pinBytes: Buffer.from('false\n') }).owner, {},
    'invalid pin in an installed split selects fail-closed, not the Electron bridge');
  const notAttested = fixture({ attested: false });
  const unavailable = await notAttested.owner.execute(read, grant);
  assert.deepEqual(unavailable, { retired: true, outcome: { ok: false, errorCode: 'NATIVE_DESKTOP_TURN_UNAVAILABLE' } });
  assert.equal(notAttested.records.length, 0, 'a rejected provenance cannot submit any request');

  const f = fixture();
  const phases = [];
  const turn = { recheck: async () => phases.push('recheck'), started: async () => phases.push('started') };
  assert.deepEqual(await f.owner.execute(read, turn), {
    retired: true, outcome: { ok: true, result: { ok: true, platform: 'win32', text: 'synthetic é漢 🖇' } }
  });
  const first = f.records[0];
  assert.match(first.requestId, /^[a-f0-9-]{36}$/);
  assert.deepEqual(first, {
    version: 1, requestId: first.requestId, workspace: 'fixture', action: 'clipboard_read',
    arguments: { action: 'clipboard_read' }, timeoutMs: 8_000
  });
  assert.deepEqual(phases, ['recheck', 'started', 'recheck']);
  assert.deepEqual(f.records.slice(1).map(msg => [msg.phase, msg.requestId]), [
    ['recheck', first.requestId], ['started', first.requestId], ['recheck', first.requestId], ['received', first.requestId]
  ]);
  assert.deepEqual(await f.owner.execute(write, grant), { retired: true, outcome: {
    ok: true, result: { ok: true, platform: 'win32' }
  } });
  assert.equal(f.claims(), 1, 'two completed ownership transfers used the same verified endpoint');
  assert.notEqual(f.records.find(msg => msg.action === 'clipboard_write').requestId, first.requestId);
  assert.equal(f.disposed(), false);
  assert.equal(f.owner.closePortableGeneration, undefined);
  assert.equal(f.owner.portableInitialViewWitness, undefined);
  const withheld = fixture({ portable: true, pinBytes: Buffer.from('null\n') });
  assert.deepEqual(withheld.owner, { portable: true });
  assert.equal(withheld.owner.portableInitialViewWitness, undefined);
  assert.equal(withheld.claims(), 0);
  const invalid = fixture({ portable: true, attested: false });
  assert.equal(await invalid.owner.isPortableCurrent(), false);
  assert.equal(await invalid.owner.portableInitialViewWitness(), null);
  assert.equal(await invalid.owner.closePortableGeneration('restart'), false);
  assert.deepEqual(await invalid.owner.execute(read, grant), unavailable);
  assert.equal(invalid.records.length, 0);
  for (const mode of ['ok', 'close-intent', 'close-id', 'close-eof']) {
    const p = fixture({ portable: true, mode });
    const witness = await p.owner.portableInitialViewWitness();
    assert.equal(witness(), true);
    assert.equal(p.records.length, 0, 'a view witness cannot send another claim, native turn or close');
    assert.equal(p.claims(), 1, 'reuse the exact original claim');
    assert.equal((await p.owner.execute(read, grant)).outcome.ok, true);
    assert.equal(await p.owner.isPortableCurrent(), true);
    assert.equal(await p.owner.closePortableGeneration('logout'), mode === 'ok');
    assert.equal(await p.owner.isPortableCurrent(), false);
    assert.equal(witness(), false, 'a witness for a consumed Portable generation never becomes valid again');
    const last = p.records.at(-1);
    assert.match(last.requestId, /^[a-f0-9-]{36}$/);
    assert.deepEqual(last, { phase:'portableClose', intent:'logout', requestId:last.requestId });
    assert.equal(await p.owner.closePortableGeneration('restart'), false);
    assert.deepEqual(await p.owner.execute(read, grant), unavailable);
    assert.equal(p.records.at(-1), last, 'never reuse a consumed generation or retry a failed close');
  }
  const ambiguous = fixture({ portable:true, mode:'unknown' });
  assert.deepEqual(await ambiguous.owner.execute(write, grant), { retired: true, outcome: null });
  assert.equal(await ambiguous.owner.isPortableCurrent(), false);
  assert.equal(await ambiguous.owner.closePortableGeneration('restart'), false);
  assert(!ambiguous.records.some(row => row.phase === 'portableClose'));

  for (const mode of ['bad-worker', 'bad-frame', 'eof', 'wrong-phase', 'unknown', 'unretired']) {
    const lost = fixture({ mode });
    const outcome = await lost.owner.execute(write, grant);
    assert.deepEqual(outcome, { retired: mode === 'unknown', outcome: null }, mode);
    assert.equal(lost.disposed(), true, mode);
    const completed = lost.records.length;
    assert.deepEqual(await lost.owner.execute(read, grant), unavailable);
    assert.equal(lost.records.length, completed, 'an ambiguous turn cannot launch a new or fallback effect');
    assert.equal(lost.records.filter(msg => msg.phase === 'received').length,
      ['unknown', 'unretired'].includes(mode) ? 1 : 0, 'only a valid retirement envelope is acknowledged');
  }

  const revoked = fixture({ mode: 'revoked' });
  const owner = new AbortController();
  const nativeStarted = Promise.withResolvers();
  const turnInProgress = revoked.owner.execute(write, {
    signal: owner.signal, recheck: async () => {}, started: async () => nativeStarted.resolve()
  });
  await nativeStarted.promise;
  await new Promise(resolve => setImmediate(resolve));
  owner.abort();
  assert.deepEqual(await turnInProgress, { retired: true, outcome: null }, 'cancellation does not invent a write outcome');
  assert.deepEqual(revoked.records.slice(-2).map(msg => msg.phase), ['cancel', 'received']);
  assert.equal(revoked.disposed(), true);
}

export { verifyInstalledClipboardExecutor };

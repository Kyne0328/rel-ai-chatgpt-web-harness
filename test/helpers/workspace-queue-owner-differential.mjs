// Differential fixture for the exact compiled, packaged Rust admission API.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { createWorkspaceQueueState as stock } from '../../src/workspaceQueueState.js';
import { createWorkspaceQueueState as native } from '../../src/nativeWorkspaceQueueState.js';

export function checkWorkspaceQueueOwnerDifferential(owner) {
  const engines = [stock(), owner];
  function check(key) {
    const states = engines.map(e => [
      e.writer(key), e.readers(key), Array.from({length:e.pending(key)}, (_, i) => e.waiting(key, i))
    ]);
    assert.deepEqual(states[0], states[1]);
  }
  function step(op, key, ...args) {
    const values = engines.map(e => e[op](key, ...args));
    assert.equal(Number(values[0]), Number(values[1]), op);
    check(key);
    return Number(values[1]);
  }

  // A reader joins earlier readers but never barges past a pending writer;
  // when that writer expires, only the owner grants the following reader.
  assert.equal(step('enqueue', 1, 1, 0, 0), 1);
  assert.equal(step('advance', 1, 5), 1);
  assert.equal(step('enqueue', 1, 2, 1, 10), 1);
  assert.equal(step('enqueue', 1, 3, 0, 0), 1);
  assert.equal(step('advance', 1, 9), 0);
  assert.equal(step('advance', 1, 10), -2);
  assert.equal(step('advance', 1, 10), 3);
  assert.equal(step('remove', 1, 3), 0, 'active cancellation cannot release a reserved or running ticket');
  assert.equal(step('release', 1, 3), 1);
  assert.equal(step('release', 1, 3), 0);
  assert.equal(step('release', 1, 1), 1);

  // Deterministic interleavings of independent keys, explicit cancellation,
  // delayed timers, head expiry, release, and repeated no-op host events.
  let seed = 1, ticket = 3, now = 11;
  const random = limit => ((seed = (Math.imul(seed, 1_664_525) + 1_013_904_223) >>> 0) >>> 8) % limit;
  const model = new Map();
  for (let clock = 0; clock < 1400; clock += 1) {
    now += random(5);
    const key = 1 + random(7);
    const active = model.get(key) ?? new Set();
    model.set(key, active);
    const choice = random(4);
    if (choice < 2) {
      step('enqueue', key, ++ticket, random(2), random(2) ? now + random(25) : 0);
    } else if (choice === 2 && active.size) {
      const id = active.values().next().value;
      assert.equal(step('release', key, id), 1);
      active.delete(id);
    } else {
      const pending = engines[0].pending(key);
      if (pending) assert.equal(step('remove', key, engines[0].waiting(key, random(pending))), 1);
    }
    for (;;) {
      const next = step('advance', key, now);
      if (next === 0) break;
      if (next > 0) active.add(next);
      if (engines[0].writer(key)) break;
    }
  }
  for (const [key, active] of model) {
    while (engines[0].pending(key)) assert.equal(step('remove', key, engines[0].waiting(key, 0)), 1);
    for (const id of active) assert.equal(step('release', key, id), 1);
    assert.equal(step('advance', key, now), 0);
  }
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const file = new URL('../../bin/relai-native/workspace-queue/project.wasm', import.meta.url);
  const digest = createHash('sha256').update(readFileSync(file)).digest('hex');
  assert.throws(() => native('0'.repeat(64)), /Installed workspace queue owner unavailable/);
  checkWorkspaceQueueOwnerDifferential(native(digest));
  console.log('Workspace queue Rust owner differential passed.');
}

import assert from 'node:assert/strict';
import { createTunnelRecoverySupervisor } from '../electron/tunnel-recovery-supervisor.js';

let clock = 1000;
let restartCalls = 0;
const timers = [];
const schedules = [];
const restartResults = [
  { serverRunning: true, tunnelStatus: 'degraded', errorCode: 'tunnel_connection_interrupted', error: 'still offline' },
  { serverRunning: true, tunnelStatus: 'running', errorCode: '', error: '' }
];

const supervisor = createTunnelRecoverySupervisor({
  restartConnection: async () => {
    restartCalls += 1;
    return restartResults.shift();
  },
  retryDelaysMs: [10, 20, 30],
  now: () => clock,
  setTimer(fn, delayMs) {
    const timer = { fn, delayMs, cancelled: false };
    timers.push(timer);
    return timer;
  },
  clearTimer(timer) { timer.cancelled = true; },
  onSchedule: state => schedules.push(state)
});

const degradedTimers = [];
const degradedSupervisor = createTunnelRecoverySupervisor({
  restartConnection: async () => ({ serverRunning: true, tunnelStatus: 'running', errorCode: '', error: '' }),
  retryDelaysMs: [10],
  setTimer(fn, delayMs) { const timer = { fn, delayMs, cancelled: false }; degradedTimers.push(timer); return timer; },
  clearTimer(timer) { timer.cancelled = true; }
});
const inPlace = degradedSupervisor.observe({ state: 'degraded', recoveryMode: 'in_place', errorCode: 'tunnel_command_delivery_degraded', error: 'responses dropping' });
assert.equal(inPlace.scheduled, false, 'a live tunnel-client recovering in place must not be restarted by the outer supervisor');
assert.equal(degradedTimers.length, 0);
assert.equal(degradedSupervisor.observe({ state: 'degraded', recoveryMode: 'restart', errorCode: 'tunnel_connection_interrupted', error: 'local health failed' }).scheduled, true, 'restart-worthy degraded tunnel health must still schedule recovery');
degradedSupervisor.observe({ state: 'running' });
assert.equal(degradedTimers[0].cancelled, true, 'a recovered response must cancel the pending degraded retry');

let inPlaceReconnectCalls = 0;
const inPlaceReconnectTimers = [];
const inPlaceReconnectSupervisor = createTunnelRecoverySupervisor({
  restartConnection: async () => {
    inPlaceReconnectCalls += 1;
    return { serverRunning: true, tunnelStatus: 'degraded', tunnelRecoveryMode: 'in_place', errorCode: 'tunnel_connection_interrupted', error: 'routing correction in progress' };
  },
  retryDelaysMs: [10],
  setTimer(fn, delayMs) { const timer = { fn, delayMs, cancelled: false }; inPlaceReconnectTimers.push(timer); return timer; },
  clearTimer(timer) { timer.cancelled = true; }
});
const inPlaceReconnect = await inPlaceReconnectSupervisor.retryNow();
assert.equal(inPlaceReconnect.tunnelStatus, 'degraded');
assert.equal(inPlaceReconnectCalls, 1, 'a replacement client that owns in-place recovery must not be replaced again');
assert.equal(inPlaceReconnectSupervisor.snapshot().scheduled, false);
assert.equal(inPlaceReconnectTimers.length, 0);

const first = supervisor.observe({ state: 'failed', errorCode: 'secure_tunnel_failed', error: 'tunnel-client exited' });
assert.equal(first.scheduled, true, 'unexpected tunnel failure must schedule automatic recovery');
assert.equal(first.attempt, 1);
assert.equal(first.nextRetryAt, 1010);
assert.equal(timers[0].delayMs, 10);
assert.equal(schedules[0].lastError, 'tunnel-client exited');

await fireTimer(timers[0]);
assert.equal(restartCalls, 1, 'scheduled recovery must use the canonical connection retry operation');
assert.equal(supervisor.snapshot().scheduled, true, 'a retryable failed reconnect must schedule another attempt');
assert.equal(supervisor.snapshot().attempt, 2);
assert.equal(timers[1].delayMs, 20);

clock = 1030;
await fireTimer(timers[1]);
assert.equal(restartCalls, 2);
assert.equal(supervisor.snapshot().attempt, 0, 'successful reconnect must reset retry backoff');
assert.equal(supervisor.snapshot().scheduled, false);

const timerCountBeforeFatal = timers.length;
supervisor.observe({ state: 'failed', errorCode: 'tunnel_authentication_failed', error: 'rejected key' });
assert.equal(timers.length, timerCountBeforeFatal, 'authentication failures must remain terminal and must not retry');
supervisor.observe({ state: 'failed', errorCode: 'tunnel_runtime_unavailable', error: 'bundled tunnel-client missing' });
assert.equal(timers.length, timerCountBeforeFatal, 'permanent local tunnel runtime failures must not retry forever');
supervisor.observe({ state: 'failed', errorCode: 'tunnel_credentials_unavailable', error: 'local key cannot decrypt' });
assert.equal(timers.length, timerCountBeforeFatal, 'unreadable credentials must wait for explicit replacement');

supervisor.observe({ state: 'failed', errorCode: 'secure_tunnel_failed', error: 'offline again' });
const scheduledBeforeManualRetry = timers.at(-1);
restartResults.push({ serverRunning: true, tunnelStatus: 'running', errorCode: '', error: '' });
await supervisor.retryNow();
assert.equal(scheduledBeforeManualRetry.cancelled, true, 'Retry now must replace any pending automatic retry');
assert.equal(restartCalls, 3);
assert.equal(supervisor.snapshot().scheduled, false);

supervisor.observe({ state: 'failed', errorCode: 'secure_tunnel_failed', error: 'shutdown race' });
const cancelledOnStop = timers.at(-1);
supervisor.cancel();
assert.equal(cancelledOnStop.cancelled, true, 'shutdown must cancel a pending reconnect');
assert.equal(supervisor.snapshot().attempt, 0);

const inFlightGate = deferred();
const inFlightTimers = [];
const inFlightSupervisor = createTunnelRecoverySupervisor({
  restartConnection: () => inFlightGate.promise,
  retryDelaysMs: [10],
  setTimer(fn, delayMs) {
    const timer = { fn, delayMs, cancelled: false };
    inFlightTimers.push(timer);
    return timer;
  },
  clearTimer(timer) { timer.cancelled = true; }
});
const inFlightRetry = inFlightSupervisor.retryNow();
await new Promise(resolve => setImmediate(resolve));
assert.equal(inFlightSupervisor.snapshot().inFlight, true);
inFlightSupervisor.cancel();
inFlightGate.resolve({ serverRunning: true, tunnelStatus: 'degraded', errorCode: 'tunnel_connection_interrupted', error: 'still offline' });
await inFlightRetry;
assert.equal(inFlightSupervisor.snapshot().scheduled, false, 'an in-flight retry must not resurrect recovery after cancellation');
assert.equal(inFlightTimers.length, 0, 'a stale in-flight retry result must not schedule another timer after cancellation');

console.log('Secure tunnel recovery supervisor retries transient failures and stops on terminal failures.');

// A foreground save/retry waits for one attempt; recovery continues separately.
{
  const timers = [];
  const started = deferred();
  const response = deferred();
  let calls = 0;
  const supervisor = createTunnelRecoverySupervisor({
    restartConnection: () => {
      calls++;
      started.resolve();
      return response.promise;
    },
    setTimer(fn) { const timer = { fn }; timers.push(timer); return timer; },
    clearTimer() {}
  });
  let settled = false;
  const first = supervisor.retryNow().then(status => { settled = true; return status; });
  await started.promise;
  response.resolve({ serverRunning: true, tunnelStatus: 'degraded', errorCode: 'tunnel_connection_interrupted' });
  await new Promise(resolve => setImmediate(resolve));
  try {
    assert.equal(settled, true, 'foreground retry must return after its first failed attempt');
    assert.equal((await first).tunnelStatus, 'degraded');
    assert.equal(supervisor.snapshot().scheduled, true, 'returning to the form must preserve automatic recovery');
    const second = supervisor.retryNow();
    assert.equal((await second).tunnelStatus, 'degraded');
    assert.equal(calls, 2, 'Retry now during backoff must start a fresh immediate attempt');
  } finally { supervisor.cancel(); await first; }
}

{
  const gates = [deferred(), deferred()];
  let calls = 0;
  const supervisor = createTunnelRecoverySupervisor({ restartConnection: () => gates[calls++].promise });
  const first = supervisor.retryNow();
  supervisor.cancel();
  const second = supervisor.retryNow();
  gates[0].resolve({ serverRunning: true, tunnelStatus: 'degraded' });
  await first;
  assert.equal(supervisor.snapshot().inFlight, true, 'a cancelled result must not clear the replacement attempt');
  assert.equal(supervisor.retryNow(), second, 'manual retry must coalesce with the current attempt');
  assert.equal(calls, 2);
  gates[1].resolve({ serverRunning: true, tunnelStatus: 'running' });
  await second;
  supervisor.cancel();
}

async function fireTimer(timer) {
  assert.equal(timer.cancelled, false, 'test attempted to fire a cancelled timer');
  timer.fn();
  await new Promise(resolve => setImmediate(resolve));
  await new Promise(resolve => setImmediate(resolve));
}

function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}


{
  let restarts = 0;
  const timers = [];
  const stoppedSupervisor = createTunnelRecoverySupervisor({
    restartConnection: async () => { restarts += 1; return { serverRunning: true, tunnelStatus: 'running' }; },
    setTimer: callback => { const timer = { callback }; timers.push(timer); return timer; },
    clearTimer: () => {}
  });
  stoppedSupervisor.cancel();
  const stopFailure = stoppedSupervisor.observe({ state: 'failed', errorCode: 'secure_tunnel_stop_failed', error: 'fixture stop unconfirmed' });
  assert.equal(stopFailure.scheduled, false, 'explicit stop failure must not schedule a background restart');
  assert.equal(timers.length, 0);
  assert.equal(restarts, 0);
  stoppedSupervisor.observe({ state: 'stopped', errorCode: '' });
  const resumed = await stoppedSupervisor.retryNow();
  assert.equal(resumed.tunnelStatus, 'running', 'manual retry must remain available after confirmed termination');
  assert.equal(restarts, 1);
  stoppedSupervisor.cancel();
}

{
  let calls = 0;
  const scheduled = [];
  const supervisor = createTunnelRecoverySupervisor({
    restartConnection: async () => { calls++; return { serverRunning: true, tunnelStatus: 'disabled' }; },
    setTimer: callback => { const timer = { callback, cancelled: false }; scheduled.push(timer); return timer; },
    clearTimer: timer => { timer.cancelled = true; }
  });
  const disabled = await supervisor.retryNow();
  assert.equal(disabled.tunnelStatus, 'disabled', 'removing the last connection completes without automatic retries');
  assert.equal(calls, 1);
  assert.equal(scheduled.length, 0);
  supervisor.observe({ state: 'degraded', recoveryMode: 'restart' });
  assert.equal(supervisor.snapshot().scheduled, true);
  supervisor.observe({ state: 'disabled' });
  assert.equal(supervisor.snapshot().scheduled, false, 'intentional disconnection cancels an already scheduled retry');
  assert.equal(scheduled[0].cancelled, true);
  supervisor.cancel();
}

// A fresh outage must survive the obsolete restart without overlapping its owner.
for (const terminal of [null, 'running', 'disabled', 'stopped']) {
  const gate = deferred();
  const timers = [];
  let calls = 0;
  const supervisor = createTunnelRecoverySupervisor({
    restartConnection: () => ++calls === 1 ? gate.promise : Promise.resolve({ state: 'running' }),
    setTimer(fn) { const timer = { fn, cancelled: false }; timers.push(timer); return timer; },
    clearTimer(timer) { timer.cancelled = true; }
  });
  const obsolete = supervisor.retryNow();
  supervisor.observe({ state: 'running' });
  supervisor.observe({ state: 'failed', errorCode: 'tunnel_connection_interrupted' });
  supervisor.observe({ state: 'failed', errorCode: 'tunnel_connection_interrupted' });
  if (terminal) supervisor.observe({ state: terminal });
  assert.equal(timers.length, 0, 'wait for the obsolete restart to release the runtime');
  gate.resolve({ state: 'running' });
  await obsolete;
  assert.equal(timers.length, terminal ? 0 : 1, 'only the latest observation owns automatic recovery');
  if (!terminal) {
    await fireTimer(timers[0]);
    assert.equal(calls, 2);
    assert.equal(supervisor.snapshot().scheduled, false);
  }
  supervisor.cancel();
}

// Run the installed layout's actual supervisor with only its build-produced
// resource and two inert restart callbacks. A missing resource in a fresh
// process cannot fall back to a JS retry loop or invoke either callback.
{
  const { default: fs } = await import('node:fs');
  const { default: path } = await import('node:path');
  const { default: os } = await import('node:os');
  const { spawnSync } = await import('node:child_process');
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-tunnel-recovery-package-'));
  try {
    const app = path.join(temporary, 'resources', 'app');
    const resources = path.dirname(app);
    const target = path.join(resources, 'bin/relai-native/tunnel-recovery/project.wasm');
    fs.mkdirSync(app, { recursive: true });
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(path.join(app, 'package.json'), '{"type":"module"}');
    for (const name of ['tunnel-recovery-supervisor.js', 'resource-path.js']) {
      fs.copyFileSync(new URL('../electron/' + name, import.meta.url), path.join(app, name));
    }
    fs.copyFileSync(new URL('../bin/relai-native/tunnel-recovery/project.wasm', import.meta.url), target);
    const code = `
      import assert from 'node:assert/strict';
      process.resourcesPath=process.argv[1];
      const {createTunnelRecoverySupervisor: create}=await import('./tunnel-recovery-supervisor.js');
      let restarts=0;
      const options={restartConnection:async()=>{ restarts++;return {state:'running'}; },
        setTimer:fn=>({fn}),clearTimer:()=>{}};
      if(process.argv[2]==='missing'){
        assert.throws(()=>create(options),/ENOENT/);assert.equal(restarts,0);
      } else {
        const primary=create(options), peer=create(options);
        primary.observe({state:'failed',errorCode:'secure_tunnel_failed'});
        assert.equal(primary.snapshot().scheduled,true);
        assert.equal(peer.snapshot().scheduled,false);
        await peer.retryNow();
        assert.equal(primary.snapshot().scheduled,true);
        primary.cancel();
        assert.equal(restarts,1);
      }`;
    for (const state of ['present', 'missing']) {
      if (state === 'missing') fs.unlinkSync(target);
      const child = spawnSync(process.execPath, ['--input-type=module', '-e', code, resources, state], {
        cwd: app, encoding: 'utf8', timeout: 10_000
      });
      assert.equal(child.status, 0, child.stderr);
    }
  } finally { fs.rmSync(temporary, { recursive: true, force: true }); }
}

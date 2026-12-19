import assert from 'node:assert/strict';
import { isolatedDockerArguments } from '../src/isolatedExecution.js';

import { getOperationDefinition } from '../src/tools/actionDefinitions.ts';
import { OPERATION_IDS as OP } from '../src/tools/operationIds.js';
import { blockWorkspaceMutations, clearOwnedWorkspaceMutationBlock, runWorkspaceMutationBoundary, runWorkspaceOperation, pendingWorkspaceOperations } from "../src/workspaceOperationQueue.js";

assert.equal(getOperationDefinition(OP.EDIT)?.behavior?.concurrencyScope, 'mutation', 'relai_edit mutations must coordinate with other mutations without blocking reads');
assert.equal(getOperationDefinition(OP.EXEC)?.behavior?.concurrencyScope, 'mutation', 'relai_exec mutating commands must advertise mutation-level coordination');

const order = [];
const first = runWorkspaceOperation('repo', async () => {
  order.push('first:start');
  await new Promise(resolve => setTimeout(resolve, 40));
  order.push('first:end');
});
const second = runWorkspaceOperation('repo', async () => {
  order.push('second:start');
  order.push('second:end');
});
const other = runWorkspaceOperation('other', async () => {
  order.push('other:start');
  order.push('other:end');
});

await Promise.all([first, second, other]);
assert.ok(order.indexOf('other:start') < order.indexOf('first:end'), 'different workspaces may run concurrently');
assert.ok(order.indexOf('second:start') > order.indexOf('first:end'), 'same-workspace operations must serialize');
assert.equal(pendingWorkspaceOperations(), 0);

// Read-only tool calls share the lock: a batch of reads on one workspace must overlap
// instead of serializing the way writes do.
const reads = [];
const readers = [0, 1, 2].map(index => runWorkspaceOperation('repo', async () => {
  reads.push(`read${index}:start`);
  await new Promise(resolve => setTimeout(resolve, 30));
  reads.push(`read${index}:end`);
}, { mode: 'read' }));
await Promise.all(readers);
assert.deepEqual(
  reads.slice(0, 3).sort(),
  ['read0:start', 'read1:start', 'read2:start'],
  'concurrent reads must all start before any of them finishes'
);
assert.equal(pendingWorkspaceOperations(), 0);

// A write must not overlap a read in either direction.
const mixed = [];
const runningRead = runWorkspaceOperation('repo', async () => {
  mixed.push('read:start');
  await new Promise(resolve => setTimeout(resolve, 40));
  mixed.push('read:end');
}, { mode: 'read' });
const blockedWrite = runWorkspaceOperation('repo', async () => {
  mixed.push('write:start');
  mixed.push('write:end');
}, { mode: 'write' });
await Promise.all([runningRead, blockedWrite]);
assert.deepEqual(mixed, ['read:start', 'read:end', 'write:start', 'write:end'], 'a write waits for in-flight reads');

// FIFO fairness: a queued write blocks reads that arrive after it, so a steady stream
// of reads cannot starve an edit.
const fairness = [];
const holdingRead = runWorkspaceOperation('fair', async () => {
  fairness.push('read1:start');
  await new Promise(resolve => setTimeout(resolve, 40));
  fairness.push('read1:end');
}, { mode: 'read' });
const queuedWrite = runWorkspaceOperation('fair', async () => {
  fairness.push('write:start');
  await new Promise(resolve => setTimeout(resolve, 10));
  fairness.push('write:end');
}, { mode: 'write' });
const lateRead = runWorkspaceOperation('fair', async () => {
  fairness.push('read2:start');
  fairness.push('read2:end');
}, { mode: 'read' });
await Promise.all([holdingRead, queuedWrite, lateRead]);
assert.deepEqual(
  fairness,
  ['read1:start', 'read1:end', 'write:start', 'write:end', 'read2:start', 'read2:end'],
  'a waiting write runs before reads queued behind it'
);
assert.equal(pendingWorkspaceOperations(), 0);

// Independent logical tasks in one workspace must not block each other.
const parallelTasks = [];
const taskA = runWorkspaceOperation('shared', async () => {
  parallelTasks.push('a:start');
  await new Promise(resolve => setTimeout(resolve, 40));
  parallelTasks.push('a:end');
}, { mode: 'write', taskId: 'task-a' });
const taskB = runWorkspaceOperation('shared', async () => {
  parallelTasks.push('b:start');
  await new Promise(resolve => setTimeout(resolve, 10));
  parallelTasks.push('b:end');
}, { mode: 'write', taskId: 'task-b' });
await Promise.all([taskA, taskB]);
assert.ok(
  parallelTasks.indexOf('b:start') < parallelTasks.indexOf('a:end'),
  'different tasks may write concurrently in one workspace'
);
assert.equal(pendingWorkspaceOperations(), 0);

// Mutations from different tasks serialize with each other but do not block an
// unrelated read. This is the narrow shared barrier used by edit/exec/completion.
const mutationOrder = [];
const mutationStarted = deferred();
const releaseMutation = deferred();
const mutationA = runWorkspaceOperation('mutations', async () => {
  mutationOrder.push('mutation-a:start');
  mutationStarted.resolve();
  await releaseMutation.promise;
  mutationOrder.push('mutation-a:end');
}, { mode: 'write', scope: 'mutation', taskId: 'task-a' });
await mutationStarted.promise;
const mutationB = runWorkspaceOperation('mutations', async () => {
  mutationOrder.push('mutation-b:start');
  mutationOrder.push('mutation-b:end');
}, { mode: 'write', scope: 'mutation', taskId: 'task-b' });
const concurrentRead = runWorkspaceOperation('mutations', async () => {
  mutationOrder.push('read:start');
  mutationOrder.push('read:end');
}, { mode: 'read', scope: 'task', taskId: 'task-c' });
await concurrentRead;
assert.ok(mutationOrder.includes('read:end'), 'an unrelated read must not wait for a long mutation');
assert.equal(mutationOrder.includes('mutation-b:start'), false, 'a second mutation must wait for the active mutation');
releaseMutation.resolve();
await Promise.all([mutationA, mutationB]);
assert.ok(mutationOrder.indexOf('mutation-b:start') > mutationOrder.indexOf('mutation-a:end'));
assert.equal(pendingWorkspaceOperations(), 0);

// A long mutation must not block safe inspection or control-plane work in the
// same logical task. Mutation exclusivity is provided by the dedicated mutation
// lane, not by holding the task-local writer lane for the command lifetime.
const sameTaskMutationOrder = [];
const sameTaskMutationStarted = deferred();
const releaseSameTaskMutation = deferred();
const sameTaskMutation = runWorkspaceOperation('same-task-mutation', async () => {
  sameTaskMutationOrder.push('mutation:start');
  sameTaskMutationStarted.resolve();
  await releaseSameTaskMutation.promise;
  sameTaskMutationOrder.push('mutation:end');
}, { mode: 'write', scope: 'mutation', taskId: 'task-one', bypassTaskLane: true });
await sameTaskMutationStarted.promise;
const sameTaskInspection = runWorkspaceOperation('same-task-mutation', async () => {
  sameTaskMutationOrder.push('read:start');
  sameTaskMutationOrder.push('read:end');
}, { mode: 'read', scope: 'task', taskId: 'task-one' });
await sameTaskInspection;
const sameTaskControl = runWorkspaceOperation('same-task-mutation', async () => {
  sameTaskMutationOrder.push('control:start');
  sameTaskMutationOrder.push('control:end');
}, { mode: 'write', scope: 'task', taskId: 'task-one' });
await sameTaskControl;
assert.deepEqual(
  sameTaskMutationOrder,
  ['mutation:start', 'read:start', 'read:end', 'control:start', 'control:end'],
  'same-task reads and control-plane writes must stay available while a mutation is running'
);
releaseSameTaskMutation.resolve();
await sameTaskMutation;
assert.deepEqual(
  sameTaskMutationOrder,
  ['mutation:start', 'read:start', 'read:end', 'control:start', 'control:end', 'mutation:end']
);
assert.equal(pendingWorkspaceOperations(), 0);

// Calls inside one logical task retain deterministic reader/writer ordering.
const sameTask = [];
const sameTaskWrite = runWorkspaceOperation('shared', async () => {
  sameTask.push('write:start');
  await new Promise(resolve => setTimeout(resolve, 30));
  sameTask.push('write:end');
}, { mode: 'write', taskId: 'task-one' });
const sameTaskRead = runWorkspaceOperation('shared', async () => {
  sameTask.push('read:start');
  sameTask.push('read:end');
}, { mode: 'read', taskId: 'task-one' });
await Promise.all([sameTaskWrite, sameTaskRead]);
assert.deepEqual(sameTask, ['write:start', 'write:end', 'read:start', 'read:end']);
assert.equal(pendingWorkspaceOperations(), 0);

// A repository-global operation excludes every task and blocks later task calls.
const globalOrder = [];
const activeTaskWrite = runWorkspaceOperation('global', async () => {
  globalOrder.push('task-a:start');
  await new Promise(resolve => setTimeout(resolve, 30));
  globalOrder.push('task-a:end');
}, { mode: 'write', taskId: 'task-a' });
const globalWrite = runWorkspaceOperation('global', async () => {
  globalOrder.push('global:start');
  await new Promise(resolve => setTimeout(resolve, 10));
  globalOrder.push('global:end');
}, { mode: 'write', taskId: 'maintenance', scope: 'workspace' });
const laterTaskRead = runWorkspaceOperation('global', async () => {
  globalOrder.push('task-b:start');
  globalOrder.push('task-b:end');
}, { mode: 'read', taskId: 'task-b' });
await Promise.all([activeTaskWrite, globalWrite, laterTaskRead]);
assert.deepEqual(globalOrder, [
  'task-a:start',
  'task-a:end',
  'global:start',
  'global:end',
  'task-b:start',
  'task-b:end'
]);
assert.equal(pendingWorkspaceOperations(), 0);

// Task completion is independent of the long mutation lane. Workspace scratch
// deletion still enters the existing short mutation boundary below.
{
  const finishBehavior = getOperationDefinition(OP.WORK_FINISH)?.behavior;
  assert.equal(finishBehavior?.concurrencyScope, 'task', 'work.finish must not inherit the long mutation lane');

  const sourceOperationStarted = deferred();
  const releaseSourceOperation = deferred();
  const sourceOperation = runWorkspaceOperation('finish-barrier', async () => {
    sourceOperationStarted.resolve();
    await releaseSourceOperation.promise;
  }, { mode: 'write', scope: 'mutation', taskId: 'task-b' });
  await sourceOperationStarted.promise;

  let completionEntered = false;
  const completion = runWorkspaceMutationBoundary('finish-barrier', async () => {
    completionEntered = true;
  }, { taskId: 'task-a' });
  await nextTurn();
  assert.equal(completionEntered, false, 'work.finish must wait until concurrent source-workspace activity leaves the validation/completion boundary');

  releaseSourceOperation.resolve();
  await Promise.all([sourceOperation, completion]);
  assert.equal(completionEntered, true);
  assert.equal(pendingWorkspaceOperations(), 0);
}

// A standalone mutation boundary must not skip the outer workspace reader
// barrier and overlap repository-global maintenance.
{
  const globalStarted = deferred();
  const releaseGlobal = deferred();
  const global = runWorkspaceOperation('standalone-global-barrier', async () => {
    globalStarted.resolve();
    await releaseGlobal.promise;
  }, { mode: 'write', scope: 'workspace', taskId: 'global' });
  await globalStarted.promise;
  let entered = false;
  const boundary = runWorkspaceMutationBoundary('standalone-global-barrier', async () => {
    entered = true;
  });
  await nextTurn();
  assert.equal(entered, false, 'standalone boundaries must wait for workspace-global writers');
  releaseGlobal.resolve();
  await Promise.all([global, boundary]);
  assert.equal(entered, true);
}

// Nested mutation boundaries reuse their caller's outer read barrier even when
// an exclusive writer is already queued, avoiding read/write self-deadlock.
{
  const taskStarted = deferred();
  const enterBoundary = deferred();
  const outerTask = runWorkspaceOperation('nested-global-barrier', async () => {
    taskStarted.resolve();
    await enterBoundary.promise;
    await runWorkspaceMutationBoundary('nested-global-barrier', async () => {});
  }, { mode: 'read', scope: 'task', taskId: 'validation' });
  await taskStarted.promise;
  const global = runWorkspaceOperation('nested-global-barrier', async () => {}, {
    mode: 'write', scope: 'workspace', taskId: 'global'
  });
  await nextTurn();
  enterBoundary.resolve();
  await Promise.all([outerTask, global]);
  assert.equal(pendingWorkspaceOperations(), 0);
}

// Async callbacks inherited from a finished reader must not keep a stale
// privilege to skip the outer barrier after their originating lock was freed.
{
  const alias = 'stale-outer-owner';
  const activateLate = deferred();
  let lateEntered = false;
  let lateBoundary;
  await runWorkspaceOperation(alias, async () => {
    lateBoundary = activateLate.promise.then(() => runWorkspaceMutationBoundary(alias, async () => {
      lateEntered = true;
    }));
  }, { mode: 'read', scope: 'task', taskId: 'reader' });
  const globalStarted = deferred();
  const releaseGlobal = deferred();
  const global = runWorkspaceOperation(alias, async () => {
    globalStarted.resolve();
    await releaseGlobal.promise;
  }, { mode: 'write', scope: 'workspace', taskId: 'maintenance' });
  await globalStarted.promise;
  activateLate.resolve();
  await nextTurn();
  assert.equal(lateEntered, false, 'stale asynchronous context cannot bypass an exclusive writer');
  releaseGlobal.resolve();
  await Promise.all([global, lateBoundary]);
  assert.equal(lateEntered, true);
}

// A nested request already waiting on the mutation lane must lose its
// borrowed admission when the originating workspace reader settles.
{
  const alias = 'queued-borrowed-workspace-turn';
  const holding = deferred();
  const finishHolding = deferred();
  const requested = deferred();
  const finishParent = deferred();
  let borrowedEntered = false;
  let borrowedOutcome;
  let borrowed;
  const holder = runWorkspaceOperation(alias, async () => {
    holding.resolve();
    await finishHolding.promise;
  }, { mode: 'write', scope: 'mutation', taskId: 'holder' });
  await holding.promise;
  const parent = runWorkspaceOperation(alias, async () => {
    borrowed = runWorkspaceMutationBoundary(alias, () => { borrowedEntered = true; }, { taskId: 'child' })
      .then(() => { borrowedOutcome = 'ran'; }, error => { borrowedOutcome = error; });
    requested.resolve();
    await finishParent.promise;
  }, { mode: 'read', scope: 'task', taskId: 'parent' });
  await requested.promise;
  let writerStarted = false;
  const writer = runWorkspaceOperation(alias, () => { writerStarted = true; },
    { mode: 'write', scope: 'workspace', taskId: 'global' });
  try {
    finishParent.resolve();
    await parent;
    await nextTurn();
    assert.equal(borrowedOutcome?.code, 'WORKSPACE_OPERATION_ABORTED');
    assert.equal(borrowedOutcome.executed, false);
    assert.equal(borrowedEntered, false);
    assert.equal(writerStarted, false, 'the older mutation still holds its workspace barrier');
  } finally {
    finishHolding.resolve();
    await Promise.all([holder, parent, borrowed, writer]);
  }
  assert.equal(writerStarted, true);
  assert.equal(borrowedEntered, false);
  assert.equal(pendingWorkspaceOperations(), 0);
}

// An entered borrow belongs to the actual turn until it unwinds; neither a
// detached return nor the failing effect permits a repository writer to pass.
{
  const alias = 'entered-borrowed-workspace-turn';
  const entered = deferred();
  const finishBorrow = deferred();
  const finishParent = deferred();
  const failure = new Error('inert borrowed effect result');
  let borrowed;
  let borrowFinished = false;
  let parentSettled = false;
  const parent = runWorkspaceOperation(alias, async () => {
    borrowed = runWorkspaceMutationBoundary(alias, async () => {
      entered.resolve();
      await finishBorrow.promise;
      borrowFinished = true;
      throw failure;
    }, { taskId: 'child' }).then(() => null, error => error);
    await finishParent.promise;
    return 'outer result';
  }, { mode: 'read', scope: 'task', taskId: 'parent' }).then(result => {
    parentSettled = true;
    return result;
  });
  await entered.promise;
  let writerStarted = false;
  const writer = runWorkspaceOperation(alias, () => {
    assert.equal(borrowFinished, true);
    writerStarted = true;
  }, { mode: 'write', scope: 'workspace', taskId: 'global' }).then(() => null, error => error);
  try {
    finishParent.resolve();
    await nextTurn();
    assert.equal(parentSettled, false);
    assert.equal(writerStarted, false);
  } finally {
    finishBorrow.resolve();
    await Promise.all([parent, borrowed, writer]);
  }
  assert.equal(await parent, 'outer result');
  assert.equal(await borrowed, failure);
  assert.equal(await writer, null);
  assert.equal(writerStarted, true);
  assert.equal(pendingWorkspaceOperations(), 0);
}

// Ordinary awaited re-entry preserves the original callback error and still
// releases the outer and mutation lanes.
{
  const alias = 'awaited-borrowed-workspace-error';
  const failure = new Error('inert awaited failure');
  await assert.rejects(runWorkspaceOperation(alias,
    () => runWorkspaceMutationBoundary(alias, () => { throw failure; }),
    { mode: 'read', scope: 'task', taskId: 'parent' }), error => error === failure);
  assert.equal(pendingWorkspaceOperations(), 0);
}

// Independent exact-file edits hold only their path leases. Unknown mutations
// still own the whole mutation barrier and must wait for every path lease.
{
  const started = deferred();
  const releaseFirst = deferred();
  const order = [];
  const first = runWorkspaceOperation('resource-leases', async () => {
    order.push('a:start'); started.resolve(); await releaseFirst.promise; order.push('a:end');
  }, { mode: 'write', scope: 'paths', taskId: 'a', pathKeys: ['/repo/a.js'] });
  await started.promise;
  const independent = runWorkspaceOperation('resource-leases', async () => { order.push('b:start'); },
    { mode: 'write', scope: 'paths', taskId: 'b', pathKeys: ['/repo/b.js'] });
  await independent;
  const same = runWorkspaceOperation('resource-leases', async () => { order.push('same:start'); },
    { mode: 'write', scope: 'paths', taskId: 'c', pathKeys: ['/repo/a.js'] });
  const general = runWorkspaceOperation('resource-leases', async () => { order.push('general:start'); },
    { mode: 'write', scope: 'mutation', taskId: 'd' });
  await nextTurn();
  assert.deepEqual(order, ['a:start', 'b:start']);
  releaseFirst.resolve();
  await Promise.all([first, same, general]);
  assert.ok(order.indexOf('same:start') > order.indexOf('a:end'));
  assert.ok(order.indexOf('general:start') > order.indexOf('a:end'));
  assert.equal(pendingWorkspaceOperations(), 0);
}

// Container execution never receives a live host workspace mount or network.
{
  const volume = 'relai-isolated-' + 'a'.repeat(32);
  const argv = isolatedDockerArguments(volume, 'node:22-alpine', { command: 'npm test' }, 'packages/app');
  assert.ok(argv.includes('none') && argv.includes('--read-only'));
  assert.ok(argv.includes('type=volume,source=' + volume + ',target=/workspace'));
  assert.ok(argv.includes('/workspace/packages/app'));
  assert.ok(!argv.some(value => value.includes('/relai-source')));
  assert.deepEqual(argv.slice(-4), ['/bin/sh', 'node:22-alpine', '-c', 'npm test']);
  assert.throws(() => isolatedDockerArguments(volume, 'node:22-alpine', { command: 'echo hi', env: { TOKEN: 'secret' } }), /custom environment/);
  assert.throws(() => isolatedDockerArguments(volume, 'node:22-alpine', { command: 'echo hi' }, '../escape'), /inside the workspace/);
}

// A rejected operation must still release the lock.
await assert.rejects(
  runWorkspaceOperation('repo', async () => { throw new Error('boom'); }, { mode: 'write' }),
  /boom/
);
assert.equal(pendingWorkspaceOperations(), 0);
await runWorkspaceOperation('repo', async () => 'ok', { mode: 'write' });

function deferred() {
  let resolve;
  const promise = new Promise(value => { resolve = value; });
  return { promise, resolve };
}

async function nextTurn() {
  await new Promise(resolve => setTimeout(resolve, 0));
}

// A disconnected request waiting behind a same-task writer must leave the queue
// immediately and must not execute after the writer eventually releases.
{
  const writerStarted = deferred();
  const releaseWriter = deferred();
  const writer = runWorkspaceOperation('abort-task', async () => {
    writerStarted.resolve();
    await releaseWriter.promise;
  }, { mode: 'write', scope: 'task', taskId: 'task-abort' });
  await writerStarted.promise;

  let readerRan = false;
  const controller = new AbortController();
  const reader = runWorkspaceOperation('abort-task', async () => {
    readerRan = true;
  }, { mode: 'read', scope: 'task', taskId: 'task-abort', signal: controller.signal });
  await nextTurn();
  controller.abort(new Error('client disconnected'));
  await assert.rejects(
    reader,
    error => error?.name === 'AbortError'
      && error?.code === 'WORKSPACE_OPERATION_ABORTED'
      && /client disconnected/i.test(error.message)
  );
  assert.equal(readerRan, false);

  releaseWriter.resolve();
  await writer;
  await nextTurn();
  assert.equal(readerRan, false, 'an aborted waiter must never run after its blocker releases');
  assert.equal(pendingWorkspaceOperations(), 0);
}

// Cancellation also applies while a task call is still waiting for the outer
// workspace barrier, before it can allocate/acquire the task-local lane.
{
  const globalStarted = deferred();
  const releaseGlobal = deferred();
  const globalWriter = runWorkspaceOperation('abort-global', async () => {
    globalStarted.resolve();
    await releaseGlobal.promise;
  }, { mode: 'write', scope: 'workspace', taskId: 'maintenance' });
  await globalStarted.promise;

  let taskCallRan = false;
  const controller = new AbortController();
  const taskCall = runWorkspaceOperation('abort-global', async () => {
    taskCallRan = true;
  }, { mode: 'read', scope: 'task', taskId: 'task-b', signal: controller.signal });
  await nextTurn();
  controller.abort(new Error('request deadline expired'));
  await assert.rejects(taskCall, error => error?.code === 'WORKSPACE_OPERATION_ABORTED');
  assert.equal(taskCallRan, false);

  releaseGlobal.resolve();
  await globalWriter;
  assert.equal(taskCallRan, false);
  assert.equal(pendingWorkspaceOperations(), 0);
}

// Detached/background callers can bound queue waiting without releasing the
// operation that currently owns the lock. This prevents hidden fallback work from
// forming an unbounded mutation backlog while preserving mutation exclusivity.
{
  const blockerStarted = deferred();
  const releaseBlocker = deferred();
  const blocker = runWorkspaceOperation('queue-timeout', async () => {
    blockerStarted.resolve();
    await releaseBlocker.promise;
  }, {
    mode: 'write', scope: 'mutation', taskId: 'blocker',
    owner: { taskId: 'blocker', operationId: 'op-blocker', operation: 'Long mutation', startedAt: '2026-09-20T00:00:00.000Z', principalFingerprint: 'queue-timeout-fixture' }
  });
  await blockerStarted.promise;

  let timedOutRan = false;
  await assert.rejects(
    runWorkspaceOperation('queue-timeout', async () => { timedOutRan = true; }, {
      mode: 'write', scope: 'mutation', taskId: 'queued', queueTimeoutMs: 25,
      owner: { principalFingerprint: 'queue-timeout-fixture' }
    }),
    error => error?.code === 'WORKSPACE_OPERATION_QUEUE_TIMEOUT'
      && error?.retryable === true
      && error?.blockingTaskId === 'blocker'
      && error?.blockingOperationId === 'op-blocker'
      && error?.blockingOperation === 'Long mutation'
      && Number(error?.queueTimeoutMs) > 0
      && Number(error?.queueTimeoutMs) <= 25
      && /waiting operation was not started/i.test(error.message)
  );
  assert.equal(timedOutRan, false);

  releaseBlocker.resolve();
  await blocker;
  const after = await runWorkspaceOperation('queue-timeout', async () => 'released', {
    mode: 'write', scope: 'mutation', taskId: 'after-timeout', queueTimeoutMs: 25
  });
  assert.equal(after, 'released', 'a timed-out waiter must not poison the mutation lane');
  assert.equal(pendingWorkspaceOperations(), 0);
}

// If an active mutation cannot be proven stopped, quarantine that workspace's
// mutation lane. Already-queued and new writers fail immediately instead of
// waiting forever behind the stuck owner, while reads remain available.
{
  const blockerStarted = deferred();
  const releaseBlocker = deferred();
  const blocker = runWorkspaceOperation('mutation-quarantine', async () => {
    blockerStarted.resolve();
    await releaseBlocker.promise;
  }, { mode: 'write', scope: 'mutation', taskId: 'stuck-a' });
  await blockerStarted.promise;

  let queuedMutationRan = false;
  const queuedMutation = runWorkspaceOperation('mutation-quarantine', async () => {
    queuedMutationRan = true;
  }, { mode: 'write', scope: 'mutation', taskId: 'queued-b' });
  await nextTurn();

  blockWorkspaceMutations('mutation-quarantine', 'termination could not be confirmed');
  await assert.rejects(
    queuedMutation,
    error => error?.code === 'WORKSPACE_MUTATION_BLOCKED' && error?.retryable === false
  );
  assert.equal(queuedMutationRan, false, 'quarantined queued mutation must never start');

  await assert.rejects(
    runWorkspaceOperation('mutation-quarantine', async () => {}, {
      mode: 'write', scope: 'mutation', taskId: 'new-c'
    }),
    error => error?.code === 'WORKSPACE_MUTATION_BLOCKED'
  );
  await assert.rejects(
    runWorkspaceOperation('mutation-quarantine', async () => {}, {
      mode: 'write', scope: 'workspace', taskId: 'maintenance-d'
    }),
    error => error?.code === 'WORKSPACE_MUTATION_BLOCKED'
  );

  const read = await runWorkspaceOperation('mutation-quarantine', async () => 'read-ok', {
    mode: 'read', scope: 'task', taskId: 'reader'
  });
  assert.equal(read, 'read-ok', 'mutation quarantine must not disable safe reads');

  releaseBlocker.resolve();
  await blocker;
  assert.equal(pendingWorkspaceOperations(), 0);
}

// Only the original quarantine creator may clear a proven-settled block.
{
  const alias = 'owned-quarantine-release';
  const original = blockWorkspaceMutations(alias, 'synthetic incomplete owner');
  const second = blockWorkspaceMutations(alias, 'another operation cannot take over');
  assert.equal(original.created, true);
  assert.equal(second.created, false);
  assert.equal(second.token, undefined, 'another operation may not acquire the existing block token');
  assert.equal(clearOwnedWorkspaceMutationBlock(alias, Symbol('other owner')), false);
  assert.equal(clearOwnedWorkspaceMutationBlock(alias, original.token), true);
  assert.equal(await runWorkspaceOperation(alias, async () => 'ready', { mode: 'write', scope: 'mutation', taskId: 'next' }), 'ready');
  assert.equal(clearOwnedWorkspaceMutationBlock(alias, original.token), false);
}

// Already-aborted requests fail before their operation starts and leave no lock.
{
  const controller = new AbortController();
  controller.abort(new Error('already closed'));
  let ran = false;
  await assert.rejects(
    runWorkspaceOperation('pre-aborted', async () => { ran = true; }, {
      mode: 'read', scope: 'task', taskId: 'task-d', signal: controller.signal
    }),
    error => error?.code === 'WORKSPACE_OPERATION_ABORTED'
  );
  assert.equal(ran, false);
  assert.equal(pendingWorkspaceOperations(), 0);
}


{
  const { workspaceMutationBlockSummary } = await import('../src/workspaceOperationQueue.js');
  const { buildWorkspaceStates, onWorkspaceStateChange } = await import('../src/workspaceState.js');
  const { workspaceCardView } = await import('../src/ui/features/workspaces/model.js');
  const { overviewWorkspaceStatus } = await import('../src/ui/features/home/index.js');
  const { filterActivityEntries } = await import('../src/ui/features/activity/model.js');
  const alias = 'old-taskless-block-fixture';
  const changes = [];
  const off = onWorkspaceStateChange(event => changes.push(event));
  const RealDate = globalThis.Date;
  const oldTimestamp = RealDate.now() - 2 * 3600000;
  try {
    globalThis.Date = class extends RealDate {
      constructor(...args) { super(...(args.length ? args : [oldTimestamp])); }
      static now() { return oldTimestamp; }
    };
    blockWorkspaceMutations(alias, 'private command --token SECRET not for projection');
  } finally { globalThis.Date = RealDate; off(); }
  const projection = workspaceMutationBlockSummary(alias);
  assert.equal(projection.blocked, true);
  assert.equal(projection.terminationCertainty, 'unknown');
  assert.doesNotMatch(JSON.stringify(projection), /SECRET|private command/);
  projection.blocked = false;
  assert.equal(workspaceMutationBlockSummary(alias).blocked, true, 'projection mutation cannot clear the authority');
  const config = { workspaces: { [alias]: { path: '/nonexistent-projection-fixture' } } };
  const operational = buildWorkspaceStates(config, [{ workspace: alias, status: 'completed', validation: 'passed', updatedAt: new Date().toISOString() }])[alias];
  const view = workspaceCardView({ alias, operational: { ...operational, exists: true } });
  assert.equal(view.statusLabel, 'Changes blocked');
  assert.equal(view.ready, false);
  assert.equal(overviewWorkspaceStatus({ alias, operational }), 'needs attention');
  assert.equal(changes.at(-1).state.mutationBlock.blocked, true, 'current-state live delta must originate from the block authority');
  assert.equal(filterActivityEntries([{ ts: new Date(oldTimestamp).toISOString(), status: 'blocked', workspace: alias }], { timeRange: '1h' }, Date.now()).length, 0);
  assert.equal(workspaceCardView({ alias, operational: { exists: true, mutationBlock: workspaceMutationBlockSummary(alias) } }).statusLabel, 'Changes blocked');
  assert.equal(await runWorkspaceOperation(alias, async () => 'new successful read', { mode: 'read' }), 'new successful read');
  await assert.rejects(() => runWorkspaceOperation(alias, async () => {}, { mode: 'write' }), error => error.code === 'WORKSPACE_MUTATION_BLOCKED');
  assert.equal(workspaceMutationBlockSummary('unblocked-fixture'), null);
}


{
  const fs = await import('node:fs');
  const os = await import('node:os');
  const path = await import('node:path');
  const { bindWorkspaceOperationIdentity, workspaceOperationAliases, workspaceMutationBlockSummary, onWorkspaceMutationBlockChange } = await import('../src/workspaceOperationQueue.js');
  const { executeToolCall } = await import('../src/tools/execution.js');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-queue-identity-'));
  const shared = path.join(root, 'shared');
  const separate = path.join(root, 'separate');
  fs.mkdirSync(shared);
  fs.mkdirSync(separate);
  const config = { stateDir: path.join(root, 'state'), workspaces: { 'identity-first': { path: shared }, 'identity-second': { path: shared } } };
  const run = (alias, handler) => executeToolCall({ config, name: OP.EDIT, executionName: OP.EDIT,
    effectiveArgs: { workspace: alias, returnDiff: false }, context: {},
    definition: { behavior: { concurrencyScope: 'mutation' }, handler }, started: Date.now() });
  try {
    const entered = deferred(), finish = deferred();
    let firstActive = false, overlap = false, secondEntered = false;
    const first = run('identity-first', async () => {
      firstActive = true;
      entered.resolve();
      await finish.promise;
      fs.writeFileSync(path.join(shared, 'first.txt'), 'fixture');
      firstActive = false;
      return { ok: true };
    });
    await entered.promise;
    assert.throws(() => bindWorkspaceOperationIdentity('identity-first', separate),
      error => error.code === 'WORKSPACE_IDENTITY_BUSY', 'active authority cannot be rebound');
    const second = run('identity-second', async () => {
      secondEntered = true;
      overlap = firstActive;
      fs.writeFileSync(path.join(shared, 'second.txt'), 'fixture');
      return { ok: true };
    });
    await new Promise(resolve => setTimeout(resolve, 50));
    assert.equal(secondEntered, false, 'dual-alias full-wrapper mutation waits on physical authority');
    finish.resolve();
    await Promise.all([first, second]);
    assert.equal(overlap, false);
    assert.equal(pendingWorkspaceOperations(), 0);
    const events = [];
    const off = onWorkspaceMutationBlockChange(event => events.push(event.alias));
    blockWorkspaceMutations('identity-first', 'fixture uncertainty');
    assert.equal(workspaceMutationBlockSummary('identity-second').blocked, true);
    assert.ok(events.includes('identity-first') && events.includes('identity-second'), 'projection preserves each display alias');
    bindWorkspaceOperationIdentity('identity-second', separate);
    assert.equal(workspaceMutationBlockSummary('identity-second'), null, 'old-root quarantine cannot contaminate an unrelated same-alias root');
    events.length = 0;
    blockWorkspaceMutations('identity-second', 'separate fixture uncertainty');
    assert.deepEqual(events, ['identity-second']);
    off();

    const gitRoot = path.join(root, 'git-root');
    const nested = path.join(gitRoot, 'nested');
    const linked = path.join(root, 'linked');
    const admin = path.join(gitRoot, '.git', 'worktrees', 'linked');
    fs.mkdirSync(nested, { recursive: true });
    fs.mkdirSync(admin, { recursive: true });
    fs.mkdirSync(linked);
    fs.writeFileSync(path.join(linked, '.git'), 'gitdir: ' + admin + '\n');
    fs.writeFileSync(path.join(admin, 'commondir'), '../..\n');
    bindWorkspaceOperationIdentity('identity-git-root', gitRoot);
    bindWorkspaceOperationIdentity('identity-git-nested', nested);
    bindWorkspaceOperationIdentity('identity-git-linked', linked);
    assert.deepEqual(new Set(workspaceOperationAliases('identity-git-root')),
      new Set(['identity-git-root', 'identity-git-nested', 'identity-git-linked']),
      'nested repository paths and linked worktrees share common Git authority');
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
}

// Exercise the production callback host with an inert, per-import faulted
// owner. No installed selector override or replacement package is exposed.
{
  const { registerHooks } = await import('node:module');
  const queue = new URL('../src/workspaceOperationQueue.js', import.meta.url);
  const stock = new URL('../src/workspaceQueueState.js', import.meta.url).href;
  const stockFactory = (await import(stock)).createWorkspaceQueueState;
  const trap = new WebAssembly.Instance(new WebAssembly.Module(Buffer.from(
    '0061736d0100000001040160000003020100070801047472617000000a05010300000b', 'hex'
  ))).exports.trap;
  const refuse = error => error?.code === 'WORKSPACE_QUEUE_UNAVAILABLE'
    && error.executed === false && error.retryable === false
    && !error.message.includes('unreachable');
  const cases = ['enqueue', 'advance', 'remove', 'timeout-remove', 'release', 'release-error',
    'invalid-ticket', 'invalid-writer', 'post-admit-observation', 'invalid-count'];
  for (const fault of cases) {
    const owner = stockFactory();
    const calls = [];
    let armed = false, heldTicket = 0, faultCount = 0;
    const name = ({
      'timeout-remove':'remove', 'release-error':'release', 'invalid-ticket':'advance',
      'invalid-writer':'writer', 'post-admit-observation':'readers', 'invalid-count':'pending'
    })[fault] ?? fault;
    const fixture = Object.fromEntries(Object.entries(owner).map(([method, invoke]) => [method, (...args) => {
      calls.push(method);
      const result = invoke(...args);
      if (method === 'advance' && result > 0 && !heldTicket) heldTicket = result;
      if (!armed || method !== name) return result;
      faultCount += 1;
      if (fault === 'invalid-ticket') return heldTicket;
      if (fault === 'invalid-writer') return 0x7fff_ffff;
      if (fault === 'invalid-count') return -1;
      return trap();
    }]));
    // Isolate each process-wide latch in its own module; inject only this
    // instance's private owner module during import, then remove the hook.
    const url = new URL(queue);
    url.searchParams.set('test-owner-fault', fault);
    const key = Symbol.for('relai.fixture.workspaceQueueFaultOwner');
    assert(!globalThis[key]);
    globalThis[key] = fixture;
    const hook = registerHooks({resolve(specifier, context, next) {
      if (specifier === './workspaceQueueState.js' && context.parentURL === url.href) {
        const source = 'const owner = globalThis[Symbol.for("relai.fixture.workspaceQueueFaultOwner")];'
          + 'export const createWorkspaceQueueState = () => owner;'
          + '// ' + fault;
        return {url:'data:text/javascript,' + encodeURIComponent(source),shortCircuit:true};
      }
      return next(specifier, context);
    }});
    let loaded;
    try { loaded = await import(url.href); }
    finally { hook.deregister(); delete globalThis[key]; }
    const run = loaded.runWorkspaceOperation;
    const drained = loaded.pendingWorkspaceOperations;
    const entered = deferred(), finish = deferred();
    let effects = 0;
    const ownFailure = new Error('original entered effect failed');
    const active = run('fault-lane', async () => {
      effects += 1;
      entered.resolve();
      await finish.promise;
      if (fault === 'release-error') throw ownFailure;
      return 'original result';
    }, {mode:'read'});
    const result = active.then(value => ({value}), error => ({error}));
    await entered.promise;
    assert.equal(drained(), 1);
    const queued = deferred();
    const forbidden = () => { effects += 1; return 'incorrectly entered'; };
    const extra = fault === 'invalid-ticket' ? 'other-lane' : 'fault-lane';
    // Invalid-ticket uses a shared-read admission on the already-held lane,
    // so its one real grant can be replaced with the old, already-held ID.
    const waitingSignal = new AbortController();
    const blocker = fault === 'invalid-ticket' ? run(extra, async () => {
      await finish.promise;
    }) : null;
    const waiting = run(extra, forbidden, {signal:waitingSignal.signal,
      ...(fault === 'timeout-remove' && {queueTimeoutMs:20}),
      onQueueState:({queuePosition}) => { assert.equal(queuePosition,1); queued.resolve(); }});
    const refusedWaiting = assert.rejects(waiting, refuse);
    await queued.promise;
    assert.equal(effects, 1);
    armed = true;
    let trigger;
    if (fault === 'remove') {
      assert.doesNotThrow(() => waitingSignal.abort());
    } else if (fault.startsWith('release')) {
      finish.resolve();
    } else if (fault !== 'timeout-remove') {
      trigger = assert.rejects(run(fault === 'invalid-ticket' ? 'fault-lane' : 'fault-trigger',
        forbidden, {mode:fault === 'invalid-ticket' ? 'read' : 'write'}), refuse);
    }
    await refusedWaiting;
    await trigger;
    assert.equal(faultCount, 1, fault + ': never contact a failed owner twice');
    if (!fault.startsWith('release')) {
      assert.equal(drained(), blocker ? 2 : 1, 'entered callbacks remain counted until they settle');
    }
    const stoppedAt = calls.length;
    await assert.rejects(run('new-fault-lane', forbidden), refuse);
    finish.resolve();
    await blocker;
    const outcome = await result;
    if (fault === 'release-error') assert.equal(outcome.error,ownFailure);
    else assert.deepEqual(outcome,{value:'original result'});
    assert.equal(drained(),0, fault + ': drain must not strand callbacks');
    assert.equal(effects,1, fault + ': no queued or newly requested effect after owner failure');
    assert.equal(calls.length,stoppedAt, fault + ': no retry or fallback owner calls');
  }
}

console.log('Workspace operation queue tests passed.');

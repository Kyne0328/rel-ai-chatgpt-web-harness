// Request-local attachment transport for the installed Rust owner. The existing
// writer alone owns lifecycle, recovery and the completion notification. A
// result body can exceed the protocol limit; only facts about its opaque slot
// travel over the private pipe. No key from a public argument selects a slot.
import { observeFallbackOperation, waitForFallbackNotification } from './fallbackExecutions.js';
import { principalFingerprint } from './principal.ts';
import { presentControlStatus } from '../tools/status.js';

function unavailable() {
  return Object.assign(new Error('The operation result observation is unavailable.'), {
    code:'FALLBACK_RECOVERY_UNAVAILABLE', retryable:true
  });
}

export function installedResultSource(config, args, context) {
  const { operationId, workspace, work_id:workId } = args;
  const principal = principalFingerprint(context.principal);
  const options = { config, workId, workspace, ...(context.connector ? { noticeScope:principal } : {}) };
  const maxWait = args.waitMs ?? (context.connector ? 5000 : 0);
  const delivery = context.resultWaitSignal || context.signal;
  let capture = null;
  let sequence = 0;
  let closed = false;
  function current(slot = null) {
    return capture?.current(slot) && principalFingerprint(context.principal) === principal
      && (!context.connector || context.authorizedWorkspaces?.includes(capture.facts.workspace));
  }
  return {
    async observe(turn, waitMs, channelSignal) {
      if (closed || turn !== sequence + 1 || turn > 2 || !Number.isSafeInteger(waitMs)
        || waitMs !== (turn === 1 ? 0 : maxWait)) throw unavailable();
      sequence = turn;
      channelSignal.throwIfAborted();
      if (turn === 2) {
        if (!current() || maxWait <= 0 || capture.facts.status !== 'running') throw unavailable();
        const signal = delivery ? AbortSignal.any([channelSignal, delivery]) : channelSignal;
        if (!signal.aborted) {
          await waitForFallbackNotification(operationId, {waitMs,signal,deadlineAtMs:context.deadlineAtMs});
        }
        channelSignal.throwIfAborted();
        if (!current()) throw unavailable();
      }
      const prior = capture;
      capture = observeFallbackOperation(operationId, options);
      if (prior && !prior.current()) throw unavailable();
      if (capture && !current()) capture = null;
      return { principal, interrupted:Boolean(delivery?.aborted), record:capture?.facts ?? null };
    },
    async finish(plan) {
      if (closed || sequence < 1 || plan?.sequence !== sequence || plan.operationId !== operationId) throw unavailable();
      closed = true;
      if (plan.ok === false && plan.errorCode === 'OPERATION_NOT_FOUND') {
        const { sequence:_sequence, ...failure } = plan;
        return failure;
      }
      if (plan.ok !== true || plan.operation?.operationId !== operationId
        || ![null,0,1,2].includes(plan.slot) || !current(plan.slot)
        || plan.operation.revision !== Math.max(1,capture.facts.revision)
        || plan.operation.status !== capture.facts.status
        || !Array.isArray(plan.attach) || !Array.isArray(plan.summary)) throw unavailable();
      const operation = materializeOperation(capture,plan,true);
      const value = await presentControlStatus(config, args, context, operation);
      if (!current(plan.slot)) throw unavailable();
      return value;
    }
  };
}

// The verified Rust plan chooses fields, result slot and recovery policy.
// The host can attach only captured objects from this exact request.
export function materializeOperation(capture, plan, includeBody) {
  const operation = { ...plan.operation };
  for (const key of plan.attach) {
    if (!Object.hasOwn(capture.fields,key)) throw unavailable();
    const field = key === 'workId' ? 'work_id' : key;
    operation[field] = capture.fields[key];
  }
  if (plan.fillUpdated) operation.updatedAt = capture.fields.startedAt;
  if (plan.output) Object.assign(operation,capture.output);
  if (plan.deadline) operation.deadlineAt = new Date(capture.facts.deadlineMs).toISOString();
  if (plan.slot !== null) {
    if (!capture.facts.bodies[plan.slot].object) throw unavailable();
    const result = capture.bodies[plan.slot];
    if (includeBody) operation.result = result;
    operation.resultSummary = Object.fromEntries(plan.summary.filter(key =>
      Object.hasOwn(result,key) && result[key] !== undefined).map(key => [key,result[key]]));
  }
  return operation;
}

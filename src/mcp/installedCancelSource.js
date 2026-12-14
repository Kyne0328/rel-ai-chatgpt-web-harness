// Only the authenticated live host owns task AbortControllers and cleanup.
// The child consumes a single acknowledgement of its exact chosen operation;
// private reasons, process details and progress never leave this invocation.
import { principalFingerprint, principalKind } from './principal.ts';
import { PRINCIPAL_KIND } from './contracts.ts';
import { observeTaskHistoryClearRevision } from '../taskHistoryStorage.ts';
import { readTaskHistorySessionRecord } from '../taskHistoryStore.ts';
import { getCurrentToolActivityContext, getToolActivity } from '../toolActivity.js';
import { sanitizeDisplayText } from '../taskObservability.js';
import { applyCancellationControls, readCancellationSession } from '../tools/cancellation.js';

function stale() {
  return Object.assign(new Error('The admitted cancellation scope is no longer available.'), {
    code:'NATIVE_WORK_CANCEL_UNAVAILABLE', retryable:false
  });
}

export function installedCancelTurn(config, args, context) {
  const admission = context.requestTaskContext, session = admission?.session;
  const workId = context.taskId, workspace = String(session?.workspace || '').trim();
  const actor = principalFingerprint(context.principal), owner = session?.principalFingerprint;
  const localControl = admission?.trustedLocalTaskControl === true && !context.connector
    && principalKind(context.principal) === PRINCIPAL_KIND.LOCAL_TRUSTED;
  const epoch = admission?.cancelWriter?.clearRevision;
  const original = getCurrentToolActivityContext();
  const terminal = session?.status === 'cancelled';
  const reason = sanitizeDisplayText(args.reason || 'Work session cancelled by request.', 500);
  let atRisk = false, finished = false, pending, proof;
  function current() {
    context.cancelControlSignal?.throwIfAborted();
    if (!workId || admission?.taskId !== workId || (session?.id || session?.taskId) !== workId
      || !owner || (!localControl && owner !== actor) || principalFingerprint(context.principal) !== actor
      || session.principalFingerprint !== owner || (session.workspace || '') !== workspace
      || observeTaskHistoryClearRevision(config) !== epoch) throw stale();
  }
  current();
  async function apply(intent) {
    current();
    const tasks = getToolActivity().tasks;
    const record = readTaskHistorySessionRecord(config,workId,{reconcileInactive:true,persistReconciliation:false,
      activeTaskIds:tasks.map(task => String(task.id || task.taskId || '')).filter(Boolean)});
    if (!record || record.id !== workId || record.principalFingerprint !== owner
      || (record.workspace || '') !== workspace || (record.status === 'cancelled') !== terminal
      || ['completed','failed'].includes(record.status)) throw stale();
    if (intent.command === 'observe') {
      const projected = readCancellationSession(config,workId,tasks);
      if (projected?.id !== workId || projected.status !== 'cancelled'
        || (projected.workspace || '') !== workspace || projected.endedAt !== record.endedAt) throw stale();
      proof = {initial:projected,settled:projected,held:false};
    } else {
      const invocation = getCurrentToolActivityContext();
      const live = tasks.find(task => task.id === workId);
      if (!live || live.principalFingerprint !== owner || (live.workspace || '') !== workspace
        || invocation?.taskId !== workId || !invocation.operationId || original?.operationId !== invocation.operationId
        || original.taskId !== workId) throw stale();
      // Task abort is intentional from this point. Caller/deadline remain
      // bound to the child; holder cleanup must drain even after owner loss.
      context.signal?.throwIfAborted();
      current();
      atRisk = true;
      proof = await applyCancellationControls(config,workId,intent.cleanupWorkspace,reason,context,tasks,invocation);
    }
    const {initial,settled,processCleanup,held} = proof;
    const status = settled.status;
    if (!terminal && (initial.taskId !== workId || settled.taskId !== workId)) throw stale();
    current();
    return {workId,owner,epoch,initial:initial.status,status,held,cleaned:Boolean(processCleanup),
      duplicate:terminal || initial.duplicate,endReason:Boolean(initial.endReason),
      terminalReason:Boolean(initial.terminalReason),activity:Boolean(initial.currentActivity),
      endedAt:Boolean(settled.endedAt),cancelledAt:Boolean(settled.cancelledAt)};
  }
  return Object.freeze({
    input:{action:'cancel',work_id:workId,workspace,owner,epoch,status:session.status},
    localControl,
    unavailable:admission.cancelWriter.unavailable,
    get stopAtRisk() { return atRisk; },
    exchange(intent, fingerprint) {
      if (pending || finished || actor !== fingerprint || Object.keys(intent).length !== 5
        || intent.workId !== workId || intent.owner !== owner || intent.epoch !== epoch
        || intent.command !== (terminal ? 'observe' : 'cancel') || intent.cleanupWorkspace !== (terminal ? '' : workspace)) {
        throw stale();
      }
      pending = apply(intent);
      return pending;
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      if (!proof || finished || body.ok !== true || body.work_id !== workId || body.epoch !== epoch
        || body.status !== proof.settled.status || body.duplicate !== (terminal || proof.initial.duplicate)
        || body.progress !== null || Object.keys(body).length !== (proof.processCleanup ? 11 : 10)
        || (proof.processCleanup ? body.processCleanup !== null : Object.hasOwn(body,'processCleanup'))) throw stale();
      current();
      finished = true;
      const {initial,settled,processCleanup} = proof;
      const facts = {endReason:initial.endReason,terminalReason:initial.terminalReason,
        currentActivity:initial.currentActivity,endedAt:settled.endedAt,cancelledAt:settled.cancelledAt};
      for (const [key,allowed] of [['endReason',['endReason']],['terminalReason',['terminalReason','currentActivity']],
        ['endedAt',['endedAt']],['cancelledAt',['cancelledAt','endedAt']]]) {
        // A response cannot drop an observed timestamp or replace a private
        // reason with a fallback after the irreversible controller handoff.
        const slot = allowed.find(name => facts[name]);
        if (slot) {
          if (body[key] !== slot) throw stale();
          body[key] = facts[slot];
        } else if (!(key === 'endReason' && body[key] === 'explicit_cancellation')
          && !(key === 'terminalReason' && body[key] === 'Work session cancelled.')
          && !(['endedAt','cancelledAt'].includes(key) && body[key] === null)) throw stale();
      }
      delete body.epoch;
      body.progress = initial.progress;
      if (processCleanup) body.processCleanup = processCleanup;
      return body;
    }
  });
}

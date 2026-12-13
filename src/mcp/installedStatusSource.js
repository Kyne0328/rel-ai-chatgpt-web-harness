// Same authenticated, serialized writer turn as Result. This adapter snapshots
// the host-owned lifecycle once; neither operation bodies nor task text cross
// the pipe. Only the Rust owner selects a receipt, page, cursor or body.
import { observeStatusOperations } from './fallbackExecutions.js';
import { materializeOperation } from './installedResultSource.js';
import { principalFingerprint } from './principal.ts';
import { operationScope, presentControlStatus } from '../tools/status.js';

function unavailable() {
  return Object.assign(new Error('The admitted Work status changed.'), {
    code:'TASK_HISTORY_UNAVAILABLE',retryable:true
  });
}

export function installedStatusSource(config, args, context) {
  const { work_id:workId, operationId } = args;
  const principal = principalFingerprint(context.principal);
  const admission = context.requestTaskContext;
  const task = workId ? {id:workId, workspace:admission?.session?.workspace || '', owner:principal} : null;
  const matches = session => !task || (admission?.taskId === task.id && context.taskId === task.id
    && session?.id === task.id && (session.taskId == null || session.taskId === task.id)
    && (session.workspace || '') === task.workspace && session.principalFingerprint === task.owner);
  const valid = () => matches(admission?.session) && principalFingerprint(context.principal) === principal;
  const captures = new Map(), slots = [];
  let rows, sequence = 0, offset = 0, closed = false;
  const batchSize = 8;
  const capture = () => {
    const options = operationScope(config,args,context);
    // A specific operation can be recovered directly even if its Work index
    // has since been compacted; do not infer page membership from that hit.
    const exact = observeStatusOperations(operationId, options);
    const page = observeStatusOperations(workId, options);
    for (const row of [...exact,...page]) {
      if (!context.connector || context.authorizedWorkspaces?.includes(row.facts.workspace)) {
        captures.set(row.facts.operationId,row);
      }
    }
    if (captures.size > 256) throw unavailable();
    const members = new Set(page.map(row => row.facts.operationId));
    const ids = [...captures.keys()].sort((a,b) => a.localeCompare(b));
    rows = [...captures.values()].map(row => ({
      record:row.facts, startedAt:row.fields.startedAt,
      member:members.has(row.facts.operationId), order:ids.indexOf(row.facts.operationId)
    }));
  };
  const attach = (plan, allowBody) => {
    const row = captures.get(plan?.operationId);
    if (!row || plan.operation?.operationId !== row.facts.operationId || ![null,0,1,2].includes(plan.slot)
      || !row.current(plan.slot) || !Array.isArray(plan.summary) || !Array.isArray(plan.attach)
      || plan.operation.revision !== Math.max(1,row.facts.revision) || plan.operation.status !== row.facts.status
      || (plan.includeBody && (!allowBody || args.includeResult === false || operationId !== plan.operationId))) {
      throw unavailable();
    }
    slots.push([row,plan.slot]);
    return materializeOperation(row,plan,plan.includeBody === true);
  };
  return {
    async observe(turn,waitMs,signal) {
      signal.throwIfAborted();
      if (closed || turn !== sequence + 1 || turn > 32 || waitMs !== 0 || !valid()
        || (rows && offset >= rows.length)) throw unavailable();
      if (turn === 1) capture();
      sequence = turn;
      const batch = rows.slice(offset,offset + batchSize);
      offset += batch.length;
      return {principal,task,backgroundMode:context.backgroundStatusMode === true,rows:batch,more:offset < rows.length};
    },
    async finish(plan) {
      if (closed || sequence < 1 || offset !== rows.length || plan?.sequence !== sequence || !valid()) throw unavailable();
      closed = true;
      if (plan.ok === false && plan.errorCode === 'OPERATION_NOT_FOUND' && operationId && plan.operationId === operationId) {
        const {sequence:_sequence,...failure} = plan;
        return failure;
      }
      if (plan.ok === false && plan.errorCode === 'INVALID_OPERATION_CURSOR') {
        throw Object.assign(new Error('Invalid operationCursor. Start a new status page without a cursor.'), {code:plan.errorCode});
      }
      if (plan.ok !== true || plan.local !== !context.connector || typeof plan.compact !== 'boolean'
        || typeof plan.aliasOnly !== 'boolean' || Boolean(plan.page) !== Boolean(workId)
        || (operationId && plan.operation?.operationId !== operationId)) throw unavailable();
      const operation = plan.operation ? attach(plan.operation,true) : null;
      const page = plan.page ? {...plan.page, operations:plan.page.operations.map(row =>
        ({...attach(row,false),cursor:row.cursor}))} : null;
      const value = await presentControlStatus(config,args,context,operation,{...plan,page,matches});
      if (!valid() || slots.some(([row,slot]) => !row.current(slot))) throw unavailable();
      return value;
    }
  };
}

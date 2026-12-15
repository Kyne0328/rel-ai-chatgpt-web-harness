// Begin owns no second writer. A closed child authorizes one existing host
// reservation/recovery and one initial plan. A failed or stale selection
// cannot produce a dispatch, create an unscoped session or run a fallback.
import { principalFingerprint } from './principal.ts';
import { getToolActivity } from '../toolActivity.js';
import { observeTaskHistoryClearRevision } from '../taskHistoryStorage.ts';
import { withTaskPlanWriter, publishTaskPlan } from '../tools/taskProgress.js';
import { units, requestedStep, decodeStep } from './installedPlanSource.js';

function stale() {
  return Object.assign(new Error('The admitted Work start changed.'), {code:'TASK_HISTORY_UNAVAILABLE', retryable:false});
}

export function installedBeginTurn(config, args, context, id, epoch) {
  const owner = principalFingerprint(context.principal);
  const workspace = String(args.workspace || '').trim();
  const input = {
    action:'begin', work_id:id, epoch, owner, workspace,
    mode:args.mode, goal:args.goal, strategy:args.strategy,
    monitor_options:['successCriteria','brief','conversationUrl','chatgptProjectName'].some(k => args[k] !== undefined),
    conversation:Boolean(String(context.conversationId || '').trim()),
    title:args.title ? units(args.title.trim()) : null,
    objective:units(String(args.objective || '').trim()),
    steps:args.steps?.map(requestedStep)
  };
  let decision, forward, bound, consumed = false, confirmed = false;
  function check() {
    context.signal?.throwIfAborted();
    if (observeTaskHistoryClearRevision(config) !== epoch || principalFingerprint(context.principal) !== owner) throw stale();
  }
  function live() {
    check();
    const task = getToolActivity().tasks.find(row => (row.id || row.taskId) === bound);
    if (!task || task.principalFingerprint !== owner || (task.workspace || '') !== workspace
      || task.cancellationRequestedAt) throw stale();
    return task;
  }
  return Object.freeze({
    input,
    async finish(body) {
      check();
      if (decision || body.ok !== true || body.work_id !== id || body.owner !== owner || body.epoch !== epoch
        || body.workspace !== workspace || !['normal','goal','loop'].includes(body.mode)
        || (body.mode === 'normal' ? body.strategy !== null : !['fixed','adaptive'].includes(body.strategy))
        || typeof body.reuse !== 'boolean' || (body.reuse && !input.conversation)
        || body.seed !== !input.steps || !Array.isArray(body.steps) || body.steps.length > 50
        || (body.seed && body.steps.length !== 1)) throw stale();
      // Explicit steps have already been displayed and ordered by Rust. A
      // default seed is raw UTF-16, bounded by Rust before display cleanup.
      const steps = body.steps.map(decodeStep);
      const selected = body.seed ? [requestedStep(steps[0])].filter(row => row.title.length).map(decodeStep) : steps;
      decision = {mode:body.mode, strategy:body.strategy, reuse:body.reuse, steps:selected};
      return {ok:true};
    },
    deferDispatch(send) {
      if (forward || !decision) throw stale();
      forward = send;
    },
    grant() {
      if (!decision) throw stale();
      return Object.freeze({
        id, epoch, reuse:decision.reuse,
        bind(session, reserved) {
          check();
          if (bound) throw stale();
          if (session) {
            if (!decision.reuse || reserved || session.principalFingerprint !== owner
              || (session.workspace || '') !== workspace
              || session.correlation?.conversationId !== String(context.conversationId || '').trim()) throw stale();
            bound = session.id || session.taskId;
          } else {
            if (reserved !== id) throw stale();
            bound = id;
          }
          if (!bound) throw stale();
          return execution => {
            if (consumed || execution?.taskId !== bound || principalFingerprint(execution.principal) !== owner) throw stale();
            live();
            consumed = true;
            const {mode,strategy,steps} = decision;
            let initialized = false;
            return {mode, strategy, initialize(service, work, options) {
              if (initialized || service !== config || work !== bound) throw stale();
              initialized = true;
              return withTaskPlanWriter(config, work, () => {
                const current = live(), before = current.plan || {revision:0,steps:[]};
                if (before.steps.length) return {changed:false,plan:before};
                const changed = steps.length > 0;
                const plan = {revision:before.revision + Number(changed),steps};
                return publishTaskPlan(config, work, current, {changed,plan}, undefined,
                  {workId:work,principalFingerprint:owner,workspace,clearRevision:Number(epoch),
                    terminal:false,planBefore:JSON.stringify(before)});
              }, options);
            }};
          };
        },
        confirm(work) {
          if (!consumed || confirmed || work !== bound) throw stale();
          confirmed = true;
          forward?.();
        }
      });
    }
  });
}

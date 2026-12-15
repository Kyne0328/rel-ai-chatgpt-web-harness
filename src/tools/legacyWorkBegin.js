import { validateWorkMode } from '../goalCommands.js';
import { applyTaskProgressPatch } from './taskProgress.js';

function defaultTaskSteps(args = {}) {
  const title = String(args.title || args.objective || 'Complete requested work').trim().slice(0, 300) || 'Complete requested work';
  const objective = String(args.objective || '').trim();
  return [{
    id: 'goal',
    title,
    ...(objective && objective !== title ? { detail: objective.slice(0, 500) } : {}),
    status: 'in_progress'
  }];
}

export function consumeWorkBegin(args) {
  const mode = validateWorkMode(args);
  const strategy = args.strategy || (args.goal === true ? 'fixed' : 'adaptive');
  const steps = Array.isArray(args.steps) && args.steps.length ? args.steps : defaultTaskSteps(args);
  return {mode, strategy, initialize:(config, id, context) =>
    applyTaskProgressPatch(config, id, {steps}, undefined, context)};
}

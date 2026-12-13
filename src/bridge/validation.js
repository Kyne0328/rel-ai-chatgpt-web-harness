// The ordinary installed Linux role removes this whole legacy owner.
import { runProcess } from '../process.js';
import { hasRequestedChecks, discoverVerifyCandidates } from './validationChecks.js';
import { observeValidationResults } from './diagnosticProjection.js';
import { verificationInputs, noVerificationUnits, runVerificationPlan, finishVerification } from './validationHost.js';

function normalizeVerifyChecks(args, root, level) {
  return selectVerifyChecks(discoverVerifyCandidates(args, root, level));
}

function selectVerifyChecks({ candidates, aliasNormalizations }) {
  const checkUnits = [];
  const skippedChecks = [];
  const seen = new Set();
  for (const { unit } of candidates) {
    const { command, cwd } = unit;
    if (!command) {
      skippedChecks.push({ command: '', reason: 'empty' });
      continue;
    }
    const identity = `${command}\u0000${cwd}`;
    if (seen.has(identity)) {
      skippedChecks.push({ command, cwd, reason: 'duplicate' });
      continue;
    }
    seen.add(identity);
    checkUnits.push(unit);
  }
  return { checks: checkUnits.map(item => item.command), checkUnits, skippedChecks, aliasNormalizations };
}

async function relaiVerify(workspace, config, args = {}, context = {}) {
  const completionRetryCount = Math.max(0, Number(context.completionRetryCount || 0));
  const state = await verificationInputs(workspace, config, args, context);
  const units = selectVerifyChecks(state.discovery);
  if (!units.checks.length) return noVerificationUnits(state, units.skippedChecks);
  const fullOutput = Boolean(args.fullOutput);
  const plan = { ...units, stopOnFailure:args.stopOnFailure !== false, fullOutput, tailChars:fullOutput ? 40000 : 4000 };
  const outcome = await runVerificationPlan(state, plan, ({command}, _index, options) =>
    runProcess(command, [], { ...options, shell:true, commandString:command }, config));
  const observations = observeValidationResults(outcome.results);
  const verdict = observations.conclude(outcome.contextFacts);
  if (outcome.contextFacts.scopeChanged && state.complete && !verdict.cancelled && completionRetryCount < 1) {
    return relaiVerify(workspace, config, args, { ...context, completionRetryCount: completionRetryCount + 1 });
  }
  return finishVerification(state, plan, outcome, observations, { ...verdict, finalize:state.complete && verdict.ok });
}

export { relaiVerify, hasRequestedChecks, normalizeVerifyChecks };

// Unselected platforms only. The Linux release replaces this entire file.
export async function computerBatch(workspace, _config, parentArgs, _context, slot) {
  const {app, tier, signal, steps} = slot;
  const base = (action, fields) => ({ok:true,workspace:workspace.alias,action,platform:process.platform,...fields});
  slot.begin();
  const results = [];
  let failed = false, mutationUnknown = false;
  for (const step of steps) {
    if (failed) {
      results.push(base(String(step.action || 'unknown'),{ok:false,executed:false,skipped:true}));
      continue;
    }
    signal.throwIfAborted();
    try {
      const args = {...step,app:step.app || app};
      for (const field of ['windowTitle','windowId','observationId','profile','semanticObservationId','perception']) {
        if (parentArgs[field] && !step[field]) args[field] = parentArgs[field];
      }
      const action = slot.normalize(args.action);
      if (['batch','stop','status','approve_app','revoke_app'].includes(action)) {
        throw new Error(`batch does not support nested '${action}' actions.`);
      }
      results.push(await slot.run(action,args));
    } catch (error) {
      failed = true;
      mutationUnknown = error?.outcomeUnknown === true;
      results.push(base(String(step.action || 'unknown'),{ok:false,
        ...(mutationUnknown ? {mutationUnknown:true,
          ...(typeof error.terminationConfirmed === 'boolean' ? {terminationConfirmed:error.terminationConfirmed} : {})} : {executed:false}),
        error:error instanceof Error ? error.message : String(error || 'batch step failed')
      }));
    }
  }
  slot.touch();
  return base('batch',{
    ...(mutationUnknown ? {ok:false,mutationUnknown:true,
      error:'Native input may already have taken effect. Inspect the app before retrying. Any remaining batch steps were skipped.'} : {executed:!failed}),
    count:results.length,failed,results,app,tier
  });
}

// Standalone/source renderer. The Linux x64 npm and DEB installers replace
// this whole module; the shared session and adapter live in computerManager.
export async function renderComputerStatus(observe) {
  const {enabled,engine,approvedApps,lock,environment,failure} = await observe();
  const lockState = lock ? {
    controlling:true, lockedBy:lock.holder, lockSince:lock.since,
    banner:`Computer control active for '${lock.holder}'. Send relai_computer stop or abort (Esc) to release.`
  } : {controlling:false};
  const failed = failure !== undefined;
  const error = failed ? failure : environment?.error;
  return {
    ok:true, action:'status', enabled,
    available:!failed && environment?.available === true,
    platform:String(environment?.platform || process.platform),
    engine:engine || '@midscene/computer',
    ...(failed ? {} : {displays:Number(environment?.displays || 0)}),
    approvedApps, ...lockState,
    ...(failed || error ? {message:`Computer control runtime is unavailable: ${error}`} : {})
  };
}

export async function computerStatus(workspace,_config,_args,_context,observe) {
  return {...await renderComputerStatus(observe),workspace:workspace.alias};
}

// Source/other platforms only. Selected Linux packages replace this module.
export async function computerStop(workspace,_config,_args,_context,observe) {
  const slot = observe();
  if (slot.lock === 'foreign') return slot.deny();
  const released = slot.lock === 'owned';
  slot.retire(released,slot.active);
  return {ok:true,workspace:workspace.alias,action:'stop',platform:process.platform,
    executed:true,released,controlling:false,
    ...(slot.active ? {message:'Older queued actions were stopped. Input already sent to an app may still finish; check its state before retrying.'} : {})};
}

// Only the unselected registration decides app changes locally.
export async function computerApp(workspace,_config,args,_context,observe,beforeLegacyRevoke) {
  const approve = args.action === 'approve_app';
  if (!approve) beforeLegacyRevoke();
  const slot = observe();
  if (approve && !slot.app) throw new Error('approve_app requires a non-empty app name.');
  const change = approve === slot.member ? 'keep' : approve ? 'add' : 'delete';
  const approvedApps = slot.apply(change,!approve);
  return {ok:true,workspace:workspace.alias,action:args.action,platform:process.platform,
    app:slot.app,approved:approve,approvedApps,
    ...(approve ? {tier:slot.tier,...(slot.warning ? {warning:slot.warning} : {})} : {})};
}

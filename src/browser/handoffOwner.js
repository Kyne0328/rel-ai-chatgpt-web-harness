// Unselected roles only. Linux archives and Debian release inputs replace
// this complete module, not a run-time fallback or a configurable selector.
export async function browserHandoff(workspace, _config, _args, _context, lease) {
  const {page,...slot} = await lease.switchControl(lease.observe() === 'active' ? 'keep' : 'create');
  return {ok:true,workspace:workspace.alias,action:'handoff',...slot,status:'user_input_required',...page};
}

// Stock builds only; the Linux production packages replace this whole owner.
export async function browserCloseTab(workspace, _config, _args, _context, lease) {
  await lease.close();
  return {ok:true,workspace:workspace.alias,action:'close_tab',status:'closed',...lease.facts()};
}

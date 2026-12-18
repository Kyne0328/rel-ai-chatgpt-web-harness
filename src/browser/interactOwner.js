// Unselected roles only. Installed Linux packages replace this registration.
export async function browserInteract(workspace, _config, args, _context, lease) {
  const result = await lease.waitForCaller(lease.perform(args, lease.timeout(), lease.signal));
  return {ok:true,workspace:workspace.alias,action:'interact',...lease.metadata(),...result};
}

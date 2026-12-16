// Unselected roles only. Both installed Linux packages replace this complete
// registration with the canonical Browser Open Tab binding.
export async function browserOpenTab(workspace, _config, args, _context, lease) {
  const {result, ...slot} = await lease.withNewPage(page => args.url
    ? page.navigate(lease.normalizedDestination(), lease.timeout())
    : page.describe(), lease.signal);
  return {ok:true,workspace:workspace.alias,action:'open_tab',sessionId:lease.session,...slot,...result};
}

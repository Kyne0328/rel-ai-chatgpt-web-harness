// Unselected roles only. Installed Linux packages replace this complete
// registration with the canonical Browser Status binding.
export async function browserStatus(workspace, _config, args, _context, source) {
  const base = {ok:true, workspace:workspace.alias, action:'status'};
  if (args.sessionId) {
    const row = await source.detail();
    return {...base, sessionId:row.id, activeTabId:row.active, profile:row.mode, handoff:row.handoff, tabs:row.tabs};
  }
  const owned = source.inventory();
  return {...base, activeSessionCount:owned.length, sessions:owned.map(row => ({
    sessionId:row.id, tabCount:row.tabs, activeTabId:row.active, browserProduct:row.product, profile:row.mode,
    browserEngine:'chromium', inUse:row.task, handoff:row.handoff, createdAt:row.created
  }))};
}

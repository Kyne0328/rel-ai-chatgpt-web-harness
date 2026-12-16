// Unselected roles only. Ordinary Linux packages replace this exact file,
// so the installed route cannot fall back to Node's Tabs projection.
export async function browserTabs(workspace, _config, _args, _context, observe) {
  const session = await observe();
  session.verify();
  return {
    ok:true, workspace:workspace.alias, action:'tabs', sessionId:session.id,
    activeTabId:session.active, profile:session.mode, handoff:session.handoff,
    tabs:session.tabs, count:session.tabs.length
  };
}

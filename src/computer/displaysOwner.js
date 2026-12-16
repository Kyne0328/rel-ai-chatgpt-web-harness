// Stock registration for unselected platforms. The canonical Linux packages
// replace its entire body: the adapter may supply other actions, but no
// installed Displays action can call this old projection.
export async function computerDisplays(workspace,_config,_args,_context,adapter) {
  const displays = await adapter.listDisplays();
  return {ok:true,workspace:workspace.alias,action:'displays',platform:process.platform,
    displays,count:displays.length,engine:adapter.engine || '@midscene/computer'};
}

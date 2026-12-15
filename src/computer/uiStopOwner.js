// Stock roles only. The Linux production packages replace this module in full.
export async function uiStop(workspace, _config, _args, _context, lease) {
  try {
    await lease.close();
    return {ok:true,workspace:workspace.alias,action:'stop',sessionId:lease.sessionId,status:'stopped'};
  } catch (error) {
    return {ok:false,workspace:workspace.alias,action:'stop',sessionId:lease.sessionId,
      error:error instanceof Error ? error.message : String(error || 'unknown error')};
  }
}

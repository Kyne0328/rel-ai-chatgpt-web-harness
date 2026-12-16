// Stock registration, replaced only in the installed Linux service roles.
export async function browserStop(workspace, _config, _args, _context, lease) {
  try {
    await lease.close();
    return {ok:true,workspace:workspace.alias,action:'stop',sessionId:lease.sessionId,status:'stopped'};
  } catch (error) {
    return {ok:false,workspace:workspace.alias,action:'stop',sessionId:lease.sessionId,
      error:error instanceof Error ? error.message : String(error || 'unknown error')};
  }
}

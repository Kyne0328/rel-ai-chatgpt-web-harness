// Stock roles only. The Linux production packages replace this module in full.
import { normalizeViewport } from './webPolicy.ts';

export async function uiViewport(workspace, _config, args, _context, lease) {
  if (args.width == null || args.height == null) throw new Error('viewport requires width and height.');
  const result = await lease.resize(normalizeViewport(args.width,args.height));
  return {ok:true,workspace:workspace.alias,action:'viewport',sessionId:lease.sessionId,...result};
}

export async function uiStop(workspace, _config, _args, _context, lease) {
  try {
    await lease.close();
    return {ok:true,workspace:workspace.alias,action:'stop',sessionId:lease.sessionId,status:'stopped'};
  } catch (error) {
    return {ok:false,workspace:workspace.alias,action:'stop',sessionId:lease.sessionId,
      error:error instanceof Error ? error.message : String(error || 'unknown error')};
  }
}

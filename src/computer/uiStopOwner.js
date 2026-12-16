// Stock roles only. The Linux production packages replace this module in full.
import { MAX_SNAPSHOT_CHARS, boundText, clampInteger, normalizeViewport, resolveUiRoute, timeoutFor } from './webPolicy.ts';

export async function uiConsole(workspace, _config, args, _context, lease) {
  const cleared = args.clear === true;
  const captured = lease.take(clampInteger(args.maxEntries, 1, 200, 100), cleared);
  return {ok:true,workspace:workspace.alias,action:'console',sessionId:lease.sessionId,
    ...captured,count:captured.consoleEntries.length,cleared};
}

export async function uiNetwork(workspace, _config, args, _context, lease) {
  const cleared = args.clear === true;
  const captured = lease.take(clampInteger(args.maxEntries, 1, 200, 100), cleared);
  return {ok:true,workspace:workspace.alias,action:'network',sessionId:lease.sessionId,
    ...captured,count:captured.networkEntries.length,cleared};
}

export async function uiStart(workspace, _config, args, _context, lease) {
  const {width,height} = normalizeViewport(args.width,args.height);
  const launched = await lease.launch(width,height,args.headless !== false,timeoutFor(args.timeoutMs));
  return {ok:true,workspace:workspace.alias,action:'start',...launched};
}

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

export async function uiSnapshot(workspace, _config, args, _context, lease) {
  const {url,title,prefix} = await lease.capture(timeoutFor(args.timeoutMs), MAX_SNAPSHOT_CHARS + 1);
  const bounded = boundText(prefix, MAX_SNAPSHOT_CHARS);
  return {ok:true,workspace:workspace.alias,action:'snapshot',sessionId:lease.sessionId,
    url,title,snapshot:bounded.text,truncated:bounded.truncated};
}

export async function uiReload(workspace, _config, args, _context, lease) {
  const result = await lease.reload(timeoutFor(args.timeoutMs));
  return {ok:true,workspace:workspace.alias,action:'reload',sessionId:lease.sessionId,...result};
}

export async function uiScreenshot(workspace, _config, args, _context, lease) {
  const result = await lease.captureImage(args.fullPage === true);
  return {ok:true,workspace:workspace.alias,action:'screenshot',sessionId:lease.sessionId,...result};
}

export async function uiNavigate(workspace, _config, args, _context, lease) {
  const result = await lease.navigate(resolveUiRoute(lease.origin, args.route), timeoutFor(args.timeoutMs));
  return {ok:true,workspace:workspace.alias,action:'navigate',sessionId:lease.sessionId,...result};
}

export async function uiInteract(workspace, _config, args, _context, lease) {
  const result = await lease.interact(args, timeoutFor(args.timeoutMs));
  return {ok:true,workspace:workspace.alias,action:'interact',sessionId:lease.sessionId,...result};
}

import { normalizeDesktopUri } from '../contracts/desktopValidation.js';

export async function openDesktopUri(workspace, _config, args, _context, bridge) {
  if (!bridge) throw new Error('Structured desktop operations require the Rel.AI desktop launcher.');
  const uri = normalizeDesktopUri(args.uri);
  const native = await bridge({action:'open_uri',uri});
  const platform = String(native?.platform || '').trim();
  return {ok:true,workspace:String(workspace.alias || ''),action:'open_uri',...(platform ? {platform} : {}),uri};
}

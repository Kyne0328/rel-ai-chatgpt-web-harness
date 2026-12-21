import { normalizeApplication } from '../contracts/desktopValidation.js';

export async function launchDesktopApplication(workspace, _config, args, _context, bridge) {
  if (!bridge) throw new Error('Structured desktop operations require the Rel.AI desktop launcher.');
  const application = normalizeApplication(args.application);
  const native = await bridge({action:'launch_application', application});
  const platform = String(native?.platform || '').trim();
  return {ok:true,workspace:String(workspace.alias || ''),action:'launch_application',
    ...(platform ? {platform} : {}),application};
}

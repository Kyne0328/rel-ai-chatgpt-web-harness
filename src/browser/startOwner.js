// Stock registration, byte-replaced in normal installed Linux packages.
import { normalizeViewport, timeoutFor } from '../computer/webPolicy.ts';
import { normalizeBrowserProfileMode } from './browserProfile.ts';

export async function browserStart(workspace,_config,args,_context,lease) {
  const order = { ...normalizeViewport(args.width,args.height), timeoutMs:timeoutFor(args.timeoutMs),
    profile:normalizeBrowserProfileMode(args.profile), ignoreHTTPSErrors:args.ignoreHTTPSErrors === true };
  const {reused,details} = await lease.acquire(order,lease.signal);
  return {ok:true,workspace:workspace.alias,action:'start',profile:order.profile,browserEngine:'chromium',
    ...(reused ? {reused:true} : {viewport:{width:order.width,height:order.height}}), ...details};
}

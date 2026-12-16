// Unselected roles only. Installed Linux packages replace this entire registration.
import { withAbort } from '../abortablePromise.ts';
import { timeoutFor } from '../computer/webPolicy.ts';

export async function browserNavigate(workspace,_config,args,_context,source) {
  const result = await withAbort(source.perform(timeoutFor(args.timeoutMs),source.signal),source.signal,source.cancelled);
  return {ok:true,workspace:workspace.alias,action:'navigate',...await source.publish(result)};
}

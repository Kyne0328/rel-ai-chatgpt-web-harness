// Unselected roles only. Linux packages replace this whole registration
// with the single canonical Browser Resume adapter; no fallback is exported.
import { taskError } from '../toolActivity.js';

export async function browserResume(workspace, _config, _args, _context, lease) {
  const {released,handoff,expired} = lease.observe();
  if (released && !handoff)
    throw taskError('BROWSER_SESSION_REQUIRES_START', 'Start the saved browser before controlling it.');
  if (expired)
    throw taskError('BROWSER_HANDOFF_EXPIRED', 'This browser handoff expired. Request it again before resuming AI control.');
  await lease.switchControl();
  return {ok:true,workspace:workspace.alias,action:'resume',...lease.confirm(),status:'ready'};
}

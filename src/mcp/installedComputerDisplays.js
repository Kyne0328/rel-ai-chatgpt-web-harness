// Only the existing authenticated Computer queue can reach this host. No
// request chooses a display server, cookie, executable, argv, or result.
import { assertComputerControlEnabled } from '../computer/computerPolicy.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

// The selected installed registration loads this from the service's own
// startup, never from a request or an authenticated user's arguments.
const display = process.env.DISPLAY;
const xAuthority = process.env.XAUTHORITY;
const startupDisplay = Object.freeze({ DISPLAY:display, ...(xAuthority !== undefined && { XAUTHORITY:xAuthority }) });
function requireTurn(ok) {
  if (!ok) throw Object.assign(new Error('Computer display metadata is unavailable on the service display.'),
    {code:'NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE',retryable:false});
}

export function ownedDisplayStartupEnvironment() {
  requireTurn(typeof display === 'string' && display.trim().length > 0
    && process.env.DISPLAY === display && process.env.XAUTHORITY === xAuthority);
  return startupDisplay;
}

export async function computerDisplays(workspace,config,args,context,_adapter,recheckBatch = () => {}) {
  const registration = await import('../computer/displaysOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  requireTurn(registration.computerDisplays === computerDisplays && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === 'displays');
  assertComputerControlEnabled(config);
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireTurn(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'displays',workspace:alias,work_id:work,clearRevision,enabled:true});
  function verify() {
    context.signal?.throwIfAborted();
    assertComputerControlEnabled(config);
    recheckBatch();
    requireTurn(context.principal === principal && installedActionTransport(principal) === role
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision);
    ownedDisplayStartupEnvironment();
  }
  verify();
  const host = {
    verifyDisplay:verify,
    // This role no longer exchanges raw process output with JavaScript.
    async exchange() { requireTurn(false); },
    async drain() {},
    async finish(body) {
      verify();
      requireTurn(body.ok === true && body.workspace === alias && body.action === 'displays'
        && body.platform === 'linux' && body.engine === '@midscene/computer'
        && Array.isArray(body.displays) && body.displays.length === body.count
        && Object.keys(body).length === 7);
      return body;
    }
  };
  const {invokeInstalledComputerStatus} = await import('./installedRustActions.ts');
  return invokeInstalledComputerStatus(config,request,context,host);
}

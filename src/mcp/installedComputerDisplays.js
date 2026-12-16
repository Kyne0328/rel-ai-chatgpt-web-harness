// Only the existing authenticated Computer queue can reach this host. No
// request chooses a display server, cookie, executable, argv, or result.
import { assertComputerControlEnabled } from '../computer/computerPolicy.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

const MAX_XRANDR_BYTES = 1024 * 1024;
function requireTurn(ok) {
  if (!ok) throw Object.assign(new Error('Computer display metadata is unavailable on the service display.'),
    {code:'NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE',retryable:false});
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
  // Use the service's own session, exactly like the stock adapter. This also
  // preserves the desktop supervisor's owned HOME/.Xauthority fallback.
  const display = process.env.DISPLAY, authority = process.env.XAUTHORITY;
  const request = Object.freeze({action:'displays',workspace:alias,work_id:work,clearRevision,enabled:true});
  function verify() {
    context.signal?.throwIfAborted();
    assertComputerControlEnabled(config);
    recheckBatch();
    requireTurn(context.principal === principal && installedActionTransport(principal) === role
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision
      && process.env.DISPLAY === display && process.env.XAUTHORITY === authority);
  }
  verify();
  let pending, observed = false;
  const host = {
    async exchange(message,signal) {
      requireTurn(!pending && Object.keys(message).length === 1 && message.ordinal === 0
        && typeof display === 'string' && display.trim().length > 0);
      verify();
      signal.throwIfAborted();
      pending = (async () => {
        const {runReadOnlyProcess} = await import('../process.js');
        verify();
        signal.throwIfAborted();
        const remaining = context.deadlineAtMs ? context.deadlineAtMs - Date.now() : 30_000;
        requireTurn(remaining > 0);
        const result = await runReadOnlyProcess('/usr/bin/xrandr',['--current'],{
          cwd:process.cwd(),signal,timeout:Math.min(remaining,30_000),maxOutputBytes:MAX_XRANDR_BYTES,
          preserveOutputWhitespace:true,env:{LC_ALL:'C',DISPLAY:display,...(authority !== undefined && {XAUTHORITY:authority})}
        },config);
        // No stderr, paths, arguments, or environment variables cross the wire.
        const stdout = result.stdout;
        requireTurn(result.executed === true && result.exitCode === 0 && !result.cancelled && !result.timedOut
          && result.terminationConfirmed !== false && !result.outputFinalizationTimedOut
          && !result.stdoutTruncated && !result.stdoutSpillTruncated
          && typeof stdout === 'string' && Buffer.byteLength(stdout) <= MAX_XRANDR_BYTES);
        return stdout;
      })();
      const stdout = await pending;
      signal.throwIfAborted();
      verify();
      observed = true;
      return {ordinal:0,stdout};
    },
    // Complete subprocess cleanup without replacing the exchange's fixed refusal.
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      requireTurn(observed && body.ok === true && body.workspace === alias && body.action === 'displays'
        && body.platform === 'linux' && body.engine === '@midscene/computer'
        && Array.isArray(body.displays) && body.displays.length === body.count
        && Object.keys(body).length === 7);
      return body;
    }
  };
  const {invokeInstalledComputerStatus} = await import('./installedRustActions.ts');
  return invokeInstalledComputerStatus(config,request,context,host);
}

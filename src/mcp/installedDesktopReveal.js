// Only the packaged, authenticated Desktop action may send a Reveal. Freeze
// the one desktop startup bus, not its address from any request/renderer data.
import { assertComputerControlEnabled } from '../computer/computerPolicy.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

const startupBus = process.env.DBUS_SESSION_BUS_ADDRESS;
const parentControlled = process.env.REL_AI_MCP_PARENT_CONTROL === '1';

function requireReveal(ok) {
  if (!ok) throw Object.assign(new Error('The installed desktop Reveal is unavailable.'),
    { code:'NATIVE_DESKTOP_REVEAL_UNAVAILABLE', retryable:false });
}

export function ownedRevealStartupEnvironment() {
  requireReveal(parentControlled && process.env.REL_AI_MCP_PARENT_CONTROL === '1'
    && process.env.DBUS_SESSION_BUS_ADDRESS === startupBus && typeof startupBus === 'string'
    && /^unix:(?:path=\/|abstract=[^,])/u.test(startupBus) && startupBus.length <= 4096
    && !startupBus.includes(';')
    && ![...startupBus].some(ch => ch.charCodeAt(0) < 32 || ch.charCodeAt(0) === 127));
  return {DBUS_SESSION_BUS_ADDRESS:startupBus};
}

export async function revealDesktopPath(workspace, config, args, context, _bridge, select) {
  const registration = await import('../desktop/revealPathOwner.js');
  const {alias} = workspace, {principal,signal} = context;
  const work = String(context.taskId || '').trim() || null;
  requireReveal(registration.revealDesktopPath === revealDesktopPath && args.action === 'reveal_path'
    && installedActionTransport(principal) === 'authenticated-http' && !context.isolatedExecution
    && typeof alias === 'string' && context.authorizedWorkspaces?.includes(alias)
    && (!args.work_id || String(args.work_id).trim() === work));
  signal?.throwIfAborted();
  const selected = select();
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireReveal(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const input = Object.freeze({
    action:'reveal_path', workspace:alias, path:selected.relativePath, kind:selected.kind,
    device:selected.device, inode:selected.inode, work_id:work, clearRevision
  });
  function verifyReveal() {
    signal?.throwIfAborted();
    assertComputerControlEnabled(config);
    ownedRevealStartupEnvironment();
    requireReveal(alias === workspace.alias && context.principal === principal && !context.isolatedExecution
      && installedActionTransport(principal) === 'authenticated-http'
      && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision);
    const current = select();
    requireReveal(Object.keys(selected).every(key => selected[key] === current[key]));
  }
  verifyReveal();
  const {invokeInstalledDesktopReveal} = await import('./installedRustActions.ts');
  return invokeInstalledDesktopReveal(config,input,context,{
    verifyLaunch:verifyReveal,
    async exchange() { requireReveal(false); },
    async drain() {},
    async finish(body) {
      requireReveal(Object.keys(body).length === 6 && body.ok === true && body.workspace === alias
        && body.action === 'reveal_path' && body.platform === 'linux'
        && body.path === selected.relativePath && body.kind === selected.kind);
      return body;
    }
  });
}

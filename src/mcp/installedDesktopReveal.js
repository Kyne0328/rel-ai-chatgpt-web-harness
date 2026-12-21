// Only the packaged, authenticated Desktop action may send a Reveal. Freeze
// the one desktop startup bus, not its address from any request/renderer data.
import { assertComputerControlEnabled } from '../computer/computerPolicy.ts';
import { installedActionTransport } from './installedActionProtocol.ts';
import { ownedOpenUriStartupEnvironment } from './installedDesktopOpenUri.js';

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
  return runDesktopPath('reveal_path', registration.revealDesktopPath === revealDesktopPath,
    workspace, config, args, context, select);
}

export async function openDesktopPath(workspace, config, args, context, _bridge, select) {
  const registration = await import('../desktop/openPathOwner.js');
  return runDesktopPath('open_path', registration.openDesktopPath === openDesktopPath,
    workspace, config, args, context, select);
}

async function runDesktopPath(action, registered, workspace, config, args, context, select) {
  const requirePath = action === 'reveal_path' ? requireReveal : ok => {
    if (!ok) throw Object.assign(new Error('The installed desktop Open Path is unavailable.'),
      { code:'NATIVE_DESKTOP_OPEN_PATH_UNAVAILABLE', retryable:false });
  };
  const {alias} = workspace, {principal,signal} = context;
  const work = String(context.taskId || '').trim() || null;
  requirePath(registered && args.action === action
    && installedActionTransport(principal) === 'authenticated-http' && !context.isolatedExecution
    && typeof alias === 'string' && context.authorizedWorkspaces?.includes(alias)
    && (!args.work_id || String(args.work_id).trim() === work));
  signal?.throwIfAborted();
  const selected = select();
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requirePath(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const input = Object.freeze({
    action, workspace:alias, path:selected.relativePath, kind:selected.kind,
    device:selected.device, inode:selected.inode, work_id:work, clearRevision
  });
  function verifyReveal() {
    signal?.throwIfAborted();
    assertComputerControlEnabled(config);
    if (action === 'reveal_path') ownedRevealStartupEnvironment();
    else ownedOpenUriStartupEnvironment();
    requirePath(alias === workspace.alias && context.principal === principal && !context.isolatedExecution
      && installedActionTransport(principal) === 'authenticated-http'
      && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision);
    const current = select();
    requirePath(Object.keys(selected).every(key => selected[key] === current[key]));
  }
  verifyReveal();
  const {invokeInstalledDesktopPath} = await import('./installedRustActions.ts');
  return invokeInstalledDesktopPath(config,input,context,{
    verifyLaunch:verifyReveal,
    async exchange() { requirePath(false); },
    async drain() {},
    async finish(body) {
      requirePath(Object.keys(body).length === 6 && body.ok === true && body.workspace === alias
        && body.action === action && body.platform === 'linux'
        && body.path === selected.relativePath && body.kind === selected.kind);
      return body;
    }
  });
}

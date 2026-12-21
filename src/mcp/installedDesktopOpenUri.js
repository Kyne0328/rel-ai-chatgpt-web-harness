import { assertComputerControlEnabled } from '../computer/computerPolicy.ts';
import { normalizeApplication, normalizeDesktopUri } from '../contracts/desktopValidation.js';
import { installedActionTransport } from './installedActionProtocol.ts';

// Only the OS launch helpers get the original Tauri service display and
// desktop association inputs, never arbitrary request env, BROWSER, or PATH.
const DISPLAY_KEYS = [
  'DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS', 'XDG_RUNTIME_DIR',
  'XDG_CONFIG_HOME', 'XDG_CONFIG_DIRS', 'XDG_DATA_HOME', 'XDG_DATA_DIRS',
  'XDG_CURRENT_DESKTOP', 'DESKTOP_SESSION', 'LANG', 'LC_ALL', 'LC_CTYPE'
];
const originalEnv = Object.freeze(Object.fromEntries(DISPLAY_KEYS.flatMap(key =>
  process.env[key] === undefined ? [] : [[key, process.env[key]]])));
const parentControlled = process.env.REL_AI_MCP_PARENT_CONTROL === '1';

function requireTurn(ok) {
  if (!ok) throw Object.assign(new Error('The installed desktop URI launcher is unavailable.'),
    {code:'NATIVE_DESKTOP_OPEN_URI_UNAVAILABLE',retryable:false});
}

export function ownedOpenUriStartupEnvironment() {
  requireTurn(parentControlled && process.env.REL_AI_MCP_PARENT_CONTROL === '1'
    && (originalEnv.DISPLAY || originalEnv.WAYLAND_DISPLAY)
    && DISPLAY_KEYS.every(key => process.env[key] === originalEnv[key])
    && Object.values(originalEnv).every(value => typeof value === 'string' && value.length <= 4096
      && ![...value].some(ch => ch.charCodeAt(0) < 32 || ch.charCodeAt(0) === 127)));
  return originalEnv;
}

export async function openDesktopUri(workspace, config, args, context, _bridge) {
  const registration = await import('../desktop/openUriOwner.js');
  requireTurn(registration.openDesktopUri === openDesktopUri && args.action === 'open_uri');
  return launchAssociation(workspace, config, args, context, 'open_uri', 'uri', normalizeDesktopUri);
}

export async function launchDesktopApplication(workspace, config, args, context, _bridge) {
  const registration = await import('../desktop/launchApplicationOwner.js');
  requireTurn(registration.launchDesktopApplication === launchDesktopApplication && args.action === 'launch_application');
  return launchAssociation(workspace, config, args, context, 'launch_application', 'application', normalizeApplication);
}

async function launchAssociation(workspace, config, args, context, action, key, normalize) {
  const {alias} = workspace, {principal,signal} = context;
  const work = String(context.taskId || '').trim() || null;
  requireTurn(installedActionTransport(principal) === 'authenticated-http' && !context.isolatedExecution
    && typeof alias === 'string' && context.authorizedWorkspaces?.includes(alias)
    && (!args.work_id || String(args.work_id).trim() === work));
  signal?.throwIfAborted();
  const item = normalize(args[key]);
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireTurn(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const input = Object.freeze({action,workspace:alias,[key]:item,work_id:work,clearRevision});
  function verifyLaunch() {
    signal?.throwIfAborted();
    assertComputerControlEnabled(config);
    ownedOpenUriStartupEnvironment();
    requireTurn(context.principal === principal && installedActionTransport(principal) === 'authenticated-http'
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && (String(context.taskId || '').trim() || null) === work && epoch() === clearRevision
      && !context.isolatedExecution && (!args.work_id || String(args.work_id).trim() === work)
      && args.action === action && normalize(args[key]) === item);
  }
  verifyLaunch();
  const {invokeInstalledDesktopAssociation} = await import('./installedRustActions.ts');
  return invokeInstalledDesktopAssociation(config,input,context,{
    verifyLaunch,
    async exchange() { requireTurn(false); },
    async drain() {},
    async finish(body) {
      requireTurn(Object.keys(body).length === 5 && body.ok === true && body.workspace === alias
        && body.action === action && body.platform === 'linux' && body[key] === item);
      return body;
    }
  });
}

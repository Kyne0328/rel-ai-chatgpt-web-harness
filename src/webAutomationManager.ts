import { registerTerminalTaskCleanup, type AutomationWorkspace } from './computer/automationAttribution.ts';
import {
  isAllowedResourceUrl,
  normalizeUiRoute,
  resolveUiRoute,
  sanitizeUiUrl,
  timeoutFor
} from './computer/webPolicy.ts';
import {
  navigateUiSession,
  pageResult,
  reloadUiSession,
  screenshotUiSession,
  snapshotUiSession,
  startUiSession,
  stopAllUiSessions,
  stopUiSession,
  stopUiSessionsForTask,
  viewportUiSession,
  withUiSession,
  type UiArgs,
  type UiContext
} from './computer/webSessionRegistry.ts';

registerTerminalTaskCleanup(stopUiSessionsForTask);

async function runUiAction(
  workspace: AutomationWorkspace,
  _config: unknown,
  args: UiArgs = {},
  context: UiContext = {}
): Promise<Record<string, unknown>> {
  const action = String(args.action || '').trim();
  switch (action) {
    case 'start':
      return startUiSession(workspace, args, context, _config);
    case 'navigate':
      return navigateUiSession(workspace, _config, args, context);
    case 'snapshot':
      return snapshotUiSession(workspace, _config, args, context);
    case 'interact':
      return Promise.resolve(withUiSession(workspace, args, context, async record => pageResult(
        record,
        'interact',
        await record.browser.interact(args, timeoutFor(args.timeoutMs))
      )));
    case 'screenshot':
      return screenshotUiSession(workspace, _config, args, context);
    case 'console':
      return Promise.resolve(withUiSession(workspace, args, context, record => pageResult(
        record,
        'console',
        record.browser.readEntries('console', args.maxEntries, args.clear === true)
      )));
    case 'network':
      return Promise.resolve(withUiSession(workspace, args, context, record => pageResult(
        record,
        'network',
        record.browser.readEntries('network', args.maxEntries, args.clear === true)
      )));
    case 'viewport':
      return viewportUiSession(workspace, _config, args, context);
    case 'reload':
      return reloadUiSession(workspace, _config, args, context);
    case 'stop':
      return stopUiSession(workspace, args, context, _config);
    default:
      throw new Error(`Unsupported relai_ui action '${action || '(missing)'}.`);
  }
}

export {
  isAllowedResourceUrl,
  normalizeUiRoute,
  resolveUiRoute,
  runUiAction,
  sanitizeUiUrl,
  stopAllUiSessions
};

import * as fs from 'node:fs';

import { assertComputerControlEnabled } from './computer/computerPolicy.ts';
import { assertDesktopClipboardSize } from './contracts/desktopValidation.js';
import { launchDesktopApplication } from './desktop/launchApplicationOwner.js';
import { openDesktopPath } from './desktop/openPathOwner.js';
import { revealDesktopPath } from './desktop/revealPathOwner.js';
import { openDesktopUri } from './desktop/openUriOwner.js';
import { resolveWorkspaceSourcePath } from './workspaceSources.js';

type DesktopWorkspace = {
  alias?: string;
  path?: string;
  sourcePaths?: string[];
};

type DesktopActionArgs = Record<string, unknown> & {
  action?: unknown;
  path?: unknown;
  uri?: unknown;
  application?: unknown;
  text?: unknown;
};

type DesktopActionContext = {
  signal?: AbortSignal;
};

type NativeDesktopResult = Record<string, unknown> | void;
type NativeDesktopBridge = (
  payload: Record<string, unknown>, options?: { signal?: AbortSignal },
  owner?: { workspace: string; check: () => void; signal?: AbortSignal }
) => NativeDesktopResult | Promise<NativeDesktopResult>;

let nativeDesktopBridge: NativeDesktopBridge | null = null;

function configureDesktopNativeBridge(bridge: NativeDesktopBridge | null): void {
  if (bridge !== null && typeof bridge !== 'function') throw new TypeError('Desktop native bridge must be a function or null.');
  nativeDesktopBridge = bridge;
}

async function runDesktopAction(
  workspace: DesktopWorkspace,
  config: Record<string, unknown>,
  args: DesktopActionArgs = {},
  context: DesktopActionContext = {}
): Promise<Record<string, unknown>> {
  context.signal?.throwIfAborted?.();
  assertComputerControlEnabled(config);
  const bridge = nativeDesktopBridge;
  const action = String(args.action || '').trim();
  if (action === 'launch_application') return launchDesktopApplication(workspace, config, args, context, bridge);
  if (action === 'open_uri') return openDesktopUri(workspace, config, args, context, bridge);
  if (action === 'open_path') return openDesktopPath(workspace, config, args, context, bridge, () => resolveDesktopPath(workspace, args.path));
  if (action === 'reveal_path') {
    return revealDesktopPath(workspace, config, args, context, bridge, () => resolveDesktopPath(workspace, args.path));
  }
  if (!bridge) throw new Error('Structured desktop operations require the Rel.AI desktop launcher.');
  const base = { ok: true, workspace: String(workspace.alias || ''), action };
  let request: Record<string, unknown>;
  let publicResult: Record<string, unknown> = {};

  switch (action) {
    case 'clipboard_read':
      request = { action };
      break;
    case 'clipboard_write': {
      const text = normalizeClipboardText(args.text);
      request = { action, text };
      publicResult = { textLength: text.length };
      break;
    }
    default:
      throw new Error(`Unsupported structured desktop action: ${action || '(missing)'}.`);
  }

  let native: Record<string, unknown>;
  try {
    // Keep the live owner check in the process with the queued request.
    // The installed effect bridge may ask it to re-admit, not serialize it.
    const owner = {
      workspace: String(workspace.alias || ''),
      ...(context.signal ? { signal: context.signal } : {}),
      check: () => {
        context.signal?.throwIfAborted();
        assertComputerControlEnabled(config);
      }
    };
    native = objectValue(await bridge(request,
      action === 'clipboard_read' && context.signal ? { signal: context.signal } : undefined,
      owner));
  } finally {
    if (action === 'clipboard_read') context.signal?.throwIfAborted?.();
  }
  const platform = String(native.platform || '').trim();

  if (action === 'clipboard_read') {
    const text = String(native.text ?? '');
    assertDesktopClipboardSize(text);
    return { ...base, ...(platform ? { platform } : {}), text, textLength: text.length };
  }

  return { ...base, ...(platform ? { platform } : {}), ...publicResult };
}

function resolveDesktopPath(workspace: DesktopWorkspace, value: unknown): {
  absolutePath: string;
  relativePath: string;
  kind: 'file' | 'directory';
  device: string;
  inode: string;
} {
  const raw = String(value || '').trim();
  if (!raw) throw new Error('Desktop path is required.');
  const safe = resolveWorkspaceSourcePath(workspace, raw, { operation: 'read', label: 'Desktop path' });
  if (!fs.existsSync(safe.absolutePath)) throw new Error(`Desktop path does not exist: ${safe.relativePath}`);
  const stat = fs.statSync(safe.absolutePath, { bigint: true });
  if (!stat.isFile() && !stat.isDirectory()) throw new Error(`Desktop path must be a file or directory: ${safe.relativePath}`);
  return {
    absolutePath: safe.absolutePath,
    relativePath: safe.relativePath,
    device: String(stat.dev),
    inode: String(stat.ino),
    kind: stat.isDirectory() ? 'directory' : 'file'
  };
}

function normalizeClipboardText(value: unknown): string {
  if (typeof value !== 'string') throw new Error('Clipboard text must be a string.');
  const text = value.replaceAll('\u0000', '');
  assertDesktopClipboardSize(text);
  return text;
}

function objectValue(value: NativeDesktopResult): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value) ? value : {};
}

export {
  configureDesktopNativeBridge,
  runDesktopAction
};

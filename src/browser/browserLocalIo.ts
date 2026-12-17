import * as fs from 'node:fs';
import { throwIfAborted, withAbort } from '../abortablePromise.ts';
import { taskError } from '../toolActivity.js';
import { resolveWorkspaceSourcePath } from '../workspaceSources.js';
import type { BrowserPageDriver } from './playwrightBrowserDriver.ts';
import type { StructuredInteractionArgs } from './playwrightPrimitives.ts';

type BrowserLocalIoWorkspace = Readonly<{
  alias: string;
  path: string;
  sourcePaths?: readonly string[];
}>;

type BrowserLocalIoArgs = Readonly<Record<string, unknown> & StructuredInteractionArgs & {
  path?: unknown;
}>;

type BrowserLocalIoOptions = Readonly<{ signal?: AbortSignal }>;

async function uploadAuthorizedBrowserFile(
  workspace: BrowserLocalIoWorkspace,
  page: BrowserPageDriver,
  args: BrowserLocalIoArgs,
  timeoutMs: number,
  options: BrowserLocalIoOptions = {}
): Promise<Record<string, unknown>> {
  throwIfAborted(options.signal, cancelledError);
  const safe = resolveWorkspaceSourcePath(workspace, args.path, {
    operation: 'read',
    label: 'Browser upload file'
  });
  const before = await fs.promises.stat(safe.absolutePath);
  if (!before.isFile()) throw new Error(`Browser upload target is not a file: ${safe.relativePath}`);
  const result = await withAbort(page.upload(args, safe.absolutePath, timeoutMs, options.signal), options.signal, cancelledError);
  return {
    ...result,
    path: safe.relativePath,
    bytes: before.size
  };
}

function cancelledError(signal: AbortSignal): Error {
  return taskError('BROWSER_OPERATION_CANCELLED', errorMessage(signal.reason || 'Browser operation cancelled.'));
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error || 'unknown error');
}

export { uploadAuthorizedBrowserFile };
export type { BrowserLocalIoWorkspace };

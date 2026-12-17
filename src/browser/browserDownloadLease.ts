// The host retains the live driver and the authorized file handles. Nothing
// here can choose an action, retry a transfer, or publish without a separate
// caller instruction for this one staged file.
import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { throwIfAborted, withAbortResource } from '../abortablePromise.ts';
import { taskError } from '../toolActivity.js';
import { timeoutFor } from '../computer/webPolicy.ts';
import { assertPathOperationAllowed, resolveSafePath } from '../safety.js';
import type { BrowserDownloadHandle, BrowserPageDriver } from './playwrightBrowserDriver.ts';
import type { StructuredInteractionArgs } from './playwrightPrimitives.ts';

function cancelled(signal: AbortSignal): Error {
  const why = signal.reason || 'Browser operation cancelled.';
  return taskError('BROWSER_OPERATION_CANCELLED', why instanceof Error ? why.message : String(why));
}

async function cleanup(handle: BrowserDownloadHandle, cancel: boolean): Promise<void> {
  if (cancel) await handle.cancel().catch(() => {});
  await handle.delete().catch(() => {});
}

function filename(value: unknown): string {
  const leaf = path.basename(String(value || '').replaceAll('\\', '/')).trim();
  return !leaf || leaf === '.' || leaf === '..' ? 'download' : leaf.slice(0, 255);
}

function requireSame(actual: fs.BigIntStats | undefined, expected: fs.BigIntStats): void {
  if (!actual || actual.dev !== expected.dev || actual.ino !== expected.ino) {
    throw new Error('Browser download destination changed.');
  }
}

export function browserDownloadLease(
  root: string, page: BrowserPageDriver, args: StructuredInteractionArgs & {path?: unknown; timeoutMs?: unknown},
  caller: AbortSignal | undefined, verify: () => void, activate: () => void
) {
  const approved = () => resolveSafePath(root, args.path, { operation:'write', label:'Browser download destination' });
  const safe = approved(), rootPin = fs.statSync(root, {bigint:true});
  const rootPath = fs.realpathSync.native(root);
  const physical = path.relative(rootPath,safe.realPath);
  if (path.isAbsolute(physical) || physical.split(path.sep).includes('..')) {
    throw new Error('Browser download destination changed.');
  }
  if (safe.realPath !== safe.absolutePath) {
    assertPathOperationAllowed(physical,'write',{absolutePath:safe.realPath,label:'Browser download destination'});
  }
  let parentPin: fs.BigIntStats | undefined, parentFd: number | undefined;
  let tempPin: fs.BigIntStats | undefined, staged: fs.BigIntStats | undefined;
  let tmp = '', destination = '', attempted = false, linked = false;
  const verifyPath = () => {
    verify();
    requireSame(fs.statSync(root,{bigint:true}),rootPin);
    const current = approved();
    if (current.absolutePath !== safe.absolutePath || current.relativePath !== safe.relativePath
      || current.realPath !== safe.realPath) throw new Error('Browser download path changed.');
    if (parentPin) requireSame(fs.statSync(path.dirname(current.absolutePath),{bigint:true}),parentPin);
  };
  const requireMissing = () => {
    verifyPath();
    if (fs.lstatSync(safe.absolutePath,{throwIfNoEntry:false})) {
      throw new Error(`Browser download destination already exists: ${safe.relativePath}`);
    }
  };
  const stage = async (timeoutMs = timeoutFor(args.timeoutMs), channel?: AbortSignal) => {
    if (attempted) throw new Error('Browser download already attempted.');
    attempted = true;
    const signal = channel && caller ? AbortSignal.any([channel, caller]) : channel || caller;
    throwIfAborted(signal,cancelled);
    activate();
    requireMissing();
    const parent = path.dirname(safe.absolutePath);
    let held = parent;
    if (process.platform === 'linux') {
      // Resolve existing in-root aliases once, then descend from the held
      // primary using one component per no-follow open. Even mkdir never
      // follows a swapped parent, and cleanup uses the same pinned directory.
      const flags = fs.constants.O_DIRECTORY | fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW;
      parentFd = fs.openSync(rootPath,flags);
      requireSame(fs.fstatSync(parentFd,{bigint:true}),rootPin);
      for (const name of physical.split('/').slice(0,-1)) {
        const child = path.join('/proc/self/fd',String(parentFd),name);
        if (!fs.lstatSync(child,{throwIfNoEntry:false})) {
          requireMissing();
          try { fs.mkdirSync(child,{mode:0o700}); }
          catch (error) { if ((error as NodeJS.ErrnoException).code !== 'EEXIST') throw error; }
        }
        const next = fs.openSync(child,flags);
        fs.closeSync(parentFd);
        parentFd = next;
      }
      parentPin = fs.fstatSync(parentFd,{bigint:true});
      held = '/proc/self/fd/' + parentFd;
    } else {
      fs.mkdirSync(parent,{recursive:true,mode:0o700});
      parentPin = fs.statSync(parent,{bigint:true});
    }
    requireMissing();
    destination = path.join(held,path.basename(safe.absolutePath));
    tmp = path.join(held,`.${path.basename(destination)}.${process.pid}.${crypto.randomBytes(8).toString('hex')}.relai-download`);
    // The selected owner keeps this lease through the actual driver acquisition.
    // Aborting the protocol alone does not stop a pending Playwright click.
    const launch = page.beginDownload(args,timeoutMs,signal);
    const download = await (channel ? launch : withAbortResource(launch,signal,handle => cleanup(handle,true),cancelled));
    let cancelling: Promise<void> | undefined;
    const cancelOwned = () => { cancelling ??= Promise.resolve().then(() => download.cancel()).catch(() => {}); };
    if (channel) signal?.addEventListener('abort',cancelOwned,{once:true});
    try {
      throwIfAborted(signal,cancelled);
      requireMissing();
      const stream = download.createReadStream();
      const readable = await (channel ? stream : withAbortResource(stream,signal,value => value.destroy(),cancelled));
      if (signal?.aborted) {
        readable.destroy();
        throw cancelled(signal);
      }
      let bytes = 0;
      const hash = crypto.createHash('sha256');
      const hashing = new Transform({
        transform(chunk, _encoding, callback) {
          const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
          bytes += buffer.length;
          if (!Number.isSafeInteger(bytes)) return callback(new Error('Browser download is too large.'));
          hash.update(buffer);
          callback(null,buffer);
        }
      });
      const output = fs.createWriteStream(tmp,{flags:'wx',mode:0o600});
      output.once('open',fd => {
        try { tempPin = fs.fstatSync(fd,{bigint:true}); }
        catch { output.destroy(new Error('Browser download staging file unavailable.')); }
      });
      try {
        await pipeline(readable,hashing,output,signal ? {signal} : {});
      } catch (error) {
        throwIfAborted(signal,cancelled);
        throw error;
      }
      throwIfAborted(signal,cancelled);
      requireMissing();
      if (!tempPin) throw new Error('Browser download staging file unavailable.');
      const named = fs.lstatSync(tmp,{bigint:true});
      requireSame(named,tempPin);
      if (!named.isFile() || named.nlink !== 1n || named.size !== BigInt(bytes)) {
        throw new Error('Browser download staging file changed.');
      }
      staged = named;
      return Object.freeze({bytes,sha256:hash.digest('hex'),suggestedFilename:filename(download.suggestedFilename)});
    } finally {
      if (channel) {
        signal?.removeEventListener('abort',cancelOwned);
        if (!staged || signal?.aborted) cancelOwned();
        await cancelling;
        await download.delete().catch(() => {});
      } else await cleanup(download,signal?.aborted === true);
    }
  };
  const observe = () => {
    if (!linked || !staged) throw new Error('Browser download has not been published.');
    verifyPath();
    const file = fs.lstatSync(safe.absolutePath,{bigint:true});
    requireSame(file,staged);
    if (!file.isFile() || file.size !== staged.size || file.mtimeNs !== staged.mtimeNs || file.nlink !== 1n) {
      throw new Error('Browser download publication changed.');
    }
    return {bytes:Number(file.size),linked:true};
  };
  const removeStage = () => {
    if (!tempPin) return;
    const named = fs.lstatSync(tmp,{bigint:true,throwIfNoEntry:false});
    requireSame(named,tempPin);
    fs.unlinkSync(tmp);
    tempPin = undefined;
  };
  const publish = () => {
    if (!staged || linked) throw new Error('Browser download was not staged.');
    requireMissing();
    const file = fs.lstatSync(tmp,{bigint:true});
    requireSame(file,staged);
    if (file.size !== staged.size || file.ctimeNs !== staged.ctimeNs || file.nlink !== 1n) {
      throw new Error('Browser download staging file changed.');
    }
    // No rename or copy fallback: even a last-instant conflicting entry wins.
    fs.linkSync(tmp,destination);
    linked = true;
    removeStage();
    return observe();
  };
  const dispose = () => {
    try { removeStage(); }
    finally { if (parentFd !== undefined) fs.closeSync(parentFd); }
  };
  return Object.freeze({path:safe.relativePath,rootDev:String(rootPin.dev),rootIno:String(rootPin.ino),
    verify:verifyPath,stage,publish,observe,dispose,published:() => linked});
}

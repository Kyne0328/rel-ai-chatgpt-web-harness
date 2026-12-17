import * as fs from 'node:fs';
import * as path from 'node:path';
import { getStateDir } from '../stateLayout.js';
import { assertPathOperationAllowed, classifySensitivePath, isPathInside, looksBinary, validateRelativePath } from '../safety.js';
import { parseWorkspaceSourcePath, qualifyWorkspaceSourcePath } from '../workspaceSources.js';

const DENIED = 'NATIVE_BROWSER_UPLOAD_UNAVAILABLE';
const LABEL = 'Browser upload file';
const CONTENT_POLICY_BYTES = 1024 * 1024;
const COPY_CHUNK_BYTES = 64 * 1024;

function requireUpload(ok) {
  if (!ok) throw Object.assign(new Error('The Browser Upload source or staging authority changed.'), {code:DENIED,retryable:false});
}

export function browserUploadSelector(workspace, value) {
  const parsed = parseWorkspaceSourcePath(workspace,value);
  const logical = validateRelativePath(parsed.relativePath,LABEL,{skipSensitivePolicy:true});
  return Object.freeze({ root:parsed.source.root,logical,label:qualifyWorkspaceSourcePath(parsed.source,logical) });
}

function locate(selected) {
  const root = fs.realpathSync.native(selected.root), absolute = path.resolve(root,selected.logical);
  const physical = fs.realpathSync.native(absolute);
  requireUpload(isPathInside(physical,root));
  return {physical,relative:path.relative(root,physical)};
}

const named = (file, pin) => {
  const stat = fs.lstatSync(file,{bigint:true,throwIfNoEntry:false});
  return Boolean(stat && stat.dev === pin.dev && stat.ino === pin.ino);
};

const matches = (info, stamp) => info.isFile() && info.nlink === 1n && info.size === BigInt(stamp.bytes)
  && String(info.dev) === stamp.dev && String(info.ino) === stamp.ino
  && String(info.mtimeNs) === stamp.mtimeNs && String(info.ctimeNs) === stamp.ctimeNs;

async function readExactly(handle, target, length, start) {
  let offset = 0;
  while (offset < length) {
    const {bytesRead} = await handle.read(target,offset,length-offset,start+offset);
    requireUpload(bytesRead > 0);
    offset += bytesRead;
  }
}

async function authorizeContent(handle, labels, bytes) {
  const relevant = [];
  for (const label of labels) {
    const {sensitive,classification} = classifySensitivePath(label);
    if (!sensitive) continue;
    // No byte read for inherently private labels. The exceptions mirror
    // stock read policy and still require its verdict on the exact bytes.
    if (!['authentication_config','key_or_certificate_bundle','secret_named_location','secret_named_file'].includes(classification)
        || path.basename(label).toLowerCase() === '.netrc') assertPathOperationAllowed(label,'read',{label:LABEL});
    relevant.push(label);
  }
  let proposedContent;
  if (relevant.length && bytes <= CONTENT_POLICY_BYTES) {
    // Only the stock policy's bounded exceptional content is ever buffered.
    const data = Buffer.alloc(bytes);
    await readExactly(handle,data,bytes,0);
    if (!looksBinary(data)) proposedContent = data.toString('utf8');
  }
  for (const label of labels) assertPathOperationAllowed(label,'read',{label:LABEL,proposedContent});
}

// Copy one verified file to a private owner name. The Chromium regression
// this prevents is a delayed reopen of the original mutable workspace path.
export async function stageBrowserUpload(config, selected, stamp, signal, verifyOwner) {
  requireUpload(process.platform === 'linux' && typeof process.getuid === 'function'
    && Number.isSafeInteger(stamp.bytes) && stamp.bytes >= 0);
  signal.throwIfAborted();
  verifyOwner();
  const observed = locate(selected);
  const input = await fs.promises.open(observed.physical,
    fs.constants.O_RDONLY | fs.constants.O_NONBLOCK | fs.constants.O_NOFOLLOW);
  let directory, dirPin, file, filePin, output;
  const verifySource = () => {
    signal.throwIfAborted();
    verifyOwner();
    const current = locate(selected);
    requireUpload(current.physical === observed.physical && current.relative === observed.relative
      && matches(fs.lstatSync(current.physical,{bigint:true}),stamp));
  };
  const dispose = () => {
    if (!directory || !dirPin || !named(directory,dirPin)) return;
    if (file && filePin && named(file,filePin)) fs.unlinkSync(file);
    fs.rmdirSync(directory);
    directory = undefined;
  };
  try {
    const before = await input.stat({bigint:true});
    requireUpload(matches(before,stamp));
    verifySource();
    await authorizeContent(input,[...new Set([selected.logical,observed.relative])],stamp.bytes);
    verifySource();

    const root = fs.realpathSync.native(getStateDir(config));
    const profile = fs.lstatSync(root,{bigint:true});
    requireUpload(profile.isDirectory() && profile.uid === BigInt(process.getuid()) && !(profile.mode & 0o022n));
    directory = fs.mkdtempSync(path.join(root,'browser-upload-'));
    dirPin = fs.lstatSync(directory,{bigint:true});
    requireUpload(dirPin.isDirectory() && dirPin.uid === profile.uid && !(dirPin.mode & 0o077n)
      && named(root,profile) && fs.realpathSync.native(directory) === directory);
    file = path.join(directory,path.basename(selected.logical));
    output = await fs.promises.open(file,'wx',0o600);
    filePin = await output.stat({bigint:true});
    const chunk = Buffer.allocUnsafe(Math.min(COPY_CHUNK_BYTES,stamp.bytes));
    let offset = 0;
    while (offset < stamp.bytes) {
      signal.throwIfAborted();
      const count = Math.min(chunk.length,stamp.bytes-offset);
      await readExactly(input,chunk,count,offset);
      let consumed = 0;
      while (consumed < count) {
        const {bytesWritten} = await output.write(chunk,consumed,count-consumed,offset+consumed);
        requireUpload(bytesWritten > 0);
        consumed += bytesWritten;
      }
      offset += count;
    }
    // Blink exposes lastModified in integer milliseconds and uses the
    // local basename (including an input alias) to derive the File name.
    const mtime = Number(before.mtimeNs / 1_000_000n);
    // Assign the middle of the same displayed millisecond: a floating
    // seconds → POSIX microseconds conversion can otherwise round down.
    const stableSecond = (ms) => (ms + (ms < 0 ? -0.5 : 0.5)) / 1000;
    await output.utimes(stableSecond(Number(before.atimeNs / 1_000_000n)),stableSecond(mtime));
    await output.chmod(0o400);
    const snapshot = await output.stat({bigint:true});
    requireUpload(snapshot.size === before.size && snapshot.mtimeNs / 1_000_000n === BigInt(mtime)
      && matches(await input.stat({bigint:true}),stamp));
    verifySource();
    await output.close();
    output = undefined;
    const verify = () => {
      requireUpload(named(root,profile) && named(directory,dirPin));
      const current = fs.lstatSync(file,{bigint:true});
      requireUpload(current.isFile() && current.nlink === 1n && current.mode === snapshot.mode
        && current.dev === snapshot.dev && current.ino === snapshot.ino && current.uid === snapshot.uid
        && current.size === snapshot.size && current.mtimeNs === snapshot.mtimeNs && current.ctimeNs === snapshot.ctimeNs);
    };
    verify();
    await input.close();
    return Object.freeze({file,verify,verifySource,dispose});
  } catch (error) {
    await input.close().catch(() => {});
    await output?.close().catch(() => {});
    try { dispose(); } catch { /* never remove an unverified path */ }
    throw error;
  }
}

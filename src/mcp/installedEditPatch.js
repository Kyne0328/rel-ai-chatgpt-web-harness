
import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';

const MAX_INPUT = 50 * 1024 * 1024;
// Metadata paths come from the bounded patch plus Git's 8 MiB inspection;
// allow complete UTF-8 replacement expansion of the inspection bytes.
const MAX_TARGET_BYTES = MAX_INPUT + 3 * 8 * 1024 * 1024;

export function encodeEditPatchTargets(targets) {
  const bytes = targets.paths.join('\0') + '\0';
  const targetBytes = Buffer.byteLength(bytes);
  if (targetBytes < 2 || targetBytes > MAX_TARGET_BYTES) throw stale();
  return Object.freeze({bytes,descriptor:Object.freeze({
    targetBytes,targetSha256:createHash('sha256').update(bytes).digest('hex'),stamp:targets.stamp
  })});
}

function stale() {
  return Object.assign(new Error('The inspected Edit target changed before apply.'), {
    code:'EDIT_PATCH_STALE', executed:false, retryable:false
  });
}

export function gitFileStamp(info) {
  return [BigInt.asUintN(64,info.dev),BigInt.asUintN(64,info.ino),info.mode,info.size,
    info.mtimeNs,info.ctimeNs].join('/');
}

function pathInside(root, physical) {
  const relative = path.relative(root,physical);
  if (path.isAbsolute(relative) || relative === '..' || relative.startsWith('../')) throw stale();
  return relative;
}

// The current parser/authorization still owns the raw Git inspection. This
// receipt pins only those already accepted labels, never grants another path.
export function editPatchTargets(root, labels) {
  if (!Array.isArray(labels) || !labels.length || new Set(labels).size !== labels.length) throw stale();
  const paths = Object.freeze([...labels]), hash = createHash('sha256');
  for (const label of paths) {
    if (typeof label !== 'string' || label.includes('\0')) throw stale();
    const parts = label.split('/');
    if (parts.some(part => !part || part === '.' || part === '..' || part === '.git')) throw stale();
    hash.update(label).update('\0');
    let current = root;
    for (const part of parts) {
      current = path.join(current,part);
      let lexical;
      try { lexical = fs.lstatSync(current,{bigint:true}); }
      catch (error) {
        if (error?.code !== 'ENOENT') throw stale();
        hash.update('absent\0');
        break;
      }
      try {
        const resolved = pathInside(root,fs.realpathSync.native(current));
        const physical = fs.statSync(current,{bigint:true});
        hash.update(gitFileStamp(lexical)).update('\0').update(resolved).update('\0')
          .update(gitFileStamp(physical)).update('\0');
      } catch { throw stale(); }
    }
  }
  return Object.freeze({paths,stamp:hash.digest('hex')});
}

export function requireSettledEditPatchCheck(result) {
  if (result?.executed !== true || result.terminationConfirmed !== true
    || !Number.isInteger(result.exitCode) || result.exitCode < 0 || result.exitCode > 255
    || result.commandSucceeded !== (result.exitCode === 0)
    || result.receiptMissing || result.timedOut || result.cancelled || result.signal
    || result.forcedTermination || result.outputFinalizationTimedOut
    || result.mutationOwnershipPersistenceError) {
    throw Object.assign(new Error('The installed Edit check did not complete with a confirmed result.'), {
      code:'EDIT_PATCH_CHECK_UNCONFIRMED', executed:false, retryable:false
    });
  }
  if (result.exitCode === 0 && result.stdoutTruncated)
    throw new Error('git apply path inspection exceeded the internal output limit.');
  return result;
}

// A single capability in the existing authorized Edit turn. The check may
// produce invalid Git output, but it cannot authorize apply; the host must
// parse it and verify policy before it can seal the target identities.
export function installedEditPatchPhases(root, verify, execute) {
  let phase = 'check', patchBytes, receipt, capturedTargets;
  return Object.freeze({
    async check(input, timeout, maxOutputBytes) {
      if (phase !== 'check' || typeof input !== 'string') throw stale();
      const inputBytes = Buffer.byteLength(input);
      if (inputBytes < 1 || inputBytes > MAX_INPUT) throw stale();
      phase = 'checking';
      verify();
      patchBytes = input;
      receipt = Object.freeze({inputBytes,inputSha256:createHash('sha256').update(input).digest('hex')});
      const result = await execute('edit-patch-check',input,receipt,null,timeout,maxOutputBytes);
      verify();
      phase = 'done';
      requireSettledEditPatchCheck(result);
      if (result.exitCode === 0) phase = 'inspect';
      return result;
    },
    prepare(labels) {
      if (phase !== 'inspect') throw stale();
      verify();
      capturedTargets = editPatchTargets(root,labels);
      phase = 'apply';
      return capturedTargets;
    },
    async apply(targets, timeout) {
      if (phase !== 'apply' || capturedTargets !== targets) throw stale();
      phase = 'done';
      verify();
      if (editPatchTargets(root,targets.paths).stamp !== targets.stamp) throw stale();
      const result = await execute('edit-patch-apply',patchBytes,receipt,targets,timeout);
      // The outer Edit continues to own effect bookkeeping. Do not discard
      // the result by throwing another abort after the Git command ran.
      return result;
    }
  });
}

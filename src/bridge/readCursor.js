// Positional I/O for a spill already resolved by task + workspace + principal.
// No tool arguments/paths enter this adapter. The Rust action instructs the
// read and finishes the receipt; this host never decodes retained output.
import {constants, promises as fs} from 'node:fs';
import {planRetainedCursor} from './readSelection.js';

const statOptions={bigint:true};
const same=(a,b)=>a.isFile() && b.isFile() && a.ino!==0n && a.nlink===1n && b.nlink===1n
  && ['dev','ino','mode','uid','gid','size','mtimeNs','ctimeNs'].every(k=>a[k]===b[k]);
const changed=()=>new Error('Output spill changed during this read; retry the read cursor.');

export async function readAuthorizedRetainedCursor(spill,workspace,offset,budget,withPinned) {
  const plan=planRetainedCursor(spill.bytes,offset,budget);
  const before=spill.identity;
  const consume=async(handle)=>{
    const buffer=Buffer.alloc(plan.length);
    try {
      const actual=plan.length ? (await handle.read(buffer,0,plan.length,plan.at)).bytesRead : 0;
      return plan.finish(buffer.subarray(0,actual),workspace,spill.outputRef);
    } finally { buffer.fill(0); }
  };
  // Same action in all environments. A null here means the Linux-specific
  // mount/namespace pin was not applicable; an admission failure never retries.
  const pinned=await withPinned(consume);
  if(pinned!==null) return pinned;
  let handle;
  try {
    if(!same(before, await fs.lstat(spill.file,statOptions))) throw changed();
    // NOFOLLOW/NONBLOCK where provided; Windows also must match the authorized
    // file's physical identity on the opened handle before even one byte is read.
    handle=await fs.open(spill.file,constants.O_RDONLY|(constants.O_NOFOLLOW??0)|(constants.O_NONBLOCK??0));
    if(!same(before, await handle.stat(statOptions))) throw changed();
    const result=await consume(handle);
    if(!same(before, await handle.stat(statOptions)) || !same(before, await fs.lstat(spill.file,statOptions))) throw changed();
    return result;
  } catch (error) {
    // Never surface the private store path on an OS namespace/read failure.
    if (typeof error?.code==='string') throw changed();
    throw error;
  } finally { if(handle) await handle.close(); }
}

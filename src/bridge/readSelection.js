// Transport only: this import-free module owns every selected byte interval,
// LF count, inclusive window bound and clipping decision. No JS selector or
// silent fallback. Host code retains file/cached-string I/O and Node decoding.
import { loadPackagedProjection } from './packagedProjection.js';
const ABI = new Map([['abi_version',0],['input_ptr',0],['receipt_ptr',0],['scan',5],['displayed_end',3],['trim_tail',1],['output_ptr',0],['cursor_plan',3],['cursor_finish',4]]);
const CHUNK = 65536;
let runtime;
const unavailable = () => new Error('Read content selection unavailable.');
function check(ok) { if (!ok) throw unavailable(); }
function load() {
  try {
    return runtime ??= loadPackagedProjection('read-selection', ABI,
      {input:[CHUNK,2],receipt:[12,4],output:[524288,1]}, 256*1024, 4*1024*1024, unavailable);
  } catch { throw unavailable(); }
}

// Only the codec can introduce U+FFFD on clipping. Ask Rust how many decoded
// UTF-16 units to retain, including pre-existing replacements at the boundary.
function trimTail(rt, text) {
  let end = text.length;
  while (end && text.charCodeAt(end - 1) === 0xfffd) {
    const n = Math.min(end, CHUNK / 2), buf = new Uint16Array(rt.api.memory.buffer, rt.input, n);
    for (let i=0; i<n; i++) buf[i] = text.charCodeAt(end - n + i);
    let count;
    try { count = rt.api.trim_tail(n); }
    finally { buf.fill(0); }
    check(count > 0 && count <= n);
    end -= count;
    if (count < n) break;
  }
  return text.slice(0,end);
}

export function createReadSelection(range, maxBytes) {
  const rt = load(), {api} = rt, first = range?.startLine || 1, end = range?.endLine || 0;
  const selected = [];
  let lines = 0, remaining = Math.floor(maxBytes), truncated = false;
  check(Number.isSafeInteger(remaining) && remaining >= 0 && remaining <= 0xffffffff);
  return {
    feed(raw) {
      for (let at=0; at<raw.length; at+=CHUNK) {
        const chunk = raw.subarray(at,at+CHUNK), scratch = new Uint8Array(api.memory.buffer,rt.input,chunk.length);
        scratch.set(chunk);
        let next;
        try { next = api.scan(chunk.length,lines,first,end,remaining); }
        finally { scratch.fill(0); }
        const [from,len,clipped] = new Uint32Array(api.memory.buffer,rt.receipt,3);
        check(Number.isSafeInteger(next) && next>=lines && next<=lines+chunk.length+1
          && from+len<=chunk.length && len<=remaining && clipped<=1);
        if (len) selected.push(chunk.subarray(from,from+len));
        lines=next; remaining-=len; truncated ||= clipped===1;
      }
    },
    get pastEnd() { return Boolean(end && lines>end); },
    finish(knownLines = lines, trimStreamTail = false) {
      const last = api.displayed_end(first,end,knownLines);
      check(Number.isSafeInteger(last) && last>=0);
      const decoded = Buffer.concat(selected).toString('utf8');
      const content = truncated || trimStreamTail ? trimTail(rt,decoded) : decoded;
      return {content, returnedBytes:Buffer.byteLength(content), totalLines:knownLines, truncated,
        lineRange:range ? {startLine:first, endLine:last, totalLines:knownLines} : null};
    }
  };
}

export function selectReadContent(text, range, maxBytes) {
  const selection = createReadSelection(range,maxBytes);
  // Keep peak temporary encoding storage constant, including cache hits. Do
  // not split a surrogate pair when converting JS strings to UTF-8 chunks.
  for (let i=0; i<text.length;) {
    let end=Math.min(i+16384,text.length);
    if (end<text.length && text.charCodeAt(end-1)>=0xd800 && text.charCodeAt(end-1)<=0xdbff) end++;
    selection.feed(Buffer.from(text.slice(i,end),'utf8')); i=end;
  }
  return selection.finish();
}

// A cursor uses a fresh private instance of the validated module. Its Rust
// heap can contain decoded spill bytes; never reuse that heap for a later job.
// No client identity, workspace alias, or reference is passed into the module.
export function planRetainedCursor(bytes, requested, budget) {
  const rt=load(), at=rt.api.cursor_plan(bytes,requested,budget);
  const length=new Uint32Array(rt.api.memory.buffer,rt.receipt,1)[0];
  check(Number.isSafeInteger(at) && at>=0 && at<=bytes && length<=CHUNK && at+length<=bytes);
  return {at,length,
    finish(data, workspace, outputRef) {
      check(data.length<=length);
      const api=rt.instantiate(); // confidential data stays only in this synchronous invocation
      const scratch=new Uint8Array(api.memory.buffer,rt.input,data.length);
      scratch.set(data);
      let size;
      try { size=api.cursor_finish(bytes,requested,budget,data.length); }
      finally { new Uint8Array(api.memory.buffer,rt.input,data.length).fill(0); }
      if(size===-2) throw new Error('Output spill changed during this read; retry the read cursor.');
      check(size>0 && size<=524288);
      const wire=new Uint8Array(api.memory.buffer,rt.output,size);
      let result;
      try { result=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(wire)); }
      finally { wire.fill(0); }
      // Bind only the opaque display identities of THIS authorized row. Avoid
      // copying or normalizing them in Rust; Node strings can be arbitrary UTF-16.
      check(result.workspace===null && result.items?.length===1 && result.items[0].outputRef===null);
      result.workspace=workspace; result.items[0].outputRef=outputRef;
      return result;
    }
  };
}

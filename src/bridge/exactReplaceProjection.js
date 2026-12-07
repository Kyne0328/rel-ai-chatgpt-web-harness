// Exact matching receives already-admitted text as UTF-16 units. The host
// retains file decisions, hashes, context, writes, and rollback authority.
import * as fs from 'node:fs';
import path from 'node:path';

const ASSET = new URL('../../bin/relai-native/exact-replace/project.wasm', import.meta.url);
const MAX_FILE = 256 * 1024;
const MAX_MEMORY = 8 * 1024 * 1024;
const NEEDLE = 50000;
const CHUNK = 4096;
const RECEIPT = 160;
const ABI = new Map([['abi_version',0],['needle_ptr',0],['chunk_ptr',0],['receipt_ptr',0],
  ['begin',3],['feed',2],['finish',1],['reset',0]]);
let runtime;

function unavailable() {
  return Object.assign(new Error('Exact replacement projection is unavailable.'), {
    code:'EXACT_REPLACE_PROJECTION_UNAVAILABLE', retryable:false
  });
}
function check(ok) { if (!ok) throw unavailable(); }
function loadProjection() {
  if (runtime) return runtime;
  const root = fs.realpathSync(new URL('../../', import.meta.url));
  const st = fs.lstatSync(ASSET);
  check(st.isFile() && st.size > 8 && st.size <= MAX_FILE
    && fs.realpathSync(ASSET) === path.join(root,'bin','relai-native','exact-replace','project.wasm'));
  const bytes = fs.readFileSync(ASSET);
  check(bytes.length === st.size);
  const module = new WebAssembly.Module(bytes);
  check(WebAssembly.Module.imports(module).length === 0);
  const layout = WebAssembly.Module.exports(module);
  check(layout.length === ABI.size + 3 && layout.every(({name,kind}) => {
    if (name === 'memory') return kind === 'memory';
    if (name === '__data_end' || name === '__heap_base') return kind === 'global';
    return kind === 'function' && ABI.has(name);
  }));
  let index = 8, pages = 0;
  const read = () => {
    let n = 0;
    for (let shift = 0; shift <= 28 && index < bytes.length; shift += 7) {
      const b = bytes[index++];
      n += (b & 127) * 2 ** shift;
      if (b < 128) return n;
    }
    throw unavailable();
  };
  while (index < bytes.length) {
    const kind = bytes[index++], size = read(), end = index + size;
    check(end <= bytes.length && kind !== 8);
    if (kind === 5) {
      check(read() === 1 && read() === 1);
      pages = read();
      const max = read();
      check(pages > 0 && pages <= max && max * 65536 <= MAX_MEMORY && index === end);
    }
    index = end;
  }
  check(pages);
  const api = new WebAssembly.Instance(module).exports;
  check([...ABI].every(([name,arity]) => api[name].length === arity) && api.abi_version() === 1);
  const needle = api.needle_ptr(), chunk = api.chunk_ptr(), receipt = api.receipt_ptr();
  const buffers = [[needle,NEEDLE*2,2],[chunk,CHUNK*2,2],[receipt,RECEIPT,4]].sort((a,b) => a[0] - b[0]);
  check(api.memory.buffer.byteLength === pages * 65536 && buffers.every(([offset,size,alignment], i) =>
    Number.isSafeInteger(offset) && offset >= 0 && offset % alignment === 0 && offset + size <= pages * 65536
    && (i === 0 || buffers[i-1][0] + buffers[i-1][1] <= offset)));
  return (runtime = { api,needle,chunk,receipt });
}

function put(view, source, start, length) {
  for (let i = 0; i < length; i++) view.setUint16(i*2,source.charCodeAt(start+i),true);
}

export function matchExactUtf16(needle, source, occurrence = 1) {
  check(typeof needle === 'string' && needle.length >= 1 && needle.length <= NEEDLE
    && typeof source === 'string' && Number.isInteger(occurrence) && occurrence >= 1);
  let api;
  try {
    const rt = loadProjection();
    ({api}=rt);
    // Public JS accepts integer occurrences larger than u64/2^53. None can
    // match an existing JS string; preserve that result without narrowing input.
    const indexedOccurrence = Math.min(occurrence,source.length + 1);
    put(new DataView(api.memory.buffer,rt.needle,needle.length*2),needle,0,needle.length);
    const token = api.begin(needle.length,indexedOccurrence >>> 0, Math.floor(indexedOccurrence / 2**32));
    check(token > 0);
    for (let position = 0; position < source.length;) {
      const length = Math.min(CHUNK,source.length - position);
      put(new DataView(api.memory.buffer,rt.chunk,length*2),source,position,length);
      check(api.feed(token,length) === 0);
      position += length;
    }
    check(api.finish(token) === 0 && api.memory.buffer.byteLength <= MAX_MEMORY);
    const result = new DataView(api.memory.buffer,rt.receipt,RECEIPT);
    const word = i => result.getUint32(i*4,true);
    const u64 = i => {
      const value = word(i) + word(i+1) * 2**32;
      check(Number.isSafeInteger(value));
      return value;
    };
    const count = u64(0), selectedFlag = word(2), firstCount = word(7);
    check(count <= Math.floor(source.length / needle.length) && firstCount === Math.min(count,8)
      && (selectedFlag === 0 || selectedFlag === 1) && Boolean(selectedFlag) === (occurrence <= count));
    const span = i => {
      const start = u64(i), end = u64(i+2);
      check(end - start === needle.length && end <= source.length && source.startsWith(needle,start));
      return { start,end };
    };
    const firstStarts = [];
    let previous = 0;
    for (let i = 0; i < firstCount; i++) {
      const current = span(8+i*4);
      check(current.start >= previous);
      firstStarts.push(current.start);
      previous = current.end;
    }
    const selected = selectedFlag === 1 ? span(3) : null;
    if (selected && occurrence <= firstCount) check(selected.start === firstStarts[occurrence-1]);
    return { count,firstStarts,selected };
  } catch { throw unavailable(); }
  finally {
    if (api) {
      try { if (api.reset() !== 0) runtime = undefined; } catch { runtime = undefined; }
    }
  }
}

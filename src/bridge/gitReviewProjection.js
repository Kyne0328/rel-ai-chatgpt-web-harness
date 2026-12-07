// The only inputs are display labels and prefixes from the host's authorized
// Git observation. This module never receives an OS path, root or descriptor.
import * as fs from 'node:fs';
import path from 'node:path';

const MAX_DIFF = 5 * 1024 * 1024;
const IN = MAX_DIFF + 24;
const OUT = MAX_DIFF + 128;
const MEMORY = 32 * 1024 * 1024;
const MAX_MODULE = 256 * 1024;
const ASSET_PARTS = ['bin','relai-native','git-review','project.wasm'];
const ASSET = new URL('../../bin/relai-native/git-review/project.wasm', import.meta.url);
const ABI = new Map([['memory','memory'], ['__data_end','global'], ['__heap_base','global'],
  ...['abi_version','input_ptr','output_ptr','run','result_flags'].map(name => [name,'function'])]);
const EMPTY = Buffer.alloc(0);
let runtime;

function unavailable() {
  return Object.assign(new Error('Git review projection is unavailable.'), { code:'GIT_REVIEW_PROJECTION_UNAVAILABLE' });
}
function check(ok) { if (!ok) throw unavailable(); }
function loadProjection() {
  if (runtime) return runtime;
  const root = fs.realpathSync(new URL('../../', import.meta.url));
  const stat = fs.lstatSync(ASSET);
  check(stat.isFile() && stat.size > 8 && stat.size <= MAX_MODULE
    && fs.realpathSync(ASSET) === path.join(root, ...ASSET_PARTS));
  const bytes = fs.readFileSync(ASSET);
  check(bytes.length === stat.size);
  const module = new WebAssembly.Module(bytes);
  check(WebAssembly.Module.imports(module).length === 0);
  const names = WebAssembly.Module.exports(module);
  check(names.length === ABI.size && names.every(row => ABI.get(row.name) === row.kind));
  // Check the size declaration before instantiating (even a wrong local asset
  // cannot reserve unbounded memory or run an implicit start function).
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
      check(pages > 0 && pages <= max && max * 65536 <= MEMORY && index === end);
    }
    index = end;
  }
  check(pages);
  const api = new WebAssembly.Instance(module).exports;
  check(api.abi_version.length === 0 && api.input_ptr.length === 0 && api.output_ptr.length === 0
    && api.abi_version() === 1 && api.run.length === 5 && api.result_flags.length === 0);
  const input = api.input_ptr(), output = api.output_ptr(), size = api.memory.buffer.byteLength;
  check(size === pages * 65536 && Number.isInteger(input) && Number.isInteger(output)
    && input >= 0 && output >= 0 && input + IN <= size && output + OUT <= size
    && (input + IN <= output || output + OUT <= input));
  return (runtime = { api,input,output });
}
function validRemaining(n) { return Number.isSafeInteger(n) && n >= 0 && n <= MAX_DIFF; }
function labelBytes(label) {
  check(typeof label === 'string' && label.length > 0 && label.length <= 512
    && label.isWellFormed() && !label.includes('\0'));
  return Buffer.from(label);
}
function dispatch(op, remaining, first = EMPTY, second = EMPTY, flags = 0) {
  try {
    check(validRemaining(remaining) && first.length + second.length <= IN);
    const { api,input,output } = loadProjection();
    new Uint8Array(api.memory.buffer, input, first.length).set(first);
    new Uint8Array(api.memory.buffer, input + first.length, second.length).set(second);
    const size = api.run(op, remaining, first.length, second.length, flags);
    check(Number.isSafeInteger(size) && size >= 0 && api.memory.buffer.byteLength <= MEMORY);
    if (op === 0) {
      check(size <= Math.max(0, Math.floor((remaining - 256) / 2)) && api.result_flags() === 0);
      return size;
    }
    const resultFlags = api.result_flags();
    check(size <= OUT && (resultFlags === 0 || resultFlags === 1));
    const result = new TextDecoder('utf-8', { fatal:true, ignoreBOM:true }).decode(new Uint8Array(api.memory.buffer, output, size));
    return { text:result, truncated:(resultFlags & 1) === 1 };
  } catch { throw unavailable(); }
}

export function previewReadAllowance(label, remaining) {
  return dispatch(0,remaining,labelBytes(label));
}
export function renderUntrackedPart(label, bytes, partial, remaining) {
  check(bytes instanceof Uint8Array && bytes.length <= Math.floor(MAX_DIFF / 2) && typeof partial === 'boolean');
  return dispatch(1,remaining,labelBytes(label),bytes,Number(partial));
}
export function renderUntrackedOmitted(remaining) { return dispatch(2,remaining); }
export function renderUntrackedExhausted() { return dispatch(3,0).text; }

export function boundReviewDiff(text, maxBytes) {
  check(typeof text === 'string' && Number.isFinite(maxBytes) && validRemaining(Math.floor(maxBytes)));
  if (Buffer.byteLength(text) <= maxBytes) return text;
  // Only pass the bytes that can be emitted. Buffer.write stops at a complete
  // UTF-8 scalar; the stock formatter dropped any artificial trailing U+FFFD.
  const remaining = Math.floor(maxBytes), prefix = Buffer.allocUnsafe(remaining);
  const written = prefix.write(text, 0, remaining, 'utf8');
  const result = dispatch(4,remaining,prefix.subarray(0,written),Buffer.from(String(maxBytes),'ascii'),1);
  check(result.truncated);
  return result.text;
}

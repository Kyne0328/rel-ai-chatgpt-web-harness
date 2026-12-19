// Shared loader for fixed, application-packaged, import-free Rust projections.
// The folder and ABI come only from the module's constant definitions.
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import path from 'node:path';
export function loadPackagedProjection(folder, ABI, sizes, MAX_FILE, MAX_MEMORY, fail, sha256) {
  const check = ok => { if (!ok) throw fail(); };
  const root = fs.realpathSync(new URL('../../', import.meta.url));
  const ASSET = path.join(root, 'bin', 'relai-native', folder, 'project.wasm');
  const st = fs.lstatSync(ASSET);
  check(st.isFile() && st.size > 8 && st.size <= MAX_FILE
    && fs.realpathSync(ASSET) === ASSET);
  const bytes = fs.readFileSync(ASSET);
  check(bytes.length === st.size);
  if (sha256 !== undefined) check(createHash('sha256').update(bytes).digest('hex') === sha256);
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
    throw fail();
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
  const pointers = {};
  const buffers = Object.entries(sizes).map(([name,[size,alignment]]) => {
    const offset = api[name + '_ptr']();
    pointers[name] = offset;
    return [offset,size,alignment];
  }).sort((a,b) => a[0]-b[0]);
  check(api.memory.buffer.byteLength === pages * 65536 && buffers.every(([offset,size,alignment], i) =>
    Number.isSafeInteger(offset) && offset >= 0 && offset % alignment === 0 && offset + size <= pages * 65536
    && (i === 0 || buffers[i-1][0] + buffers[i-1][1] <= offset)));
  return {api,...pointers,instantiate:() => new WebAssembly.Instance(module).exports};
}

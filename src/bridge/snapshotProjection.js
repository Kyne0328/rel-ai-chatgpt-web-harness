// Import-free Rust owns the manifest classification and byte-budget decisions.
// The host supplies only evidence (observed labels and JSON-serialized sizes).
import { loadPackagedProjection } from './packagedProjection.js';
const ABI = new Map([['abi_version',0],['manifest_count',0],['hint_count',0],
  ['label_ptr',1],['label_len',1],['hint_mask',1],['page_start',0],['page_offer',2],['page_receipt',3],
  ['input_ptr',0],['output_ptr',0],['manifest_units',1]]);
const unavailable = () => new Error('Snapshot presentation unavailable.');
const check = value => { if (!value) throw unavailable(); };
let runtime;

function load() {
  if (runtime) return runtime;
  try {
    const {api,input,output} = loadPackagedProjection('snapshot', ABI, {input:[60003,1],output:[40000,2]}, 64*1024, 2*1024*1024, unavailable);
    const manifests = api.manifest_count(), hints = api.hint_count();
    check(manifests > 0 && manifests <= 31 && hints > 0 && hints <= 31);
    const decoder = new TextDecoder('utf-8', {fatal:true});
    const labels = Array.from({length:manifests+hints}, (_,i) => {
      const at = api.label_ptr(i), len = api.label_len(i);
      check(at > 0 && len > 0 && len <= 128 && at + len <= api.memory.buffer.byteLength);
      return decoder.decode(new Uint8Array(api.memory.buffer, at, len));
    });
    check(new Set(labels).size === labels.length);
    return runtime = {api,input,output, manifests:Object.freeze(labels.slice(0,manifests)), hints:labels.slice(manifests)};
  } catch { throw unavailable(); }
}

// Rust presentation does not grant path access. Confirm exact membership in
// the existing independent host allowlist before passing a name to fs.
export function snapshotManifestCatalog(allowed) {
  const {manifests} = load();
  check(manifests.length === allowed.size && manifests.every(path => allowed.has(path)));
  return manifests;
}

export function snapshotHints(observed) {
  const {api,manifests,hints} = load();
  const bits = manifests.reduce((mask,name,i) => observed.includes(name) ? mask | (1 << i) : mask, 0);
  const mask = api.hint_mask(bits);
  check(mask >= 0 && mask < 2 ** hints.length);
  return hints.filter((_,i) => (mask & (1 << i)) !== 0);
}

export function snapshotFilePage(files, treeTruncated) {
  const {api} = load(), present = Array.isArray(files);
  let used = api.page_start(), kept = 0;
  check(used > 0);
  if (present) for (const file of files) {
    // Use exactly the stock JSON encoder, including lone UTF-16 surrogates.
    const size = Buffer.byteLength(JSON.stringify(file), 'utf8');
    const next = api.page_offer(used, size);
    if (next === 0) break;
    check(next > used);
    used = next; kept++;
  }
  const packed = api.page_receipt(present ? files.length : 0, kept, treeTruncated === true ? 1 : 0);
  check(Number.isSafeInteger(packed) && packed >= 0);
  return {values:present ? files.slice(0,kept) : undefined, count:present ? kept : undefined,
    omitted:Math.floor(packed/2), truncated:packed%2 === 1};
}

// The host only fills a bounded buffer. Rust returns exact UTF-16 units,
// including lone surrogates when the stock prefix ends mid-scalar.
export function snapshotManifestBody(observe) {
  const {api,input,output}=load();
  const raw=new Uint8Array(api.memory.buffer,input,60003);
  const body=Buffer.from(api.memory.buffer,output,40000);
  try {
    const size=observe(raw);
    if (size===null) return null;
    check(Number.isSafeInteger(size) && size>=0 && size<=raw.byteLength);
    const units=api.manifest_units(size);
    check(Number.isSafeInteger(units) && units>=0 && units*2<=body.length);
    return body.toString('utf16le',0,units*2);
  } finally { raw.fill(0); body.fill(0); }
}

// Exact matching receives already-admitted text as UTF-16 units. The host
// retains file decisions, hashes, context, writes, and rollback authority.
import { loadPackagedProjection } from './packagedProjection.js';

const MAX_FILE = 256 * 1024;
const MAX_MEMORY = 8 * 1024 * 1024;
const NEEDLE = 50000;
const CHUNK = 4096;
const RECEIPT = 160;
const ABI = new Map([['abi_version',0],['needle_ptr',0],['chunk_ptr',0],['receipt_ptr',0],
  ['begin',3],['feed',2],['finish',1],['reset',0],['batch_shape',3],['batch_budget',3]]);
let runtime;

function unavailable() {
  return Object.assign(new Error('Exact replacement projection is unavailable.'), {
    code:'EXACT_REPLACE_PROJECTION_UNAVAILABLE', retryable:false
  });
}
function check(ok) { if (!ok) throw unavailable(); }
function loadProjection() {
  return runtime ??= loadPackagedProjection('exact-replace', ABI, {
    needle:[NEEDLE*2,2], chunk:[CHUNK*2,2], receipt:[RECEIPT,4]
  }, MAX_FILE, MAX_MEMORY, unavailable);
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

// The structured planner sends only counts/byte observations. Invalid or
// unavailable projector output cannot fall back to a second JS budget owner.
const SHAPES = new Map([[-2,'too-many'],[-1,'empty'],[0,'detailed'],[1,'compact']]);
export function projectBatchEditShape(rows, maximum, compactAfter) {
  try {
    check([rows, maximum, compactAfter].every(n => Number.isInteger(n) && n >= 0 && n <= 0xffffffff));
    const shape = SHAPES.get(loadProjection().api.batch_shape(rows, maximum, compactAfter));
    check(shape !== undefined);
    return shape;
  } catch { throw unavailable(); }
}

export function appendEditBudget(used, observed, maximum) {
  try {
    const signed = loadProjection().api.batch_budget(used, observed, maximum);
    check(Number.isFinite(signed));
    return { exceeded:signed < 0, total:Math.abs(signed) };
  } catch { throw unavailable(); }
}

// Synchronous presentation only. The generated Rust module never receives
// commands, output streams, file handles, roots, or private task state.
import { createHash } from 'node:crypto';
import * as fs from 'node:fs';
import path from 'node:path';
import { diagnosticKeyDigest, writeDiagnosticKeyWindow } from './diagnosticKey.js';

const FIELDS = new Map([
  ['abi_version',0], ['begin',1], ['digest_ptr',0], ['offer',2], ['earlier_ptr',0],
  ['incoming_ptr',0], ['request_ptr',0], ['compare',1], ['finish',1],
  ['positions_ptr',0], ['truncated',0], ['reset',0], ['validation_rows_ptr',0],
  ['validation_facts_ptr',0], ['validation_fold',1], ['validation_outcome',4],
  ['health_begin',1], ['health_receive',6], ['health_reset',0]
]);
const LIMIT = 5000;
const WORDS = 2048;
const FACT_BYTES = 20;
const CANCELLED = 8;
const ROLLUP_FLAGS = CANCELLED | 16 | 32 | 128;
const MAX_MEMORY = 8 * 1024 * 1024;
const MAX_MODULE = 256 * 1024;
const ASSET = new URL('../../bin/relai-native/diagnostics/project.wasm', import.meta.url);
let runtime;

function unavailable() {
  return Object.assign(new Error('Diagnostic projection is unavailable.'), { code:'DIAGNOSTIC_PROJECTION_UNAVAILABLE', retryable:false });
}
function check(ok) { if (!ok) throw unavailable(); }
function loadProjection(expectedSha256 = null) {
  if (runtime) {
    check(expectedSha256 === null || runtime.sha256 === expectedSha256);
    return runtime;
  }
  const root = fs.realpathSync(new URL('../../', import.meta.url));
  const st = fs.lstatSync(ASSET);
  check(st.isFile() && st.size > 8 && st.size <= MAX_MODULE
    && fs.realpathSync(ASSET) === path.join(root,'bin','relai-native','diagnostics','project.wasm'));
  const bytes = fs.readFileSync(ASSET);
  const sha256 = createHash('sha256').update(bytes).digest('hex');
  check(bytes.length === st.size && (expectedSha256 === null || sha256 === expectedSha256));
  const module = new WebAssembly.Module(bytes);
  check(WebAssembly.Module.imports(module).length === 0);
  const layout = WebAssembly.Module.exports(module);
  check(layout.length === FIELDS.size + 3 && layout.every(({name,kind}) => {
    if (name === 'memory') return kind === 'memory';
    if (name === '__data_end' || name === '__heap_base') return kind === 'global';
    return kind === 'function' && FIELDS.has(name);
  }));
  // Check declarations before instantiating, not after the memory allocation.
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
  check([...FIELDS].every(([name,arity]) => api[name].length === arity) && api.abi_version() === 2);
  const digest = api.digest_ptr(), earlier = api.earlier_ptr(), incoming = api.incoming_ptr(),
    request = api.request_ptr(), positions = api.positions_ptr();
  const validationRows = api.validation_rows_ptr(), validationFacts = api.validation_facts_ptr();
  const buffers = [[digest,32,1],[earlier,WORDS*2,2],[incoming,WORDS*2,2],[request,24,4],[positions,LIMIT*4,4],
    [validationRows,WORDS*2,2],[validationFacts,FACT_BYTES,4]]
    .sort((a,b) => a[0] - b[0]);
  check(api.memory.buffer.byteLength === pages * 65536 && buffers.every(([offset,size,alignment], i) =>
    Number.isSafeInteger(offset) && offset >= 0 && offset % alignment === 0 && offset + size <= pages * 65536
    && (i === 0 || buffers[i-1][0] + buffers[i-1][1] <= offset)));
  return (runtime = { api,sha256,digest,earlier,incoming,request,positions,validationRows,validationFacts });
}

export function projectDiagnostics(rows, limit) {
  check(Number.isInteger(limit) && limit >= 1 && limit <= LIMIT && Array.isArray(rows) && rows.length <= 0xffffffff);
  if (!rows.length) return { diagnostics:[], truncated:false };
  let api;
  try {
    const rt = loadProjection();
    ({api} = rt);
    check(api.begin(limit) === 0);
    for (let i = 0; i < rows.length; i++) {
      const { digest,codeUnits } = diagnosticKeyDigest(rows[i]);
      new Uint8Array(api.memory.buffer, rt.digest, 32).set(digest);
      let status = api.offer(codeUnits >>> 0, Math.floor(codeUnits / 2**32));
      while (status === 2) {
        const ctrl = new DataView(api.memory.buffer, rt.request, 24);
        const ticket = ctrl.getUint32(0,true), previous = ctrl.getUint32(4,true), current = ctrl.getUint32(8,true);
        const offset = ctrl.getUint32(12,true) + ctrl.getUint32(16,true) * 2**32, length = ctrl.getUint32(20,true);
        check(previous < i && current === i && Number.isSafeInteger(offset) && length > 0 && length <= WORDS
          && offset + length <= codeUnits && api.memory.buffer.byteLength <= MAX_MEMORY);
        check(writeDiagnosticKeyWindow(rows[previous],offset,length,new DataView(api.memory.buffer,rt.earlier,length*2))
          && writeDiagnosticKeyWindow(rows[i],offset,length,new DataView(api.memory.buffer,rt.incoming,length*2)));
        status = api.compare(ticket);
      }
      if (status === 4) break;
      check(status === 1 || status === 3);
    }
    const count = api.finish(rows.length), clipped = api.truncated();
    check(count >= 1 && count <= limit && count <= rows.length && (clipped === 0 || clipped === 1)
      && Boolean(clipped) === (count < rows.length));
    const view = new DataView(api.memory.buffer,rt.positions,count*4);
    const diagnostics = [];
    let previous = -1;
    for (let i = 0; i < count; i++) {
      const index = view.getUint32(i*4,true);
      check(index > previous && index < rows.length);
      diagnostics.push(rows[index]);
      previous = index;
    }
    return { diagnostics, truncated:Boolean(clipped) };
  } catch { throw unavailable(); }
  finally {
    if (api) {
      try { if (api.reset() !== 0) runtime = undefined; } catch { runtime = undefined; }
    }
  }
}

const STATUSES = ['', 'failed', 'passed', 'cancelled', 'stale'];
const NEXT = ['', 'passed', 'passed_durable', 'cancelled', 'unconfirmed',
  'blocked', 'partially_blocked', 'stale', 'failed'];

function validationUnavailable() {
  return Object.assign(new Error('Validation outcome projection is unavailable.'), {
    code: 'VALIDATION_PROJECTION_UNAVAILABLE', retryable: false
  });
}

function uint32(value) {
  return Number.isInteger(value) && value >= 0 && value <= 0xffffffff;
}

export function validationWord(row) {
  // Encode observations without sending command text, payloads or identities.
  return (row.ok ? 1 : 0) | (row.executed === false ? 2 : 0)
    | (row.reused === true ? 4 : 0) | (row.cancelled === true ? CANCELLED : 0)
    | (row.timedOut === true ? 16 : 0) | (row.queueTimedOut === true ? 32 : 0)
    | (row.admissionBlocked === true ? 64 : 0)
    | (row.terminationConfirmed === false || row.terminationConfirmed === null ? 128 : 0);
}

export function observeValidationResults(results) {
  let rt, words;
  const factsView = () => new DataView(rt.api.memory.buffer, rt.validationFacts, FACT_BYTES);
  const clearFacts = () => new Uint8Array(rt.api.memory.buffer, rt.validationFacts, FACT_BYTES).fill(0);
  try {
    check(Array.isArray(results) && uint32(results.length));
    rt = loadProjection();
    clearFacts();
    for (let start = 0; start < results.length; start += WORDS) {
      const length = Math.min(WORDS, results.length - start);
      const input = new DataView(rt.api.memory.buffer, rt.validationRows, length * 2);
      try {
        for (let i = 0; i < length; i++) input.setUint16(i * 2, validationWord(results[start + i]), true);
        check(rt.api.validation_fold(length) === 0);
      } finally {
        new Uint8Array(rt.api.memory.buffer, rt.validationRows, length * 2).fill(0);
      }
    }
    const facts = factsView();
    words = Array.from({ length:FACT_BYTES / 4 }, (_, index) => facts.getUint32(index * 4, true));
    check(words[0] === results.length && words.slice(1,4).every(value => value <= results.length)
      && (words[4] & ~ROLLUP_FLAGS) === 0);
  } catch {
    throw validationUnavailable();
  } finally {
    if (rt) clearFacts();
  }
  const [, completedUnits, failed, blocked, flags] = words;
  return {
    completedUnits,
    cancelledCheck: Boolean(flags & CANCELLED),
    failedCheck: failed ? results[failed - 1] : undefined,
    admissionFailure: blocked ? results[blocked - 1] : undefined,
    conclude({ total, executed, reused, interrupted, deadlineExpired, scopeChanged, durable }) {
      // Restore only fixed statistics across the host's asynchronous fingerprint
      // observation. No mutable WASM state belongs to a request across awaits.
      try {
        check([total, executed, reused].every(uint32));
        const facts = factsView();
        words.forEach((word, index) => facts.setUint32(index * 4, word, true));
        const context = (interrupted ? 1 : 0) | (deadlineExpired ? 2 : 0)
          | (scopeChanged ? 4 : 0) | (durable ? 8 : 0);
        const outcome = rt.api.validation_outcome(total, context, executed, reused);
        const validationStatus = STATUSES[(outcome >>> 8) & 15], recovery = NEXT[outcome >>> 12];
        check(outcome >= 0 && (outcome & 192) === 0 && validationStatus && recovery);
        return { validationStatus, recovery, ok:Boolean(outcome & 1), timedOut:Boolean(outcome & 2),
          queueTimedOut:Boolean(outcome & 4), cancelled:Boolean(outcome & 8),
          shouldRecord:Boolean(outcome & 16), validated:Boolean(outcome & 32) };
      } catch {
        throw validationUnavailable();
      } finally {
        clearFacts();
      }
    }
  };
}

const HEALTH_KINDS = new Map([['clear',0],['queueBlocked',1],['invalidCheckpoint',2],['pending',3],['unavailable',4]]);
const HEALTH_UNCERTAIN = 'A previous mutating process may still be running. Project changes are blocked until its termination is confirmed and safe recovery is completed.';
const HEALTH_REPORTS = [null,
  ['WORKSPACE_MUTATION_BLOCKED',HEALTH_UNCERTAIN],
  ['WORKSPACE_MUTATION_RECOVERY_STATE_INVALID','Saved mutation recovery evidence is missing or changed; changes remain protected.'],
  ['WORKSPACE_MUTATION_RECOVERY_INCOMPLETE','Process recovery inventory is incomplete. Project changes are blocked until the outstanding state is reviewed.'],
  ['WORKSPACE_MUTATION_RECOVERY_STATE_INVALID','Process recovery state is invalid or unreadable. Project changes are blocked until that state is reviewed.'],
  ['WORKSPACE_MUTATION_LEGACY_AUTHORITY_UNCERTAIN','Existing recovery records do not identify a verified project folder. Project changes are blocked until that state is reviewed.'],
  ['WORKSPACE_MUTATION_TERMINATION_UNCERTAIN',HEALTH_UNCERTAIN],
  ['WORKSPACE_MUTATION_RECOVERY_UNAVAILABLE','Process recovery state cannot be verified. Project changes require review before they can resume.']
];

function healthProjectionUnavailable() {
  return Object.assign(new Error('Mutation health projection is unavailable.'), {
    code:'MUTATION_HEALTH_PROJECTION_UNAVAILABLE', retryable:false
  });
}

function projectMutationHealth(scope, observation, expectedSha256) {
  let api;
  try {
    check(observation && Object.getPrototypeOf(observation) === Object.prototype);
    const fields = Object.getOwnPropertyDescriptors(observation);
    const get = name => fields[name]?.value;
    const kind = HEALTH_KINDS.get(get('kind'));
    check(kind !== undefined);
    const names = kind === 3 ? ['kind','count','flags','blockedAt'] : kind === 1 ? ['kind','blockedAt'] : ['kind'];
    check(Reflect.ownKeys(fields).length === names.length
      && names.every(name => Object.hasOwn(fields,name) && Object.hasOwn(fields[name],'value')));
    const count = kind === 3 ? get('count') : 0, flags = kind === 3 ? get('flags') : 0;
    check(uint32(count) && uint32(flags));
    const blockedAt = kind === 1 || kind === 3 ? get('blockedAt') : null;
    check(blockedAt === null || typeof blockedAt === 'string' && (blockedAt.length === 24 || blockedAt.length === 27));
    const epoch = blockedAt === null ? 0 : Date.parse(blockedAt);
    check(Number.isSafeInteger(epoch) && (blockedAt === null || new Date(epoch).toISOString() === blockedAt));

    ({api} = loadProjection(expectedSha256));
    const ticket = api.health_begin(scope);
    check(Number.isInteger(ticket) && ticket > 0);
    const outcome = api.health_receive(ticket,kind,count,flags,Number(blockedAt !== null),epoch);
    check(Number.isInteger(outcome) && outcome >= 0 && outcome < HEALTH_REPORTS.length);
    if (outcome === 0) return null;
    const [code,message] = HEALTH_REPORTS[outcome];
    return {blocked:true,code,blockedAt,terminationCertainty:'unknown',
      ...(outcome === 1 ? {} : {recoveryRequired:true,source:'persistent_recovery'}),message};
  } catch {
    throw healthProjectionUnavailable();
  } finally {
    if (api) {
      try { if (api.health_reset() !== 0) runtime = undefined; }
      catch { runtime = undefined; }
    }
  }
}

// No caller can set scope in a fact frame. Only the private service-owned
// dashboard caller may use the service receiver, in its synchronous custody
// turn. The independent command may never use that receiver. The selected
// npm declaration supplies the staged build digest, not request data.
export function projectIndependentMutationHealth(observation, expectedSha256) {
  return projectMutationHealth(0,observation,expectedSha256);
}
export function projectServiceMutationHealth(observation, expectedSha256) {
  return projectMutationHealth(1,observation,expectedSha256);
}

// Only bounded display fields enter this import-free module. Workspace and
// cursor stay in the host, after its normal authorization and storage lookup.
import fs from 'node:fs';
import path from 'node:path';

const asset = new URL('../../bin/relai-native/work-history/project.wasm', import.meta.url);
const WORDS = 2048;
const MAX_MEMORY_BYTES = 32 * 65536;
const layouts = {
  tasks: { kind:0, names:['work_id','title','status','updatedAt','startedAt','endedAt'], caps:[200,400,200,200,200,200] },
  activity: { kind:1, names:['eventId','operationId','work_id','timestamp','tool','status','summary','errorCode'],
    caps:[200,200,200,200,200,200,600,200] }
};
let runtime;

function unavailable() {
  return Object.assign(new Error('Work history projection is unavailable.'), { code:'WORK_HISTORY_PROJECTION_UNAVAILABLE' });
}
function check(ok) { if (!ok) throw unavailable(); }

function loadProjection() {
  if (runtime) return runtime;
  try {
    const root = fs.realpathSync(new URL('../../', import.meta.url));
    check(fs.realpathSync(asset) === path.join(root, 'bin', 'relai-native', 'work-history', 'project.wasm'));
    const st = fs.lstatSync(asset);
    check(st.isFile() && st.size > 0 && st.size <= 256 * 1024);
    const bytes = fs.readFileSync(asset);
    check(bytes.length === st.size);
    const module = new WebAssembly.Module(bytes);
    check(WebAssembly.Module.imports(module).length === 0);
    const api = new WebAssembly.Instance(module).exports;
    const functions = new Map([['abi_version',0],['input_ptr',0],['output_ptr',0],['project',2],['recovery_step',2],['exec_receipt',2]]);
    // The pinned Rust linker also emits two immutable i32 boundary globals.
    const globals = ['__data_end','__heap_base'];
    const names = new Set(['memory', ...functions.keys(), ...globals]);
    check(Object.keys(api).every(name => names.has(name)) && api.memory instanceof WebAssembly.Memory
      && [...functions].every(([name, arity]) => typeof api[name] === 'function' && api[name].length === arity)
      && globals.every(name => api[name] instanceof WebAssembly.Global && Number.isInteger(api[name].value))
      && api.abi_version() === 1);
    for (const name of globals) {
      try { Reflect.set(api[name], 'value', api[name].value); } catch (error) { if (error instanceof TypeError) continue; throw error; }
      throw unavailable();
    }
    const input = api.input_ptr(), output = api.output_ptr();
    const limit = api.memory.buffer.byteLength;
    check(limit <= MAX_MEMORY_BYTES && Number.isInteger(input) && Number.isInteger(output) && input >= 0 && output >= 0
      && input % 2 === 0 && output % 2 === 0 && Math.abs(input - output) >= WORDS * 2
      && Math.max(input, output) + WORDS * 2 <= limit);
    runtime = { api, input, output };
    return runtime;
  } catch { throw unavailable(); }
}

function historyProjector(kind) {
  const { api, input, output } = loadProjection();
  const { names, caps, kind:tag } = layouts[kind];
  return (fields, workspace, cursor) => {
    // Preserve stock String coercion, including 0 and lone surrogates. Cap+1
    // code units suffice for Rust to distinguish a fitting field from a cut.
    const values = fields.map(v => v == null ? '' : String(v));
    check(values.length === names.length);
    try {
      let offset = 0;
      const write = new DataView(api.memory.buffer, input, WORDS * 2);
      for (const [i, value] of values.entries()) {
        const n = Math.min(value.length, caps[i] + 1);
        write.setUint16(offset++ * 2, n, true);
        for (let j = 0; j < n; j++) write.setUint16(offset++ * 2, value.charCodeAt(j), true);
      }
      const words = api.project(tag, offset);
      check(api.memory.buffer.byteLength <= MAX_MEMORY_BYTES && Number.isInteger(words)
        && words >= names.length && words <= WORDS);
      const read = new DataView(api.memory.buffer, output, words * 2);
      offset = 0;
      const receipt = {};
      for (const [i, name] of names.entries()) {
        const n = read.getUint16(offset++ * 2, true);
        check(n <= caps[i] && offset + n <= words);
        let value = '';
        for (let j = 0; j < n; j++) value += String.fromCharCode(read.getUint16(offset++ * 2, true));
        receipt[name] = value;
        if (name === 'work_id') receipt.workspace = workspace;
      }
      check(offset === words);
      receipt.cursor = cursor;
      return receipt;
    } catch { throw unavailable(); }
    finally {
      // The cached instance lives beyond this request. Don't retain the
      // cross-boundary input and output buffers across principals.
      new Uint8Array(api.memory.buffer, input, WORDS * 2).fill(0);
      new Uint8Array(api.memory.buffer, output, WORDS * 2).fill(0);
    }
  };
}

// Advancing a recovery cursor transfers only coverage flags to Rust; the
// materialized display values never enter this receipt path.
function recoveryProjector() {
  const { api } = loadProjection();
  return (cursor, facts) => {
    check(Number.isInteger(cursor) && cursor >= 0 && cursor <= 9);
    const step = api.recovery_step(cursor, facts);
    check(Number.isInteger(step) && step >= 0 && (step & 15) <= 9 && step <= 25);
    return { cursor: step & 15, keep: (step & 16) !== 0 };
  };
}

// Called only after the ordinary read-only process result is observed. An
// unavailable projector is not a spawn failure and must not invite a rerun.
function projectReadOnlyExecReceipt(result) {
  try {
    const { api } = loadProjection();
    const exitCode = typeof result.exitCode === 'number' ? result.exitCode : NaN;
    const observations = (result.executed === true ? 1 : 0) | (result.timedOut === true ? 2 : 0)
      | (result.cancelled === true ? 4 : 0) | (result.queueTimedOut === true ? 8 : 0);
    const receipt = api.exec_receipt(exitCode, observations);
    check(Number.isInteger(receipt) && receipt >= 0 && receipt < 32);
    return {
      executed:Boolean(receipt & 1), timedOut:Boolean(receipt & 2), cancelled:Boolean(receipt & 4),
      queueTimedOut:Boolean(receipt & 8), commandSucceeded:Boolean(receipt & 16)
    };
  } catch { return null; }
}

export { historyProjector, recoveryProjector, projectReadOnlyExecReceipt };

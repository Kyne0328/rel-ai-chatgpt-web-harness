// Stock-only adapter. Recovery and Exec still need the shared Wasm module.
import { loadProjection, check, unavailable, WORDS, MAX_MEMORY_BYTES } from './workHistoryProjection.js';

const layouts = {
  tasks: { kind:0, names:['work_id','title','status','updatedAt','startedAt','endedAt'], caps:[200,400,200,200,200,200] },
  activity: { kind:1, names:['eventId','operationId','work_id','timestamp','tool','status','summary','errorCode'],
    caps:[200,200,200,200,200,200,600,200] }
};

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

export { historyProjector };
